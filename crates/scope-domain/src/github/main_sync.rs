use crate::{
    github::{connection::GitHubConnection, import::GitHubImportState},
    policy::ScopePath,
};

pub const GITHUB_MAIN_MISSING_MESSAGE: &str = "This GitHub repository has no main branch. \
    Push to main on GitHub, or rename its default branch to main, then try again.";
pub const GITHUB_MAIN_EMPTY_MESSAGE: &str =
    "GitHub main has no files yet. Push a file to it, then sync again.";
pub const GITHUB_MAIN_DELETED_MESSAGE: &str = "GitHub no longer has a main branch. Restore it, \
    or turn syncing off.";
pub const GITHUB_MAIN_UNRELATED_MESSAGE: &str = "Scope main and GitHub main hold different files \
    and share no history, so Scope cannot tell which changes are new. Make their files match, or \
    import the GitHub repository into an empty Scope repository.";
pub const GITHUB_MAIN_REWRITTEN_MESSAGE: &str = "GitHub main was rewritten and no longer contains \
    the last commit it shared with Scope. Restore that commit, or make GitHub main's files match \
    Scope main, to sync again.";
pub const GITHUB_MAIN_SYNC_UNAUTHORIZED_MESSAGE: &str = "The maintainer who turned syncing on can \
    no longer push to Scope main. Another maintainer can turn it on again.";
pub const GITHUB_MAIN_SYNCING_MESSAGE: &str =
    "GitHub main changed. Scope publishes main again once syncing catches up.";
pub const GITHUB_MAIN_LFS_MESSAGE: &str = "This GitHub repository uses Git LFS, which Scope \
    cannot import yet.";
pub const GITHUB_LFS_UNCHECKED_MESSAGE: &str = "Scope could not check whether GitHub main uses \
    Git LFS. If this keeps happening, GitHub main has more files and folders than Scope can sync.";
pub const GITHUB_FETCH_TOO_LARGE_MESSAGE: &str =
    "GitHub main has more than 1 GiB of new data, which is too much for Scope to bring in.";
pub const GITHUB_MERGE_TOO_LARGE_MESSAGE: &str = "GitHub main and Scope main both changed, and \
    merging them takes more memory than Scope allows. The usual cause is one text file with \
    millions of short lines that changed on both sides. Make the large files the same on both \
    sides to sync again.";
pub const GITHUB_MAIN_COMMIT_UNREADABLE_MESSAGE: &str = "The latest commit on GitHub main is not \
    UTF-8 text, so Scope cannot record it. Push another commit to GitHub main to sync again.";

pub const GITHUB_AGENT_TOOLS_CONSENT: &str = "This repository has scripts or links in coding-agent folders. Only import them if you trust the source.";
pub const GITHUB_MAIN_IMPORT_CHANGE: &str = "Import main from GitHub";
pub const GITHUB_MAIN_MERGE_CHANGE: &str = "Merge GitHub main";
pub const GITHUB_MAIN_CONFLICT_TITLE: &str = "Bring GitHub main into Scope";

const GITHUB_AUTHOR_PREFIX: &str = "github:";
const GITHUB_AUTHOR_MAX_CHARS: usize = 100;
const LISTED_CONFLICTS: usize = 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubMainSync {
    pub repository_id: String,
    pub github_repository_id: u64,
    pub enabled_by: String,
    pub state: GitHubImportState,
    pub attempts: u32,
    pub last_error: Option<String>,
    pub finished_at_unix: Option<u64>,
    pub ends_after_import: bool,
    pub preserve_agent_tools: bool,
}

impl GitHubMainSync {
    pub fn refusal(&self, connection: &GitHubConnection) -> Option<&'static str> {
        if self.ends_after_import {
            return None;
        }
        connection.main_publication_refusal()
    }
}

pub fn github_change_author(name: &str) -> String {
    let name = name
        .chars()
        .filter(|character| !character.is_control())
        .take(GITHUB_AUTHOR_MAX_CHARS)
        .collect::<String>();
    format!("{GITHUB_AUTHOR_PREFIX}{}", name.trim())
}

pub fn github_change_author_label(author_id: &str) -> Option<String> {
    let name = author_id.strip_prefix(GITHUB_AUTHOR_PREFIX)?;
    Some(match name {
        "" => "GitHub".to_string(),
        name => format!("{name} (GitHub)"),
    })
}

pub fn github_conflict_request_name(git_oid: &str, request_id: &str) -> String {
    let short = |id: &str| id.chars().rev().take(8).collect::<String>().to_lowercase();
    format!("github-main-{}-{}", short(git_oid), short(request_id))
}

pub fn github_conflict_message(paths: &[String]) -> String {
    let (listed, more) = listed_conflicts(paths);
    let listed = listed.join(", ");
    match more {
        0 => format!("Scope main and GitHub main both changed {listed}."),
        more => format!("Scope main and GitHub main both changed {listed} and {more} more."),
    }
}

pub fn github_unmergeable_message(paths: &[String]) -> String {
    format!(
        "{} Scope cannot open a request for this one. Make those files the same on both sides to \
         sync again.",
        github_conflict_message(paths)
    )
}

pub fn github_refused_file_message(refusal: &str, keeper: Option<&str>) -> String {
    let undo = "undo the change on GitHub, then push any change to Scope main.";
    match keeper {
        Some(keeper) => format!(
            "{refusal} To keep that version, {keeper} makes the file exactly the same on Scope \
             main, and can edit it again once syncing continues. To drop it, {undo}"
        ),
        None => format!("{refusal} To sync again, {undo}"),
    }
}

pub fn github_unimportable_file_message(path: &ScopePath) -> String {
    format!(
        "{path} guides coding agents or is reserved, so Scope only imports it as an ordinary file \
         with its usual spelling. Remove it from GitHub main or make it one, then try again."
    )
}

pub fn github_conflict_description(github_full_name: &str, paths: &[String]) -> String {
    let (listed, more) = listed_conflicts(paths);
    let mut description =
        format!("GitHub main ({github_full_name}) and Scope main both changed these files:\n\n");
    for path in listed {
        description.push_str(&format!("- `{}`\n", path.replace('`', "'")));
    }
    if more > 0 {
        description.push_str(&format!("- and {more} more\n"));
    }
    description.push_str(
        "\nThis request holds GitHub's version. Update it from Scope main, keep the lines you \
         want, then merge it. Syncing continues once it merges.",
    );
    description
}

fn listed_conflicts(paths: &[String]) -> (&[String], usize) {
    let listed = paths.len().min(LISTED_CONFLICTS);
    (&paths[..listed], paths.len() - listed)
}
