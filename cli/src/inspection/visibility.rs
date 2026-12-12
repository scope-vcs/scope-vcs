use super::{Report, local::local_visibility};
use crate::{git_repo::GitRepo, repo_config};
use repo_config::WorktreeRepoConfigPresence;

pub(super) fn inspect_visibility(report: &mut Report, repo: &GitRepo) {
    let presence = repo_config::worktree_scope_repo_config_presence(&repo.root);
    match presence {
        Ok(WorktreeRepoConfigPresence::Absent) => match repo_config::is_linked_worktree(&repo.root)
        {
            Ok(true) => report.info("visibility", "This linked worktree has no local visibility config; request commands do not require it", Some("Run scope pull to load this repository's visibility config without changing an origin-tracking branch".into())),
            Ok(false) => report.problem("visibility", "Local visibility config is missing", Some("Run scope pull for an existing Scope repository, or scope init for a new one".into())),
            Err(error) => report.problem("visibility", error.to_string(), Some("Repair the local Git worktree state before publishing".into())),
        },
        Ok(_) => match local_visibility(repo) {
            Ok(visibility) => {
                let message = if visibility.local_edits == Some(true) {
                    "Local visibility changes have not been published"
                } else {
                    "Local visibility config is valid"
                };
                report.ok("visibility", message);
                if let Some(local) = &mut report.local {
                    local.visibility = Some(visibility);
                }
            }
            Err(error) => report.problem("visibility", error.to_string(), Some("Inspect scope visibility show and repair the partial or invalid local visibility state before publishing".into())),
        },
        Err(error) => report.problem("visibility", error.to_string(), Some("Repair the local visibility state path before publishing".into())),
    }
}
