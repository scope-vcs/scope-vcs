use super::*;
use crate::git_repo::write_commit_object;
use scope_domain::git_commit::{CommitText, pushed_message};

pub(super) fn restore_recorded_commit(
    repo: &GitRepo,
    context: &local::RequestContext,
    branch: &str,
    detail: &RequestDetailResponse,
) -> anyhow::Result<Option<String>> {
    let change = change::request_change(&detail.request)?;
    let (Some(author), Some(pushed_at)) = (&detail.author, change.pushed_at_unix) else {
        return Ok(None);
    };
    let recorded = branch_config_value(repo, branch, REVISION_KEY)?;
    let pushed = branch_config_value(repo, branch, PUSHED_KEY)?;
    let base = branch_config_value(repo, branch, BASE_KEY)?;
    let (Some(recorded), Some(pushed), Some(base)) = (recorded, pushed, base) else {
        return Ok(None);
    };
    if recorded != change.head_oid.as_str() {
        return Ok(None);
    }
    let parent = git_line(repo, &["merge-base", &base, &pushed])?;
    let shown = git_output_in_repo(repo, &["show", "--no-patch", "--format=%B", &pushed])?;
    let message = String::from_utf8(shown.stdout)?;
    let commit = CommitText::new(
        &author.handle,
        i64::try_from(pushed_at)?,
        pushed_message(&message),
    );
    let object = commit.object(&parent, &tree_oid(repo, &pushed)?);
    let recorded = write_commit_object(repo, &object)?;
    let (_, tracking) = request_refs(context, &detail.request.view, &change.branch_name);
    run_git_in_repo(repo, &["update-ref", &tracking, &recorded])?;
    Ok(Some(recorded))
}
