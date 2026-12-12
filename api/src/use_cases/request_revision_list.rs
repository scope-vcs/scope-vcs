use crate::error::ApiError;
use scope_api_contract::{
    CommitFileResponse, FileLineChangesResponse, GitOid, RequestComparisonMode,
    RequestComparisonResponse, RequestRevisionCommitResponse, RequestRevisionInspectionState,
};
use scope_domain::{
    history::FileChangeKind,
    policy::ScopePath,
    requests::{FileLineChanges, RequestDiscussionAnchor, RequestRevision},
    views::ZoneId,
};

pub(crate) const MAX_REQUEST_INSPECTION_PATHS: usize = 10_000;
pub(crate) const MAX_RENDERED_TEXT_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug)]
pub(crate) enum RequestDiffRange {
    Request,
    Push,
    Commit(String),
}

impl RequestDiffRange {
    pub(crate) fn of_anchor(anchor: &RequestDiscussionAnchor) -> Self {
        anchor
            .commit_oid
            .clone()
            .map_or(Self::Request, Self::Commit)
    }
}

#[derive(Debug)]
pub(crate) struct InspectedRequestChange {
    pub(crate) file: RequestChange,
    pub(crate) lines: FileLineChanges,
}

#[derive(Debug)]
pub(crate) struct RequestChange {
    pub(crate) path: String,
    pub(crate) old_path: Option<String>,
    pub(crate) kind: FileChangeKind,
    pub(crate) old_mode: Option<String>,
    pub(crate) new_mode: Option<String>,
    pub(crate) old_oid: Option<String>,
    pub(crate) new_oid: Option<String>,
    pub(crate) label: ZoneId,
}

pub(crate) fn normalized_scope_path(path: &str) -> Result<ScopePath, ApiError> {
    let scope_path = ScopePath::parse(format!("/{}", path.trim_start_matches('/')))
        .map_err(ApiError::bad_request)?;
    if scope_path == ScopePath::root() {
        return Err(ApiError::bad_request("file path is required"));
    }
    Ok(scope_path)
}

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
