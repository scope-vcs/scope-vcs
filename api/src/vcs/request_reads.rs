use super::{
    access::NativeRepo,
    revisions::{self, RevisionChange, RevisionSide},
    storage,
};
use crate::{
    error::ApiError,
    http::{file_diffs::binary_content_response, responses::ReviewFileContentResponse},
    state::AppState,
    use_cases::{
        request_diff_file::{MAX_RENDERED_TEXT_BYTES, RequestDiffRange},
        request_inspection_policy::MAX_REQUEST_INSPECTION_PATHS,
        request_revision_inspection::{InspectedRequestChange, RequestChange},
        request_revision_list::{
            ListedRequestRevision, RequestRevisionList, RequestRevisionSelection,
            request_file_response, selected_mode,
        },
    },
};
use scope_api_contract::{
    GitOid, RequestComparisonMode, RequestComparisonResponse, RequestRevisionCommitResponse,
    RequestRevisionInspectionState, ReviewFileDiffResponse,
};
use scope_domain::{
    history::FileChangeKind,
    policy::ScopePath,
    requests::{Request, RequestRevision, select_request_review_revision},
};
use scope_postgres::db::{NativeRequestRevision, RepositoryReadPolicy};
use scope_vcs::ZoneEntry;
use std::collections::{BTreeMap, BTreeSet};

const MAX_LISTED_REQUEST_REVISIONS: u64 = 50;

struct Reader<'a> {
    state: &'a AppState,
    repo: NativeRepo,
    policy: &'a RepositoryReadPolicy,
    request: &'a Request,
}

impl<'a> Reader<'a> {
    fn open(
        state: &'a AppState,
        policy: &'a RepositoryReadPolicy,
        request: &'a Request,
    ) -> Result<Self, ApiError> {
        let record = &policy.context.record;
        Ok(Self {
            state,
            repo: NativeRepo::new(
                record.id.clone(),
                record.incarnation_id.clone(),
                policy.repo_config.clone(),
                policy.context.access.required_reader_view()?,
            ),
            policy,
            request,
        })
    }

    async fn revision(
        &self,
        revision: &RequestRevision,
    ) -> Result<Option<NativeRequestRevision>, ApiError> {
        Ok(self
            .state
            .metadata
            .native_vcs()
            .request_revision(&self.request.id, &revision.id)
            .await?)
    }

    async fn changes(
        &self,
        revision: &RequestRevision,
        native: &NativeRequestRevision,
        mode: RequestComparisonMode,
    ) -> Result<Vec<RevisionChange>, ApiError> {
        let previous = match mode {
            RequestComparisonMode::Push => {
                self.state
                    .metadata
                    .native_vcs()
                    .request_revision_at_head(&self.request.id, &revision.old_head_oid)
                    .await?
            }
            RequestComparisonMode::Request | RequestComparisonMode::Commit => None,
        };
        let (old, touched) = match &previous {
            Some(previous) => (
                RevisionSide::head_of(previous),
                revisions::touched(&[&previous.zone_ops, &native.zone_ops]),
            ),
            None => (
                RevisionSide::base_of(native),
                revisions::touched(&[&native.zone_ops]),
            ),
        };
        let changes = revisions::changes(
            self.state,
            &self.repo.repo_id,
            (old, RevisionSide::head_of(native)),
            &touched,
        )
        .await?;
        let views = &self.policy.context.views;
        let reader = &self.repo.view;
        let config = &self.policy.repo_config;
        Ok(changes
            .into_iter()
            .filter(|change| {
                views.shows(reader, &change.path, &config.label_for_path(&change.path))
            })
            .collect())
    }

    async fn files(
        &self,
        changes: &[RevisionChange],
    ) -> Result<Vec<scope_api_contract::CommitFileResponse>, ApiError> {
        let listed = &changes[..changes.len().min(MAX_REQUEST_INSPECTION_PATHS)];
        let lines =
            revisions::line_counts(self.state, &self.repo, listed, &BTreeMap::new()).await?;
        Ok(listed
            .iter()
            .zip(lines)
            .map(|(change, lines)| {
                request_file_response(InspectedRequestChange {
                    file: request_change(change),
                    lines,
                })
            })
            .collect())
    }
}

fn relative(path: &ScopePath) -> String {
    path.as_str().trim_start_matches('/').to_string()
}

fn mode(entry: &ZoneEntry) -> String {
    format!("{:o}", entry.mode.bits())
}

fn request_change(change: &RevisionChange) -> RequestChange {
    RequestChange {
        path: relative(&change.path),
        old_path: None,
        kind: match (&change.old, &change.new) {
            (None, _) => FileChangeKind::Added,
            (Some(_), None) => FileChangeKind::Deleted,
            (Some(_), Some(_)) => FileChangeKind::Modified,
        },
        old_mode: change.old.as_ref().map(mode),
        new_mode: change.new.as_ref().map(mode),
        old_oid: change.old.as_ref().map(|entry| entry.object_id.to_hex()),
        new_oid: change.new.as_ref().map(|entry| entry.object_id.to_hex()),
        label: change.zone.clone(),
    }
}

fn git_oid(oid: &str) -> Result<GitOid, ApiError> {
    GitOid::try_from(oid.to_string()).map_err(ApiError::bad_request)
}

pub(crate) async fn list_revisions(
    state: &AppState,
    policy: &RepositoryReadPolicy,
    request: &Request,
    selection: RequestRevisionSelection,
) -> Result<RequestRevisionList, ApiError> {
    if selection.commit.is_some() && selection.revision.is_none() {
        return Err(ApiError::bad_request(
            "a request commit selection also needs its revision",
        ));
    }
    let mode = selected_mode(selection.comparison, selection.commit.is_some())?;
    let window = state
        .metadata
        .requests()
        .request_revision_window(
            &request.id,
            selection.revision.as_deref(),
            MAX_LISTED_REQUEST_REVISIONS,
        )
        .await?;
    let review_revision_id =
        select_request_review_revision(&window.revisions, selection.revision.as_deref())?
            .map(|revision| revision.id.clone());
    let reader = Reader::open(state, policy, request)?;
    let reads_full = policy.context.access.reads_full_view(&policy.context.views);
    let mut comparison = None;
    let mut revisions = Vec::with_capacity(window.revisions.len());
    for revision in window.revisions {
        let Some(native) = reader.revision(&revision).await? else {
            revisions.push(listed(revision, Vec::new(), (reads_full, false)));
            continue;
        };
        let changes = reader
            .changes(&revision, &native, RequestComparisonMode::Request)
            .await?;
        let visible = reads_full || !changes.is_empty();
        if review_revision_id.as_deref() == Some(revision.id.as_str()) {
            if let Some(commit) = selection.commit.as_deref()
                && (!visible || commit != native.head_oid)
            {
                return Err(ApiError::not_found("request revision commit not found"));
            }
            let compared = match mode {
                RequestComparisonMode::Push => reader.changes(&revision, &native, mode).await?,
                RequestComparisonMode::Request | RequestComparisonMode::Commit => changes.clone(),
            };
            let base_oid = match mode {
                RequestComparisonMode::Push => revision.old_head_oid.as_str(),
                RequestComparisonMode::Request | RequestComparisonMode::Commit => {
                    revision.base.review_base_oid()
                }
            };
            let shown = |oid: &str| visible.then(|| git_oid(oid)).transpose();
            comparison = Some(RequestComparisonResponse {
                revision_id: revision.id.clone(),
                mode,
                base_oid: shown(base_oid)?,
                head_oid: shown(&native.head_oid)?,
                files: reader.files(&compared).await?,
                inspection: RequestRevisionInspectionState::Complete,
            });
        }
        let commits = if visible {
            vec![RequestRevisionCommitResponse {
                oid: native.head_oid.clone(),
                parent_oids: vec![revision.base.review_base_oid().to_string()],
                author: None,
                authored_at_unix: native.created_at_unix,
                message: native.message.clone(),
                change_count: changes.len(),
                files: reader.files(&changes).await?,
                files_truncated: changes.len() > MAX_REQUEST_INSPECTION_PATHS,
            }]
        } else {
            Vec::new()
        };
        revisions.push(listed(revision, commits, (reads_full, visible)));
    }
    Ok(RequestRevisionList {
        comparison,
        review_revision_id,
        revisions,
        has_earlier_revisions: window.has_earlier_revisions,
    })
}

fn listed(
    revision: RequestRevision,
    commits: Vec<RequestRevisionCommitResponse>,
    (reads_full, visible): (bool, bool),
) -> ListedRequestRevision {
    let inspection = if commits.is_empty() && reads_full {
        RequestRevisionInspectionState::Unavailable
    } else {
        RequestRevisionInspectionState::Complete
    };
    ListedRequestRevision {
        old_head_oid: reads_full.then(|| revision.old_head_oid.clone()),
        new_head_oid: (reads_full || visible).then(|| revision.new_head_oid.clone()),
        revision,
        commits,
        inspection,
    }
}

pub(crate) async fn diff_file(
    state: &AppState,
    policy: &RepositoryReadPolicy,
    request: &Request,
    revision: &RequestRevision,
    range: RequestDiffRange,
    path: &ScopePath,
) -> Result<ReviewFileDiffResponse, ApiError> {
    let not_found = || ApiError::not_found("request revision file not found");
    let reader = Reader::open(state, policy, request)?;
    let native = reader.revision(revision).await?.ok_or_else(not_found)?;
    let mode = match range {
        RequestDiffRange::Request => RequestComparisonMode::Request,
        RequestDiffRange::Push => RequestComparisonMode::Push,
        RequestDiffRange::Commit(commit) if commit == native.head_oid => {
            RequestComparisonMode::Commit
        }
        RequestDiffRange::Commit(_) => {
            return Err(ApiError::not_found("request revision commit not found"));
        }
    };
    let change = reader
        .changes(revision, &native, mode)
        .await?
        .into_iter()
        .find(|change| &change.path == path)
        .ok_or_else(not_found)?;
    let ids = [&change.old, &change.new]
        .into_iter()
        .flatten()
        .filter(|entry| entry.size_bytes <= MAX_RENDERED_TEXT_BYTES as u64)
        .map(|entry| entry.object_id)
        .collect::<BTreeSet<_>>();
    let blobs = storage::load_blobs(
        state,
        &reader.repo,
        ids,
        &BTreeMap::new(),
        2 * MAX_RENDERED_TEXT_BYTES as u64,
    )
    .await?;
    let content = |entry: &Option<ZoneEntry>| {
        entry.as_ref().map(|entry| {
            let oid = entry.object_id.to_hex();
            match blobs
                .get(&entry.object_id)
                .and_then(|bytes| String::from_utf8(bytes.clone()).ok())
            {
                Some(text) => ReviewFileContentResponse::Text { text },
                None => binary_content_response(&oid, entry.size_bytes),
            }
        })
    };
    let file = request_change(&change);
    Ok(ReviewFileDiffResponse {
        path: file.path,
        old_path: None,
        kind: file.kind.into(),
        old_mode: file.old_mode,
        new_mode: file.new_mode,
        old_content: content(&change.old),
        new_content: content(&change.new),
    })
}
