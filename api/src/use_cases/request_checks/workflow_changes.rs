use crate::{error::ApiError, state::AppState};
use scope_domain::requests::{Request, RequestCheckEvaluation, changes_github_workflows};

pub(super) async fn changes_github_workflow_files(
    state: &AppState,
    request: &Request,
    evaluation: &RequestCheckEvaluation,
) -> Result<bool, ApiError> {
    if request.head_oid().is_none() {
        return Ok(true);
    }
    let Some(revision) = state
        .metadata
        .native_vcs()
        .request_revision(&request.id, &evaluation.revision_id)
        .await?
    else {
        return Ok(true);
    };
    let tree = revision.tree_ops();
    let paths = tree.values().flatten().map(|op| op.path().as_str());
    Ok(changes_github_workflows(paths))
}
