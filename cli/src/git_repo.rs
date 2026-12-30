use anyhow::{Context, bail};
use reqwest::Url;
use std::{
    collections::BTreeSet,
    env,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

#[derive(Clone, Debug)]
pub(crate) struct GitRepo {
    pub root: PathBuf,
}

impl std::ops::Deref for GitRepo {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.root
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct GitCommandPlan {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct GitChangedPath {
    pub status: String,
    pub path: String,
    pub previous_path: Option<String>,
}

const SCOPE_GIT_CREDENTIAL_HELPER: &str = "!scope git-credential";
const SCOPE_API_URL_CONFIG_KEY: &str = "scope.apiUrl";
const SCOPE_GIT_ORIGIN_CONFIG_KEY: &str = "scope.gitOrigin";

mod changes;
mod config;
mod listing;
pub(crate) use listing::{EarlyListing, ServerRefs};
mod rebase;
pub(crate) use rebase::*;
mod snapshot;
pub(crate) use snapshot::*;
mod transport;
pub(crate) use changes::*;
pub(crate) use config::*;
pub(crate) use transport::*;

pub(crate) fn discover_git_repo(command_name: &str) -> anyhow::Result<GitRepo> {
    crate::context::discover_optional()?.ok_or_else(|| {
        crate::error::CliError::usage(format!(
            "run {command_name} from inside an existing Git repository"
        ))
        .into()
    })
}

fn joined_answers<const N: usize>(cwd: &Path, questions: &[&str]) -> Option<[String; N]> {
    let output = Command::new("git")
        .current_dir(cwd)
        .env("LC_ALL", "C")
        .arg("rev-parse")
        .args(questions)
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    let answers = String::from_utf8(output.stdout).ok()?;
    let answers = answers.lines().map(str::to_string).collect::<Vec<_>>();
    answers
        .try_into()
        .ok()
        .filter(|answers: &[String; N]| answers.iter().all(|answer| !answer.is_empty()))
}

pub(crate) struct OpenBranch {
    pub repo: GitRepo,
    pub branch: String,
    pub head: String,
}

pub(crate) fn open_branch() -> Option<OpenBranch> {
    let [root, head, reference] = joined_answers(
        &env::current_dir().ok()?,
        &["--show-toplevel", "HEAD", "--symbolic-full-name", "HEAD"],
    )?;
    Some(OpenBranch {
        repo: GitRepo {
            root: PathBuf::from(root),
        },
        branch: reference.strip_prefix("refs/heads/")?.to_string(),
        head,
    })
}

pub(crate) fn branch_and_head(repo: &GitRepo) -> anyhow::Result<(String, String)> {
    let joined = joined_answers(&repo.root, &["HEAD", "--symbolic-full-name", "HEAD"]);
    if let Some([head, reference]) = joined
        && let Some(branch) = reference.strip_prefix("refs/heads/")
    {
        return Ok((branch.to_string(), head));
    }
    Ok((current_branch(repo)?, head_oid(repo)?))
}

pub(crate) fn open_commit(command_name: &str) -> anyhow::Result<(GitRepo, String)> {
    let cwd = env::current_dir().context("inspect current directory")?;
    if let Some([root, head]) = joined_answers(&cwd, &["--show-toplevel", "HEAD"]) {
        let root = PathBuf::from(root);
        return Ok((GitRepo { root }, head));
    }
    let repo = ensure_git_repo_ready_separately(command_name)?;
    let head = head_oid(&repo)?;
    Ok((repo, head))
}

pub(crate) fn ensure_git_repo_ready(command_name: &str) -> anyhow::Result<GitRepo> {
    open_commit(command_name).map(|(repo, _)| repo)
}

fn ensure_git_repo_ready_separately(command_name: &str) -> anyhow::Result<GitRepo> {
    let repo = discover_git_repo(command_name)?;
    if !git_repo_has_head(&repo) {
        return Err(crate::error::CliError::usage(format!(
            "create at least one Git commit before running {command_name}"
        ))
        .into());
    }

    Ok(repo)
}

pub(crate) fn git_repo_has_head(repo: &GitRepo) -> bool {
    git_success_in_repo(repo, &["rev-parse", "--verify", "HEAD"])
}

pub(crate) fn warn_if_dirty_working_tree(repo: &GitRepo) -> anyhow::Result<()> {
    if dirty_working_tree(repo)? {
        eprintln!("Working tree has uncommitted changes.");
        eprintln!("Only committed HEAD will be pushed to Scope.");
    }
    Ok(())
}

pub(crate) fn ensure_clean_working_tree(repo: &GitRepo, command_name: &str) -> anyhow::Result<()> {
    if dirty_working_tree(repo)? {
        return Err(crate::error::CliError::usage(format!(
            "commit or stash local changes before running {command_name}"
        ))
        .into());
    }
    Ok(())
}

fn dirty_working_tree(repo: &GitRepo) -> anyhow::Result<bool> {
    let output = Command::new("git")
        .current_dir(&repo.root)
        .args(["status", "--porcelain", "--untracked-files=all"])
        .output()
        .context("inspect Git working tree")?;
    if !output.status.success() {
        bail!("git status --porcelain failed");
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| !line.trim().is_empty()))
}

pub(crate) fn scope_remote_head_oid(
    repo: &GitRepo,
    remote: &str,
    branch: &str,
) -> anyhow::Result<Option<String>> {
    let remote_ref = format!("refs/remotes/{remote}/{branch}");
    if !git_success_in_repo(repo, &["show-ref", "--verify", "--quiet", &remote_ref]) {
        return Ok(None);
    }

    let output = git_output_in_repo(repo, &["show-ref", "--hash", "--verify", &remote_ref])?;
    if !output.status.success() {
        bail!("inspect Scope remote ref failed");
    }

    let oid = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if oid.is_empty() {
        Ok(None)
    } else {
        Ok(Some(oid))
    }
}

pub(crate) fn run_git_in_repo(repo: &Path, args: &[&str]) -> anyhow::Result<()> {
    if !try_run_git_in_repo(repo, args)? {
        bail!("git {} failed", args.join(" "));
    }
    Ok(())
}

pub(crate) fn try_run_git_in_repo(repo: &Path, args: &[&str]) -> anyhow::Result<bool> {
    let output = git_output_in_repo(repo, args)?;
    use std::io::Write;
    std::io::stderr().write_all(&output.stdout)?;
    std::io::stderr().write_all(&output.stderr)?;
    Ok(output.status.success())
}

pub(crate) fn git_text_in_repo(repo: &Path, args: &[&str]) -> anyhow::Result<String> {
    let output = git_output_in_repo(repo, args)?;
    if !output.status.success() {
        bail!("git {} failed", args.join(" "));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub(crate) fn git_line(repo: &Path, args: &[&str]) -> anyhow::Result<String> {
    let output = git_output_in_repo(repo, args)?;
    if !output.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_string())
}

pub(crate) fn tree_oid(repo: &Path, commit: &str) -> anyhow::Result<String> {
    git_line(repo, &["rev-parse", &format!("{commit}^{{tree}}")])
}

pub(crate) fn write_commit_object(repo: &Path, object: &str) -> anyhow::Result<String> {
    use std::io::Write;
    let mut child = Command::new("git")
        .current_dir(repo)
        .args(["hash-object", "-t", "commit", "-w", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("run git hash-object")?;
    let written = child
        .stdin
        .take()
        .context("open git hash-object input")?
        .write_all(object.as_bytes());
    let output = child.wait_with_output()?;
    written?;
    if !output.status.success() {
        bail!("git hash-object refused a commit");
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_string())
}

pub(crate) fn is_ancestor(repo: &Path, ancestor: &str, descendant: &str) -> anyhow::Result<bool> {
    Ok(
        git_output_in_repo(repo, &["merge-base", "--is-ancestor", ancestor, descendant])?
            .status
            .success(),
    )
}

pub(crate) fn current_branch(repo: &GitRepo) -> anyhow::Result<String> {
    let branch = git_text_in_repo(repo, &["branch", "--show-current"])?;
    if branch.is_empty() {
        return Err(crate::error::CliError::usage(
            "this command requires a named local branch; check out a branch first",
        )
        .into());
    }
    Ok(branch)
}

pub(crate) fn head_oid(repo: &GitRepo) -> anyhow::Result<String> {
    let output = git_output_in_repo(repo, &["rev-parse", "HEAD"])?;
    if !output.status.success() {
        return Err(
            crate::error::CliError::usage("Git HEAD has no commit; create a commit first").into(),
        );
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub(crate) fn git_output_in_repo(repo: &Path, args: &[&str]) -> anyhow::Result<Output> {
    Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .with_context(|| format!("run git {}", args.join(" ")))
}

fn git_success_in_repo(repo: &Path, args: &[&str]) -> bool {
    git_output_in_repo(repo, args).is_ok_and(|output| output.status.success())
}

#[cfg(test)]
#[path = "git_repo_tests.rs"]
mod tests;
