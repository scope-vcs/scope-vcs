use super::{
    access::NativeRepo,
    rebuild,
    revisions::{self, RevisionChange, RevisionSide, applied, ensure_base_retained},
    storage,
    web::rendered,
};
use crate::{
    error::ApiError,
    http::{
        file_diffs::binary_content_response,
        responses::{RepoFileContentResponse, RepoFileResponse, ReviewFileContentResponse},
    },
    state::AppState,
    use_cases::{
        request_revision_list::MAX_REQUEST_INSPECTION_PATHS,
        request_revision_list::{InspectedRequestChange, RequestChange},
        request_revision_list::{
            ListedRequestRevision, RequestRevisionFiles, RequestRevisionList,
            RequestRevisionSelection, request_file_response, selected_mode,
        },
        request_revision_list::{MAX_RENDERED_TEXT_BYTES, RequestDiffRange},
    },
};
use scope_api_contract::{
    GitOid, RequestComparisonMode, RequestComparisonResponse, RequestRevisionCommitResponse,
    RequestRevisionInspectionState, ReviewFileDiffResponse,
};
use scope_domain::{
    history::FileChangeKind,
    policy::ScopePath,
    requests::{Request, RequestDiffSide, RequestRevision, select_request_review_revision},
    views::{ViewId, ZoneId},
};
use scope_postgres::db::{NativeRequestRevision, RepositoryReadPolicy};
use scope_vcs::{ObjectId, ZoneEntry};
use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    sync::Arc,
};

const MAX_LISTED_REQUEST_REVISIONS: u64 = 50;
const MAX_ANCHOR_TEXT_BYTES: u64 = 16 * MAX_RENDERED_TEXT_BYTES as u64;

pub(crate) type AnchorTarget<'a> = (&'a RequestDiffRange, &'a ScopePath, Option<RequestDiffSide>);
pub(crate) type AnchorText = Option<Option<Arc<str>>>;
type Inspected = (Vec<RevisionChange>, bool);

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
            repo: NativeRepo::from_record(
                record,
                policy.repo_config.clone(),
                policy.context.access.required_reader_view()?,
            ),
            policy,
            request,
        })
    }

    async fn unchanged<T>(
        &self,
        read: impl Future<Output = Result<T, ApiError>>,
    ) -> Result<T, ApiError> {
        rebuild::read_unchanged(self.state, &self.repo, read).await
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
        Ok(self.inspect(revision, native, mode).await?.0)
    }

    async fn inspect(
        &self,
        revision: &RequestRevision,
        native: &NativeRequestRevision,
        mode: RequestComparisonMode,
    ) -> Result<Inspected, ApiError> {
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
        let (old, mut touched) = match &previous {
            Some(previous) => (
                RevisionSide::head_of(previous),
                revisions::touched(&[&previous.zone_ops, &native.zone_ops]),
            ),
            None => (
                RevisionSide::base_of(native),
                revisions::touched(&[&native.zone_ops]),
            ),
        };
        let touched_zones = touched.len();
        touched.retain(|zone, _| self.repo.zones.contains(zone));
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
        let (shown, hidden): (Vec<_>, Vec<_>) = changes.into_iter().partition(|change| {
            views.shows(reader, &change.path, &change.zone)
                && views.shows(reader, &change.path, &config.label_for_path(&change.path))
        });
        Ok((shown, touched_zones != touched.len() || !hidden.is_empty()))
    }

    fn shown<'c>(
        &self,
        native: &NativeRequestRevision,
        range: &RequestDiffRange,
        (changes, hidden): &'c Inspected,
    ) -> Option<&'c [RevisionChange]> {
        let reads_full = self
            .policy
            .context
            .access
            .reads_full_view(&self.policy.context.views);
        let RequestDiffRange::Commit(commit) = range else {
            return Some(changes);
        };
        let shown = *commit == native.head_oid && (reads_full || (!changes.is_empty() && !*hidden));
        shown.then_some(changes.as_slice())
    }

    async fn texts<'e>(
        &self,
        entries: impl Iterator<Item = &'e ZoneEntry>,
        max_bytes: u64,
    ) -> Result<BTreeMap<ObjectId, Option<Arc<str>>>, ApiError> {
        let ids = entries
            .filter(|entry| entry.size_bytes <= MAX_RENDERED_TEXT_BYTES as u64)
            .map(|entry| entry.object_id)
            .collect::<BTreeSet<_>>();
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let _permit = self.state.runtime_budgets.admit_native_vcs_read().await?;
        let mut blobs = storage::load_blobs(
            self.state,
            &self.repo,
            ids.clone(),
            &BTreeMap::new(),
            max_bytes,
        )
        .await?;
        ids.into_iter()
            .map(|id| {
                let bytes = blobs.remove(&id).ok_or_else(|| {
                    ApiError::conflict("this request file content is no longer stored")
                })?;
                Ok((id, String::from_utf8(bytes).ok().map(Arc::from)))
            })
            .collect()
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
    let reader = Reader::open(state, policy, request)?;
    reader.unchanged(revision_list(&reader, selection)).await
}

async fn revision_list(
    reader: &Reader<'_>,
    selection: RequestRevisionSelection,
) -> Result<RequestRevisionList, ApiError> {
    let (policy, request) = (reader.policy, reader.request);
    if selection.commit.is_some() && selection.revision.is_none() {
        return Err(ApiError::bad_request(
            "a request commit selection also needs its revision",
        ));
    }
    let mode = selected_mode(selection.comparison, selection.commit.is_some())?;
    let window = reader
        .state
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
        let selected = review_revision_id.as_deref() == Some(revision.id.as_str());
        let mut request_files = None;
        if selected {
            if let Some(commit) = selection.commit.as_deref()
                && (!visible || commit != native.head_oid)
            {
                return Err(commit_not_found());
            }
            let compared_files = match mode {
                RequestComparisonMode::Push => {
                    reader
                        .files(&reader.changes(&revision, &native, mode).await?)
                        .await?
                }
                RequestComparisonMode::Request | RequestComparisonMode::Commit => {
                    let files = reader.files(&changes).await?;
                    request_files = Some(files.clone());
                    files
                }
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
                files: compared_files,
                inspection: RequestRevisionInspectionState::Complete,
            });
        }
        let commits = if visible {
            let files = match request_files {
                Some(files) => files,
                None if selected || selection.files == RequestRevisionFiles::All => {
                    reader.files(&changes).await?
                }
                None => Vec::new(),
            };
            vec![RequestRevisionCommitResponse {
                oid: native.head_oid.clone(),
                parent_oids: vec![revision.base.review_base_oid().to_string()],
                author: None,
                authored_at_unix: native.created_at_unix,
                message: native.message.clone(),
                change_count: changes.len(),
                files,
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
    if let Some(file) = changed_file(state, policy, (request, revision), range, path).await? {
        return Ok(file);
    }
    let recorded = state
        .metadata
        .native_vcs()
        .request_revision(&request.id, &revision.id)
        .await?
        .is_some();
    Err(if recorded {
        ApiError::not_found("request revision file not found")
    } else {
        revision_not_recorded()
    })
}

pub(crate) fn revision_not_recorded() -> ApiError {
    ApiError::not_found(
        "this revision was pushed before the repository moved to native Scope VCS, so its changes weren't kept",
    )
}

fn mode_of(range: &RequestDiffRange) -> RequestComparisonMode {
    match range {
        RequestDiffRange::Request => RequestComparisonMode::Request,
        RequestDiffRange::Push => RequestComparisonMode::Push,
        RequestDiffRange::Commit(_) => RequestComparisonMode::Commit,
    }
}

fn commit_not_found() -> ApiError {
    ApiError::not_found("request revision commit not found")
}

pub(crate) async fn commit_visible(
    state: &AppState,
    policy: &RepositoryReadPolicy,
    (request, revision): (&Request, &RequestRevision),
    commit_oid: &str,
) -> Result<bool, ApiError> {
    let reader = Reader::open(state, policy, request)?;
    reader
        .unchanged(shows_commit(&reader, revision, commit_oid))
        .await
}

async fn shows_commit(
    reader: &Reader<'_>,
    revision: &RequestRevision,
    commit_oid: &str,
) -> Result<bool, ApiError> {
    let Some(native) = reader
        .revision(revision)
        .await?
        .filter(|native| native.head_oid == commit_oid)
    else {
        return Ok(false);
    };
    let range = RequestDiffRange::Commit(commit_oid.to_string());
    let inspected = reader
        .inspect(revision, &native, RequestComparisonMode::Commit)
        .await?;
    Ok(reader.shown(&native, &range, &inspected).is_some())
}

pub(crate) fn side_content(
    file: ReviewFileDiffResponse,
    side: RequestDiffSide,
) -> Option<ReviewFileContentResponse> {
    match side {
        RequestDiffSide::Old => file.old_content,
        RequestDiffSide::New => file.new_content,
    }
}

fn side_entry(change: &RevisionChange, side: RequestDiffSide) -> Option<&ZoneEntry> {
    match side {
        RequestDiffSide::Old => change.old.as_ref(),
        RequestDiffSide::New => change.new.as_ref(),
    }
}

pub(crate) async fn anchor_texts(
    state: &AppState,
    policy: &RepositoryReadPolicy,
    (request, revision): (&Request, &RequestRevision),
    targets: &[AnchorTarget<'_>],
) -> Result<Vec<AnchorText>, ApiError> {
    let reader = Reader::open(state, policy, request)?;
    reader.unchanged(texts_at(&reader, revision, targets)).await
}

async fn texts_at(
    reader: &Reader<'_>,
    revision: &RequestRevision,
    targets: &[AnchorTarget<'_>],
) -> Result<Vec<AnchorText>, ApiError> {
    let Some(native) = reader.revision(revision).await? else {
        return Ok(vec![None; targets.len()]);
    };
    let mut inspected = BTreeMap::new();
    for (range, ..) in targets {
        if let Entry::Vacant(slot) = inspected.entry(matches!(range, RequestDiffRange::Push)) {
            slot.insert(reader.inspect(revision, &native, mode_of(range)).await?);
        }
    }
    let entries = targets
        .iter()
        .map(|(range, path, side)| {
            let push = matches!(range, RequestDiffRange::Push);
            let changes = reader.shown(&native, range, inspected.get(&push)?)?;
            let change = changes.iter().find(|change| &change.path == *path)?;
            Some(side.and_then(|side| side_entry(change, side)))
        })
        .collect::<Vec<_>>();
    let texts = reader
        .texts(
            entries.iter().flatten().flatten().copied(),
            MAX_ANCHOR_TEXT_BYTES,
        )
        .await?;
    Ok(entries
        .into_iter()
        .map(|entry| {
            entry.map(|entry| entry.and_then(|entry| texts.get(&entry.object_id).cloned()?))
        })
        .collect())
}

pub(crate) async fn changed_file(
    state: &AppState,
    policy: &RepositoryReadPolicy,
    (request, revision): (&Request, &RequestRevision),
    range: RequestDiffRange,
    path: &ScopePath,
) -> Result<Option<ReviewFileDiffResponse>, ApiError> {
    let reader = Reader::open(state, policy, request)?;
    reader
        .unchanged(file_change(&reader, revision, range, path))
        .await
}

async fn file_change(
    reader: &Reader<'_>,
    revision: &RequestRevision,
    range: RequestDiffRange,
    path: &ScopePath,
) -> Result<Option<ReviewFileDiffResponse>, ApiError> {
    let Some(native) = reader.revision(revision).await? else {
        return match range {
            RequestDiffRange::Commit(_) => Err(commit_not_found()),
            RequestDiffRange::Request | RequestDiffRange::Push => Ok(None),
        };
    };
    if let RequestDiffRange::Commit(oid) = &range
        && *oid != native.head_oid
    {
        return Err(commit_not_found());
    }
    let inspected = reader.inspect(revision, &native, mode_of(&range)).await?;
    let Some(change) = reader
        .shown(&native, &range, &inspected)
        .ok_or_else(commit_not_found)?
        .iter()
        .find(|change| &change.path == path)
    else {
        return Ok(None);
    };
    let entries = [&change.old, &change.new].into_iter().flatten();
    let texts = reader
        .texts(entries, 2 * MAX_RENDERED_TEXT_BYTES as u64)
        .await?;
    let content = |entry: &Option<ZoneEntry>| {
        entry
            .as_ref()
            .map(|entry| match texts.get(&entry.object_id) {
                Some(Some(text)) if entry.size_bytes <= MAX_RENDERED_TEXT_BYTES as u64 => {
                    ReviewFileContentResponse::Text {
                        text: text.to_string(),
                    }
                }
                _ => binary_content_response(&entry.object_id.to_hex(), entry.size_bytes),
            })
    };
    let file = request_change(change);
    Ok(Some(ReviewFileDiffResponse {
        path: file.path,
        old_path: None,
        kind: file.kind.into(),
        old_mode: file.old_mode,
        new_mode: file.new_mode,
        old_content: content(&change.old),
        new_content: content(&change.new),
        patch: None,
    }))
}

type Tree = BTreeMap<ScopePath, (ZoneId, ZoneEntry)>;
type Reading<'a> = (&'a ViewId, &'a Request, &'a RequestRevision);

fn reading_repo(policy: &RepositoryReadPolicy, reader: &ViewId) -> NativeRepo {
    NativeRepo::from_record(&policy.context.record, policy.repo_config.clone(), reader)
}

async fn tree(
    state: &AppState,
    policy: &RepositoryReadPolicy,
    repo: &NativeRepo,
    (reader, request, revision): Reading<'_>,
    only: Option<&ScopePath>,
) -> Result<Tree, ApiError> {
    let config = &policy.repo_config;
    rebuild::ensure_current_policy(state, repo).await?;
    let store = state.metadata.native_vcs();
    let native = store
        .request_revision(&request.id, &revision.id)
        .await?
        .ok_or_else(revision_not_recorded)?;
    let mut tree = Tree::new();
    for (zone, head) in store.zone_heads(&repo.repo_id, &repo.zones).await? {
        let seq = native.base_zone_seqs.get(&zone).copied().unwrap_or(0);
        if seq == 0 {
            continue;
        }
        ensure_base_retained(&zone, seq, &head)?;
        let entries = match only {
            Some(path) => store
                .path_versions_at(&repo.repo_id, &zone, std::slice::from_ref(path), seq)
                .await?
                .into_values()
                .filter_map(|state| state.entry)
                .collect(),
            None => store.zone_entries_at(&repo.repo_id, &zone, seq).await?,
        };
        for entry in entries {
            tree.insert(entry.path.clone(), (zone.clone(), entry));
        }
    }
    for (zone, ops) in [&native.base_ops, &native.zone_ops].into_iter().flatten() {
        for op in ops
            .iter()
            .filter(|op| only.is_none_or(|path| op.path() == path))
        {
            match applied(op) {
                Some(entry) => tree.insert(op.path().clone(), (zone.clone(), entry)),
                None => tree.remove(op.path()),
            };
        }
    }
    let views = &policy.context.views;
    tree.retain(|path, (zone, _)| {
        views.shows(reader, path, zone) && views.shows(reader, path, &config.label_for_path(path))
    });
    Ok(tree)
}

pub(crate) async fn files(
    state: &AppState,
    policy: &RepositoryReadPolicy,
    reading: Reading<'_>,
) -> Result<Vec<RepoFileResponse>, ApiError> {
    let repo = reading_repo(policy, reading.0);
    let tree = tree(state, policy, &repo, reading, None);
    let tree = rebuild::read_unchanged(state, &repo, tree).await?;
    if tree.len() > MAX_REQUEST_INSPECTION_PATHS {
        return Err(ApiError::infrastructure_unavailable(
            "request tree exceeds its path budget",
        ));
    }
    Ok(tree
        .into_iter()
        .map(|(path, (_, entry))| RepoFileResponse {
            label: policy.repo_config.label_for_path(&path).into(),
            path: path.as_str().to_string(),
            oid: entry.object_id.to_hex(),
            tracked: true,
        })
        .collect())
}

pub(crate) async fn file(
    state: &AppState,
    policy: &RepositoryReadPolicy,
    reading: Reading<'_>,
    path: &ScopePath,
) -> Result<RepoFileContentResponse, ApiError> {
    let repo = reading_repo(policy, reading.0);
    let content = content_of(state, policy, &repo, reading, path);
    rebuild::read_unchanged(state, &repo, content).await
}

async fn content_of(
    state: &AppState,
    policy: &RepositoryReadPolicy,
    repo: &NativeRepo,
    reading: Reading<'_>,
    path: &ScopePath,
) -> Result<RepoFileContentResponse, ApiError> {
    let mut tree = tree(state, policy, repo, reading, Some(path)).await?;
    let (zone, entry) = tree
        .remove(path)
        .ok_or_else(|| ApiError::not_found("file not found"))?;
    Ok(RepoFileContentResponse {
        path: path.as_str().to_string(),
        oid: entry.object_id.to_hex(),
        content: rendered(state, repo, (&zone, &entry), false).await?,
        label: policy.repo_config.label_for_path(path).into(),
        size_bytes: entry.size_bytes,
    })
}
