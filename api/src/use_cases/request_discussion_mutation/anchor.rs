use super::MutationContext;
use crate::{
    error::ApiError,
    http::responses::ReviewFileContentResponse,
    state::AppState,
    use_cases::{request_diff_file::RequestDiffRange, scope_path_input::normalized_scope_path},
    vcs::request_reads,
};
use scope_api_contract::{GitOid, RequestDiscussionAnchorInput};
use scope_domain::{
    repository::access::RepositoryAccessContext,
    requests::{
        Request, RequestDiscussionAnchor, RequestDiscussionLines, RequestLineRange,
        RequestLineTarget, RequestRevision,
    },
};
use scope_postgres::db::RepositoryReadPolicy;

pub(super) async fn validate(
    state: &AppState,
    context: &MutationContext,
    input: RequestDiscussionAnchorInput,
) -> Result<RequestDiscussionAnchor, ApiError> {
    let revision = state
        .metadata
        .requests()
        .request_revision(&context.request.id, &input.revision_id)
        .await?
        .ok_or_else(|| ApiError::not_found("request revision not found"))?;
    let lines = input
        .lines
        .map(|lines| {
            Ok::<_, ApiError>(RequestDiscussionLines {
                side: lines.side.into(),
                range: RequestLineRange::new(lines.start_line, lines.end_line)?,
            })
        })
        .transpose()?;
    let anchor = RequestDiscussionAnchor {
        revision_id: revision.id.clone(),
        commit_oid: input
            .commit_oid
            .map(|oid| {
                GitOid::try_from(oid)
                    .map(String::from)
                    .map_err(ApiError::bad_request)
            })
            .transpose()?,
        path: input
            .path
            .map(|path| normalized_scope_path(&path))
            .transpose()?,
        lines,
    };
    ensure_target(state, &context.repo, &context.request, &revision, &anchor).await?;
    Ok(anchor)
}

pub(super) async fn ensure_target(
    state: &AppState,
    repo_context: &RepositoryAccessContext,
    request: &Request,
    revision: &RequestRevision,
    anchor: &RequestDiscussionAnchor,
) -> Result<(), ApiError> {
    anchor.validate()?;
    if anchor.commit_oid.is_none() && anchor.path.is_none() {
        return Ok(());
    }
    let repo = state
        .metadata
        .repositories()
        .repository_policy_config(repo_context)
        .await?;
    native_target(state, &repo, (request, revision), anchor).await
}

async fn native_target(
    state: &AppState,
    repo: &RepositoryReadPolicy,
    target: (&Request, &RequestRevision),
    anchor: &RequestDiscussionAnchor,
) -> Result<(), ApiError> {
    let Some(path) = anchor.path.as_ref() else {
        let commit_oid = anchor.commit_oid.as_deref().unwrap_or_default();
        if !request_reads::commit_visible(state, repo, target, commit_oid).await? {
            return Err(ApiError::not_found("request revision commit not found"));
        }
        return Ok(());
    };
    let range = RequestDiffRange::of_anchor(anchor);
    let file = request_reads::changed_file(state, repo, target, range, path)
        .await?
        .ok_or_else(|| {
            ApiError::bad_request(
                "request discussion path is not changed by the selected diff range",
            )
        })?;
    if let Some(lines) = anchor.lines {
        lines.ensure_target(match &request_reads::side_content(file, lines.side) {
            None => RequestLineTarget::Missing,
            Some(ReviewFileContentResponse::Text { text }) => RequestLineTarget::Text(text),
            Some(ReviewFileContentResponse::Binary { .. }) => RequestLineTarget::Binary,
        })?;
    }
    Ok(())
}
