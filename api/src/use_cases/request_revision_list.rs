use crate::{error::ApiError, use_cases::request_revision_inspection::InspectedRequestChange};
use scope_api_contract::{
    CommitFileResponse, FileLineChangesResponse, GitOid, RequestComparisonMode,
    RequestComparisonResponse, RequestRevisionCommitResponse, RequestRevisionInspectionState,
};
use scope_domain::requests::{FileLineChanges, RequestRevision};

pub(crate) struct RequestRevisionSelection {
    pub(crate) comparison: Option<RequestComparisonMode>,
    pub(crate) revision: Option<String>,
    pub(crate) commit: Option<String>,
    pub(crate) files: RequestRevisionFiles,
}

#[derive(Clone, Copy, Debug, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RequestRevisionFiles {
    #[default]
    All,
    Selected,
}

pub(crate) struct RequestRevisionList {
    pub(crate) comparison: Option<RequestComparisonResponse>,
    pub(crate) review_revision_id: Option<String>,
    pub(crate) revisions: Vec<ListedRequestRevision>,
    pub(crate) has_earlier_revisions: bool,
}

pub(crate) struct ListedRequestRevision {
    pub(crate) revision: RequestRevision,
    pub(crate) old_head_oid: Option<String>,
    pub(crate) new_head_oid: Option<String>,
    pub(crate) commits: Vec<RequestRevisionCommitResponse>,
    pub(crate) inspection: RequestRevisionInspectionState,
}

pub(crate) fn selected_mode(
    mode: Option<RequestComparisonMode>,
    has_commit: bool,
) -> Result<RequestComparisonMode, ApiError> {
    let mode = mode.unwrap_or(if has_commit {
        RequestComparisonMode::Commit
    } else {
        RequestComparisonMode::Request
    });
    if has_commit != (mode == RequestComparisonMode::Commit) {
        return Err(ApiError::bad_request(
            "commit comparison requires a selected commit",
        ));
    }
    Ok(mode)
}

pub(crate) fn request_file_response(change: InspectedRequestChange) -> CommitFileResponse {
    let InspectedRequestChange { file, lines } = change;
    CommitFileResponse {
        path: file.path,
        old_path: file.old_path,
        kind: file.kind.into(),
        old_mode: file.old_mode,
        new_mode: file.new_mode,
        old_oid: file.old_oid,
        new_oid: file.new_oid,
        label: file.label.into(),
        lines: match lines {
            FileLineChanges::Text {
                additions,
                deletions,
            } => FileLineChangesResponse::Text {
                additions,
                deletions,
            },
            FileLineChanges::Binary => FileLineChangesResponse::Binary,
        },
    }
}

pub(crate) fn canonical_commit_oid(oid: String) -> Result<String, ApiError> {
    GitOid::try_from(oid)
        .map(String::from)
        .map_err(ApiError::bad_request)
}
