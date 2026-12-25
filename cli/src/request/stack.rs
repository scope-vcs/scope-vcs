use super::*;
use scope_api_contract::{
    RequestBase, RequestRevisionListResponse, RequestRevisionResponse, RequestSummaryResponse,
};

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct SelectedBase {
    pub(super) base: RequestBase,
    pub(super) parent_base_version: Option<u64>,
}

pub(super) fn current_revisions(
    api: ApiSession<'_>,
    context: &local::RequestContext,
    request_id: &str,
) -> anyhow::Result<RequestRevisionListResponse> {
    crate::api::request_revisions(
        api,
        api_target(context, request_id),
        None,
        None,
        None,
        crate::api::RevisionFiles::Selected,
    )
}

pub(super) fn review_revision(
    list: &RequestRevisionListResponse,
) -> Option<&RequestRevisionResponse> {
    list.review_revision_id
        .as_ref()
        .and_then(|id| list.revisions.iter().find(|revision| &revision.id == id))
}

pub(super) fn publication_headers(
    request: &RequestSummaryResponse,
    selection: &SelectedBase,
) -> anyhow::Result<Vec<String>> {
    let mut headers = vec![format!(
        "Scope-Request-Base-Version: {}",
        super::change::request_change(request)?.base_version
    )];
    match &selection.base {
        RequestBase::Main { review_base_oid } => {
            headers.push(format!("Scope-Request-Base: main:{review_base_oid}"))
        }
        RequestBase::Request {
            request_id,
            revision_id,
            head_oid,
        } => {
            headers.extend([
                format!("Scope-Request-Base: request:{request_id}@{revision_id}"),
                format!(
                    "Scope-Request-Parent-Base-Version: {}",
                    selection
                        .parent_base_version
                        .context("request base selection has no parent base version")?
                ),
                format!("Scope-Request-Parent-Head: {head_oid}"),
            ]);
        }
    }
    Ok(headers)
}
