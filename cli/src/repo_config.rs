use anyhow::{Context, bail};
use scope_domain::{
    repo_config::{
        REPO_CONFIG_KIND, REPO_CONFIG_VERSION, RepoConfig, is_repo_config_fingerprint,
        repo_config_fingerprint,
    },
    views::Views,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
};

const REPO_CONFIG_FILE: &str = "repo.json";
const REPO_CONFIG_STATE_FILE: &str = "repo-state.json";
const REPO_CONFIG_STATE_KIND: &str = "scope.repo-config-state";
const REPO_CONFIG_STATE_VERSION: u8 = 1;

#[derive(Deserialize, Serialize)]
struct WorktreeRepoConfigState {
    kind: String,
    version: u8,
    base_config_hash: String,
}

struct RepoStatePaths {
    directory: PathBuf,
    config: PathBuf,
    state: PathBuf,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorktreeRepoConfigPresence {
    Absent,
    ConfigOnly,
    StateOnly,
    Complete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorktreeRepoConfigSync {
    Diverged,
    Created,
    BaseRecovered,
    Refreshed,
    Unchanged,
}

impl WorktreeRepoConfigSync {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::BaseRecovered => "base_recovered",
            Self::Refreshed => "refreshed",
            Self::Diverged => "diverged",
            Self::Unchanged => "unchanged",
        }
    }
}

pub(crate) fn worktree_scope_repo_config_presence(
    git_root: &Path,
) -> anyhow::Result<WorktreeRepoConfigPresence> {
    let paths = repo_state_paths(git_root)?;
    match fs::symlink_metadata(&paths.directory) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                bail!("Scope repo state directory cannot be a symlink");
            }
            if !metadata.is_dir() {
                bail!("Scope repo state path must be a directory");
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(WorktreeRepoConfigPresence::Absent);
        }
        Err(error) => return Err(error).context("inspect Scope repo state directory"),
    }
    discard_outdated_worktree_scope_repo_config(&paths)?;
    let config = state_file_exists(&paths.config, "Scope repo config")?;
    let state = state_file_exists(&paths.state, "Scope repo config state")?;
    Ok(match (config, state) {
        (false, false) => WorktreeRepoConfigPresence::Absent,
        (true, false) => WorktreeRepoConfigPresence::ConfigOnly,
        (false, true) => WorktreeRepoConfigPresence::StateOnly,
        (true, true) => WorktreeRepoConfigPresence::Complete,
    })
}

pub(crate) fn sync_worktree_scope_repo_config(
    git_root: &Path,
    server_config: &RepoConfig,
) -> anyhow::Result<WorktreeRepoConfigSync> {
    server_config
        .validate()
        .context("validate server Scope repo config")?;
    match worktree_scope_repo_config_presence(git_root)? {
        WorktreeRepoConfigPresence::Absent => {
            write_worktree_scope_repo_config_with_base(git_root, server_config)?;
            Ok(WorktreeRepoConfigSync::Created)
        }
        WorktreeRepoConfigPresence::ConfigOnly => {
            let local = load_worktree_scope_repo_config(git_root)?;
            if repo_config_fingerprint(&local)? != repo_config_fingerprint(server_config)? {
                bail!(
                    "Local Scope visibility config has edits but no sync base; resolve it before refreshing visibility state"
                );
            }
            mark_worktree_scope_repo_config_synced(git_root, server_config)?;
            Ok(WorktreeRepoConfigSync::BaseRecovered)
        }
        WorktreeRepoConfigPresence::StateOnly => {
            bail!("Scope repo config state exists without a local visibility config");
        }
        WorktreeRepoConfigPresence::Complete => {
            let local = load_synced_worktree_scope_repo_config(git_root)?;
            refresh_worktree_scope_repo_config(
                git_root,
                &local.config,
                Some(&local.base_hash),
                server_config,
            )
        }
    }
}

pub(crate) fn refresh_worktree_scope_repo_config(
    git_root: &Path,
    local: &RepoConfig,
    base_hash: Option<&str>,
    server: &RepoConfig,
) -> anyhow::Result<WorktreeRepoConfigSync> {
    if base_hash == Some(&repo_config_fingerprint(server)?) {
        return Ok(WorktreeRepoConfigSync::Unchanged);
    }
    if local == server {
        mark_worktree_scope_repo_config_synced(git_root, server)?;
        return Ok(WorktreeRepoConfigSync::BaseRecovered);
    }
    if base_hash == Some(&repo_config_fingerprint(local)?) {
        write_worktree_scope_repo_config_with_base(git_root, server)?;
        return Ok(WorktreeRepoConfigSync::Refreshed);
    }
    Ok(WorktreeRepoConfigSync::Diverged)
}

pub(crate) const DIVERGED_VISIBILITY: &str = "Visibility changed on Scope. Your draft is intact. Reapply your edits in a fresh checkout before requesting review.";

fn discard_outdated_worktree_scope_repo_config(paths: &RepoStatePaths) -> anyhow::Result<()> {
    let bytes = match fs::read(&paths.config) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).context("read Scope repo config"),
    };
    if outdated_repo_config(&bytes).is_none() {
        return Ok(());
    }
    for path in [&paths.config, &paths.state] {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("discard outdated Scope repo config"),
        }
    }
    eprintln!(
        "Discarded {} from an older Scope release; it is refreshed from the server",
        paths.config.display()
    );
    Ok(())
}

fn outdated_repo_config(bytes: &[u8]) -> Option<serde_json::Value> {
    serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .filter(|json| {
            json.get("kind").and_then(serde_json::Value::as_str) == Some(REPO_CONFIG_KIND)
                && json.get("version").and_then(serde_json::Value::as_u64)
                    != Some(REPO_CONFIG_VERSION)
        })
}

pub(crate) fn is_linked_worktree(git_root: &Path) -> anyhow::Result<bool> {
    let [git_dir, common_dir] = git_paths(git_root, &["--git-dir", "--git-common-dir"])?;
    Ok(git_dir.canonicalize()? != common_dir.canonicalize()?)
}

pub(crate) fn ensure_scope_repo_config_exists(git_root: &Path) -> anyhow::Result<bool> {
    let paths = repo_state_paths(git_root)?;
    ensure_safe_state_directory_exists(&paths.directory)?;
    discard_outdated_worktree_scope_repo_config(&paths)?;
    match fs::symlink_metadata(&paths.config) {
        Ok(metadata) => {
            ensure_regular_file(&metadata, "Scope repo config")?;
            Ok(false)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let json = canonical_repo_config_json(&default_scope_repo_config())?;
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&paths.config)
                .context("create Scope repo config")?;
            file.write_all(json.as_bytes())
                .context("write Scope repo config")?;
            Ok(true)
        }
        Err(error) => Err(error).context("inspect Scope repo config"),
    }
}

pub(crate) struct SyncedWorktreeRepoConfig {
    pub path: PathBuf,
    pub config: RepoConfig,
    pub base_hash: String,
}

pub(crate) fn load_synced_worktree_scope_repo_config(
    git_root: &Path,
) -> anyhow::Result<SyncedWorktreeRepoConfig> {
    let paths = repo_state_paths(git_root)?;
    Ok(SyncedWorktreeRepoConfig {
        config: read_repo_config(&paths.config)?,
        base_hash: read_repo_config_base_hash(&paths.state)?,
        path: paths.config,
    })
}

pub(crate) fn load_worktree_scope_repo_config(git_root: &Path) -> anyhow::Result<RepoConfig> {
    read_repo_config(&repo_config_path(git_root)?)
}

fn read_repo_config(path: &Path) -> anyhow::Result<RepoConfig> {
    let bytes = fs::read(path).context("read Scope repo config")?;
    RepoConfig::parse_json(&bytes).context("parse Scope repo config")
}

pub(crate) fn load_worktree_scope_repo_config_base_hash(git_root: &Path) -> anyhow::Result<String> {
    read_repo_config_base_hash(&repo_state_paths(git_root)?.state)
}

fn read_repo_config_base_hash(path: &Path) -> anyhow::Result<String> {
    let bytes = fs::read(path).context("read Scope repo config state; run scope pull")?;
    let state: WorktreeRepoConfigState =
        serde_json::from_slice(&bytes).context("parse Scope repo config state")?;
    if state.kind != REPO_CONFIG_STATE_KIND {
        bail!("Scope repo config state kind must be {REPO_CONFIG_STATE_KIND}");
    }
    if state.version != REPO_CONFIG_STATE_VERSION {
        bail!("Scope repo config state version must be {REPO_CONFIG_STATE_VERSION}");
    }
    if !is_repo_config_fingerprint(&state.base_config_hash) {
        bail!("Scope repo config state base_config_hash must be a SHA-256 hex digest");
    }
    Ok(state.base_config_hash)
}

pub fn repo_config_path(git_root: &Path) -> anyhow::Result<PathBuf> {
    Ok(repo_state_paths(git_root)?.config)
}

pub(crate) fn default_scope_repo_config() -> RepoConfig {
    RepoConfig::with_default_zone(Views::builtin().full_only_zone().clone())
}

pub(crate) fn worktree_views(git_root: &Path) -> anyhow::Result<Views> {
    let paths = repo_state_paths(git_root)?;
    let bytes = match fs::read(&paths.config) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(default_scope_repo_config().views);
        }
        Err(error) => return Err(error).context("read Scope repo config"),
    };
    if let Some(outdated) = outdated_repo_config(&bytes) {
        return Ok(
            serde_json::from_value(outdated).unwrap_or_else(|_| default_scope_repo_config().views)
        );
    }
    Ok(RepoConfig::parse_json(&bytes)
        .context("parse Scope repo config")?
        .views)
}

pub(crate) fn write_worktree_scope_repo_config(
    git_root: &Path,
    config: &RepoConfig,
) -> anyhow::Result<()> {
    config.validate().context("validate Scope repo config")?;
    let paths = repo_state_paths(git_root)?;
    ensure_safe_state_file_path(&paths.directory, &paths.config, "Scope repo config")?;
    let json = canonical_repo_config_json(config)?;
    write_config_atomically(&paths.config, &json, "Scope repo config")
}

pub fn write_worktree_scope_repo_config_with_base(
    git_root: &Path,
    config: &RepoConfig,
) -> anyhow::Result<()> {
    write_worktree_scope_repo_config(git_root, config)?;
    mark_worktree_scope_repo_config_synced(git_root, config)
}

pub(crate) fn mark_worktree_scope_repo_config_synced(
    git_root: &Path,
    config: &RepoConfig,
) -> anyhow::Result<()> {
    config.validate().context("validate Scope repo config")?;
    let paths = repo_state_paths(git_root)?;
    ensure_safe_state_file_path(&paths.directory, &paths.state, "Scope repo config state")?;
    let base_config_hash =
        repo_config_fingerprint(config).context("fingerprint Scope repo config")?;
    let state = WorktreeRepoConfigState {
        kind: REPO_CONFIG_STATE_KIND.to_string(),
        version: REPO_CONFIG_STATE_VERSION,
        base_config_hash,
    };
    let mut json =
        serde_json::to_string_pretty(&state).context("serialize Scope repo config state")?;
    json.push('\n');
    write_config_atomically(&paths.state, &json, "Scope repo config state")
}

pub(crate) fn canonical_repo_config_json(config: &RepoConfig) -> anyhow::Result<String> {
    let mut json = serde_json::to_string_pretty(config).context("serialize Scope repo config")?;
    json.push('\n');
    Ok(json)
}

fn repo_state_paths(git_root: &Path) -> anyhow::Result<RepoStatePaths> {
    let [directory] = git_paths(git_root, &["--git-path", "scope"])?;
    Ok(RepoStatePaths {
        config: directory.join(REPO_CONFIG_FILE),
        state: directory.join(REPO_CONFIG_STATE_FILE),
        directory,
    })
}

fn git_paths<const N: usize>(git_root: &Path, args: &[&str]) -> anyhow::Result<[PathBuf; N]> {
    let output = Command::new("git")
        .current_dir(git_root)
        .arg("rev-parse")
        .args(args)
        .output()
        .context("resolve Git state path")?;
    if !output.status.success() {
        bail!(
            "resolve Git state path: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let values = String::from_utf8(output.stdout).context("Git state path is not UTF-8")?;
    let paths = values
        .lines()
        .map(|value| {
            if value.is_empty() {
                bail!("Git state path could not be determined");
            }
            Ok(git_root.join(value))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    paths
        .try_into()
        .map_err(|_| anyhow::anyhow!("Git state path could not be determined"))
}

fn state_file_exists(path: &Path, label: &str) -> anyhow::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            ensure_regular_file(&metadata, label)?;
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("inspect {label}")),
    }
}

fn ensure_safe_state_file_path(directory: &Path, path: &Path, label: &str) -> anyhow::Result<()> {
    ensure_safe_state_directory_exists(directory)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) => ensure_regular_file(&metadata, label),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("inspect {label}")),
    }
}

fn ensure_regular_file(metadata: &fs::Metadata, label: &str) -> anyhow::Result<()> {
    if metadata.file_type().is_symlink() {
        bail!("{label} cannot be a symlink");
    }
    if !metadata.is_file() {
        bail!("{label} must be a regular file");
    }
    Ok(())
}

fn ensure_safe_state_directory_exists(directory: &Path) -> anyhow::Result<()> {
    match fs::symlink_metadata(directory) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                bail!("Scope repo state directory cannot be a symlink");
            }
            if !metadata.is_dir() {
                bail!("Scope repo state path must be a directory");
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir(directory).context("create Scope repo state directory")
        }
        Err(error) => Err(error).context("inspect Scope repo state directory"),
    }
}

fn write_config_atomically(path: &Path, contents: &str, label: &str) -> anyhow::Result<()> {
    path.parent()
        .context("Scope repo state path is missing a parent directory")?;
    crate::atomic_file::write_atomic(path, contents.as_bytes(), false, |step| match step {
        crate::atomic_file::WriteStep::Create => format!("create temporary {label}"),
        crate::atomic_file::WriteStep::Write => format!("write temporary {label}"),
        crate::atomic_file::WriteStep::Sync => format!("sync temporary {label}"),
        crate::atomic_file::WriteStep::Replace => format!("replace {label}"),
    })
}

#[cfg(test)]
#[path = "repo_config_tests.rs"]
mod tests;
