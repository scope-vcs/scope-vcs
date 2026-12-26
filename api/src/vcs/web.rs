use super::{
    access::{NativeRepo, web_read_access},
    read::{self, PROJECTED_MESSAGE, credit},
    rebuild::{REBUILD_AUTHOR, ensure_current_policy, read_unchanged},
    revisions::applied,
    storage,
};
use crate::{
    error::ApiError,
    http::{
        file_diffs::{binary_content_response, review_content_response_for_bytes},
        responses::{
            HistoryEntryDetailResponse, HistoryEntryFileResponse, HistoryEntrySummaryResponse,
            HistoryFeed, HistoryPageResponse, HistoryVisibilitySummaryResponse,
            RepoFileContentResponse, RepoFileResponse, ReviewFileContentResponse,
            ReviewFileDiffResponse,
        },
    },
    state::AppState,
    use_cases::request_revision_list::MAX_RENDERED_TEXT_BYTES,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use scope_domain::{
    github::main_sync::github_change_author_label,
    history::{FileChangeKind, HistoryEntryKind},
    policy::ScopePath,
    views::{ViewId, ZoneId},
};
use scope_postgres::db::{
    NativeAuthorFilter, NativeChange, NativeChangeQuery, NativeChangeWindow, NativeChangeZone,
};
use scope_vcs::{ChangeId, FileMode, UnionEntry, ZoneEntry, ZoneManifest};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const HISTORY_PAGE_SIZE: usize = 50;
const HISTORY_SCAN_BATCH: usize = 200;
const HISTORY_CURSOR_VERSION: u8 = 1;
pub(crate) struct WebRepo(NativeRepo);

pub(crate) async fn web_repo(
    state: &AppState,
    viewer_user_id: Option<&str>,
    owner: &str,
    repo_name: &str,
    view: Option<ViewId>,
) -> Result<WebRepo, ApiError> {
    let repo = web_read_access(state, viewer_user_id, owner, repo_name, view).await?;
    ensure_current_policy(state, &repo).await?;
    Ok(WebRepo(repo))
}

fn unreadable(error: impl std::fmt::Display) -> ApiError {
    ApiError::internal_message(format!("stored zone manifest is unreadable: {error}"))
}

async fn tree(state: &AppState, repo: &NativeRepo) -> Result<Vec<UnionEntry>, ApiError> {
    let mut manifests = BTreeMap::new();
    for (zone, frontier) in state
        .metadata
        .native_vcs()
        .zone_frontiers(&repo.repo_id, &repo.zones)
        .await?
    {
        if let Some(bytes) = frontier.manifest {
            manifests.insert(
                zone,
                ZoneManifest::decode_canonical(&bytes).map_err(unreadable)?,
            );
        }
    }
    scope_vcs::union_view_manifests(repo.repo_config.views(), &repo.view, &manifests)
        .map_err(unreadable)
}

async fn zone_seqs_at(
    state: &AppState,
    repo: &NativeRepo,
    update: &str,
) -> Result<BTreeMap<ZoneId, u64>, ApiError> {
    let change = visible_change(state, repo, update).await?;
    Ok(state
        .metadata
        .native_vcs()
        .zone_seqs_at(&repo.repo_id, &repo.zones, change.change.repo_seq)
        .await?)
}

async fn tree_at(
    state: &AppState,
    repo: &NativeRepo,
    update: &str,
) -> Result<Vec<UnionEntry>, ApiError> {
    let store = state.metadata.native_vcs();
    let mut manifests = BTreeMap::new();
    for (zone, zone_seq) in zone_seqs_at(state, repo, update).await? {
        let entries = store
            .zone_entries_at(&repo.repo_id, &zone, zone_seq)
            .await?;
        manifests.insert(
            zone,
            ZoneManifest::from_entries(entries).map_err(unreadable)?,
        );
    }
    scope_vcs::union_view_manifests(repo.repo_config.views(), &repo.view, &manifests)
        .map_err(unreadable)
}

fn file_responses(entries: Vec<UnionEntry>) -> Vec<RepoFileResponse> {
    entries
        .into_iter()
        .map(|entry| RepoFileResponse {
            path: entry.entry.path.as_str().to_string(),
            oid: entry.entry.object_id.to_hex(),
            tracked: true,
            label: entry.zone.into(),
        })
        .collect()
}

pub(crate) async fn files(
    state: &AppState,
    repo: &WebRepo,
    update: Option<&str>,
) -> Result<Vec<RepoFileResponse>, ApiError> {
    let entries = read_unchanged(state, &repo.0, async {
        match update {
            None => tree(state, &repo.0).await,
            Some(update) => tree_at(state, &repo.0, update).await,
        }
    });
    Ok(file_responses(entries.await?))
}

pub(crate) async fn file_sizes(
    state: &AppState,
    repo: &WebRepo,
) -> Result<Vec<(String, u64)>, ApiError> {
    Ok(read_unchanged(state, &repo.0, tree(state, &repo.0))
        .await?
        .into_iter()
        .map(|entry| {
            (
                entry.entry.path.as_str().to_string(),
                entry.entry.size_bytes,
            )
        })
        .collect())
}

pub(super) async fn rendered(
    state: &AppState,
    repo: &NativeRepo,
    (zone, entry): (&ZoneId, &ZoneEntry),
    published_only: bool,
) -> Result<ReviewFileContentResponse, ApiError> {
    let oid = entry.object_id.to_hex();
    if entry.size_bytes > MAX_RENDERED_TEXT_BYTES as u64 {
        return Ok(binary_content_response(&oid, entry.size_bytes));
    }
    let _permit = state.runtime_budgets.admit_native_vcs_read().await?;
    let source = NativeRepo {
        zones: vec![zone.clone()],
        ..repo.clone()
    };
    let ids = [entry.object_id];
    let loaded = storage::load_objects(state, &source, &ids, entry.size_bytes, published_only);
    let bytes = loaded
        .await?
        .remove(&entry.object_id)
        .ok_or_else(|| ApiError::conflict(format!("file content {oid} is no longer stored")))?;
    Ok(review_content_response_for_bytes(&oid, &bytes))
}

async fn stored_file(
    state: &AppState,
    repo: &NativeRepo,
    update: Option<&str>,
    path: &ScopePath,
) -> Result<Option<(ZoneId, ZoneEntry)>, ApiError> {
    let store = state.metadata.native_vcs();
    let stored = match update {
        None => store.live_path(&repo.repo_id, &repo.zones, path).await?,
        Some(update) => {
            let mut stored = Vec::new();
            for (zone, zone_seq) in zone_seqs_at(state, repo, update).await? {
                let entry = store
                    .path_versions_at(&repo.repo_id, &zone, std::slice::from_ref(path), zone_seq)
                    .await?
                    .remove(path)
                    .and_then(|state| state.entry);
                stored.extend(entry.map(|entry| (zone, entry)));
            }
            stored
        }
    };
    let mut shown = stored
        .into_iter()
        .filter(|(zone, _)| repo.shows(zone, path));
    let found = shown.next();
    if shown.next().is_some() {
        return Err(unreadable(format!(
            "{path} is stored in more than one zone"
        )));
    }
    Ok(found)
}

pub(crate) async fn file_content(
    state: &AppState,
    repo: &WebRepo,
    update: Option<&str>,
    path: &ScopePath,
) -> Result<RepoFileContentResponse, ApiError> {
    read_unchanged(state, &repo.0, content_of(state, repo, update, path)).await
}

async fn content_of(
    state: &AppState,
    repo: &WebRepo,
    update: Option<&str>,
    path: &ScopePath,
) -> Result<RepoFileContentResponse, ApiError> {
    let repo = &repo.0;
    let (zone, entry) = stored_file(state, repo, update, path)
        .await?
        .ok_or_else(|| ApiError::not_found("file not found"))?;
    Ok(RepoFileContentResponse {
        path: path.as_str().to_string(),
        oid: entry.object_id.to_hex(),
        content: rendered(state, repo, (&zone, &entry), true).await?,
        label: zone.into(),
        size_bytes: entry.size_bytes,
    })
}

#[derive(Debug, Deserialize, Serialize)]
struct HistoryCursor {
    version: u8,
    feed: HistoryFeed,
    repo_id: String,
    incarnation_id: String,
    view: ViewId,
    before: u64,
}

fn encode_cursor(repo: &NativeRepo, feed: HistoryFeed, before: u64) -> Result<String, ApiError> {
    let cursor = HistoryCursor {
        version: HISTORY_CURSOR_VERSION,
        feed,
        repo_id: repo.repo_id.clone(),
        incarnation_id: repo.incarnation_id.clone(),
        view: repo.view.clone(),
        before,
    };
    Ok(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&cursor).map_err(ApiError::internal)?))
}

fn parse_cursor(repo: &NativeRepo, feed: HistoryFeed, raw: &str) -> Result<u64, ApiError> {
    let invalid = || ApiError::bad_request("invalid history cursor");
    let decoded = URL_SAFE_NO_PAD.decode(raw).map_err(|_| invalid())?;
    let cursor: HistoryCursor = serde_json::from_slice(&decoded).map_err(|_| invalid())?;
    if cursor.version != HISTORY_CURSOR_VERSION {
        return Err(invalid());
    }
    if cursor.repo_id != repo.repo_id
        || cursor.incarnation_id != repo.incarnation_id
        || cursor.view != repo.view
        || cursor.feed != feed
    {
        return Err(ApiError::bad_request(
            "history cursor does not match the repository, view and feed",
        ));
    }
    Ok(cursor.before)
}

struct VisibleChange {
    change: NativeChange,
    time: Option<i64>,
}

impl VisibleChange {
    fn of(repo: &NativeRepo, mut change: NativeChange) -> Option<Self> {
        let shown = change
            .zones
            .iter()
            .flat_map(|zone| zone.ops.iter().map(move |op| (zone, op)))
            .filter(|(zone, op)| repo.shows(&zone.zone, op.path()))
            .count();
        let credit = credit(repo, &change, shown);
        (change.author_id, change.message) = (credit.author, credit.message);
        for zone in &mut change.zones {
            zone.ops.retain(|op| repo.shows(&zone.zone, op.path()));
        }
        change.zones.retain(|zone| !zone.ops.is_empty());
        let time = credit.time;
        (!change.zones.is_empty()).then_some(Self { change, time })
    }

    fn kind(&self) -> HistoryEntryKind {
        if self.change.author_id == REBUILD_AUTHOR {
            HistoryEntryKind::VisibilityChange
        } else {
            HistoryEntryKind::Push
        }
    }

    fn file_count(&self) -> usize {
        self.change.zones.iter().map(|zone| zone.ops.len()).sum()
    }

    fn id(&self) -> String {
        self.change.change_id.to_hex()
    }

    fn author(&self) -> Option<&str> {
        let author = self.change.author_id.as_str();
        (!matches!(author, "" | REBUILD_AUTHOR)).then_some(author)
    }

    fn author_label(&self, handles: &BTreeMap<String, String>) -> Option<String> {
        let author = self.author()?;
        github_change_author_label(author).or_else(|| handles.get(author).cloned())
    }

    fn matches(&self, search: Option<&str>) -> bool {
        search.is_none_or(|search| {
            let message = self.change.message.to_lowercase();
            message.contains(&search.to_lowercase())
        })
    }
}

async fn scan(
    state: &AppState,
    repo: &NativeRepo,
    mut window: NativeChangeWindow,
    search: Option<&str>,
    feed: HistoryFeed,
    wanted: usize,
) -> Result<Vec<VisibleChange>, ApiError> {
    let store = state.metadata.native_vcs();
    let author = match feed {
        HistoryFeed::All => NativeAuthorFilter::All,
        HistoryFeed::Updates => NativeAuthorFilter::Exclude(REBUILD_AUTHOR),
        HistoryFeed::Visibility => NativeAuthorFilter::Only(REBUILD_AUTHOR),
    };
    let mut found = Vec::new();
    loop {
        let batch = store
            .changes(NativeChangeQuery {
                repo_id: &repo.repo_id,
                zones: &repo.zones,
                window,
                search,
                redacted_message: (!repo.is_full()).then_some(PROJECTED_MESSAGE),
                author,
                limit: HISTORY_SCAN_BATCH,
            })
            .await?;
        let exhausted = batch.len() < HISTORY_SCAN_BATCH;
        for change in batch {
            window = match window {
                NativeChangeWindow::Before(_) => NativeChangeWindow::Before(Some(change.repo_seq)),
                NativeChangeWindow::After(_) => NativeChangeWindow::After(change.repo_seq),
            };
            if let Some(visible) =
                VisibleChange::of(repo, change).filter(|visible| visible.matches(search))
            {
                found.push(visible);
                if found.len() == wanted {
                    return Ok(found);
                }
            }
        }
        if exhausted {
            return Ok(found);
        }
    }
}

async fn author_handles(
    state: &AppState,
    changes: &[VisibleChange],
) -> Result<BTreeMap<String, String>, ApiError> {
    let authors = changes.iter().filter_map(VisibleChange::author);
    read::handles(state, authors.map(str::to_string)).await
}

fn quiet_visibility() -> HistoryVisibilitySummaryResponse {
    HistoryVisibilitySummaryResponse {
        entered_count: 0,
        left_count: 0,
    }
}

pub(crate) async fn history_page(
    state: &AppState,
    repo: &WebRepo,
    feed: HistoryFeed,
    before: Option<&str>,
    search: Option<&str>,
) -> Result<HistoryPageResponse, ApiError> {
    let repo = &repo.0;
    read_unchanged(state, repo, page_of(state, repo, feed, before, search)).await
}

async fn page_of(
    state: &AppState,
    repo: &NativeRepo,
    feed: HistoryFeed,
    before: Option<&str>,
    search: Option<&str>,
) -> Result<HistoryPageResponse, ApiError> {
    let before = before
        .map(|raw| parse_cursor(repo, feed, raw))
        .transpose()?;
    let search = search.map(str::trim).filter(|search| !search.is_empty());
    let mut changes = scan(
        state,
        repo,
        NativeChangeWindow::Before(before),
        search,
        feed,
        HISTORY_PAGE_SIZE + 1,
    )
    .await?;
    let next_cursor = if changes.len() > HISTORY_PAGE_SIZE {
        changes.truncate(HISTORY_PAGE_SIZE);
        changes
            .last()
            .map(|last| encode_cursor(repo, feed, last.change.repo_seq))
            .transpose()?
    } else {
        None
    };
    let head_oid = if before.is_none() && search.is_none() && feed == HistoryFeed::All {
        changes.first().map(VisibleChange::id)
    } else {
        scan(
            state,
            repo,
            NativeChangeWindow::Before(None),
            None,
            HistoryFeed::All,
            1,
        )
        .await?
        .first()
        .map(VisibleChange::id)
    };
    let handles = author_handles(state, &changes).await?;
    Ok(HistoryPageResponse {
        feed,
        view: repo.view.clone().into(),
        repo_id: repo.repo_id.clone(),
        generation: repo.incarnation_id.clone(),
        head_oid,
        entries: changes
            .iter()
            .map(|change| HistoryEntrySummaryResponse {
                occurred_at_unix: change.time,
                id: change.id(),
                source_id: change.id(),
                parent_id: None,
                kind: change.kind().into(),
                author: change.author_label(&handles),
                message: change.change.message.clone(),
                file_change_count: change.file_count(),
                visibility_summary: quiet_visibility(),
                views: None,
            })
            .collect(),
        next_cursor,
    })
}

struct FileChange {
    zone: ZoneId,
    path: ScopePath,
    old: Option<ZoneEntry>,
    new: Option<ZoneEntry>,
}

impl FileChange {
    fn kind(&self) -> FileChangeKind {
        match (&self.old, &self.new) {
            (None, _) => FileChangeKind::Added,
            (Some(_), None) => FileChangeKind::Deleted,
            (Some(_), Some(_)) => FileChangeKind::Modified,
        }
    }
}

fn mode_name(mode: FileMode) -> String {
    match mode {
        FileMode::Regular => "100644",
        FileMode::Executable => "100755",
        FileMode::Symlink => "120000",
    }
    .to_string()
}

fn file_response(file: &FileChange) -> HistoryEntryFileResponse {
    HistoryEntryFileResponse {
        path: file.path.as_str().to_string(),
        kind: file.kind().into(),
        old_mode: file.old.as_ref().map(|entry| mode_name(entry.mode)),
        new_mode: file.new.as_ref().map(|entry| mode_name(entry.mode)),
        old_oid: file.old.as_ref().map(|entry| entry.object_id.to_hex()),
        new_oid: file.new.as_ref().map(|entry| entry.object_id.to_hex()),
        label: file.zone.clone().into(),
    }
}

async fn file_changes(
    state: &AppState,
    repo: &NativeRepo,
    change: &VisibleChange,
) -> Result<Vec<FileChange>, ApiError> {
    let mut files = Vec::new();
    for zone in &change.change.zones {
        let paths = zone
            .ops
            .iter()
            .map(|op| op.path().clone())
            .collect::<Vec<_>>();
        let mut previous = previous_entries(state, repo, zone, &paths).await?;
        for op in &zone.ops {
            files.push(FileChange {
                zone: zone.zone.clone(),
                path: op.path().clone(),
                old: previous.remove(op.path()),
                new: applied(op),
            });
        }
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

async fn previous_entries(
    state: &AppState,
    repo: &NativeRepo,
    zone: &NativeChangeZone,
    paths: &[ScopePath],
) -> Result<BTreeMap<ScopePath, ZoneEntry>, ApiError> {
    if zone.zone_seq <= 1 {
        return Ok(BTreeMap::new());
    }
    Ok(state
        .metadata
        .native_vcs()
        .path_versions_at(&repo.repo_id, &zone.zone, paths, zone.zone_seq - 1)
        .await?
        .into_iter()
        .filter_map(|(path, state)| state.entry.map(|entry| (path, entry)))
        .collect())
}

async fn visible_change(
    state: &AppState,
    repo: &NativeRepo,
    entry_id: &str,
) -> Result<VisibleChange, ApiError> {
    let not_found = || ApiError::not_found(format!("history entry {entry_id} not found"));
    let change_id = ChangeId::from_hex(entry_id).map_err(|_| not_found())?;
    state
        .metadata
        .native_vcs()
        .change(&repo.repo_id, &repo.zones, &change_id)
        .await?
        .and_then(|change| VisibleChange::of(repo, change))
        .ok_or_else(not_found)
}

pub(crate) async fn history_entry(
    state: &AppState,
    repo: &WebRepo,
    entry_id: &str,
) -> Result<HistoryEntryDetailResponse, ApiError> {
    let repo = &repo.0;
    read_unchanged(state, repo, entry_of(state, repo, entry_id)).await
}

async fn entry_of(
    state: &AppState,
    repo: &NativeRepo,
    entry_id: &str,
) -> Result<HistoryEntryDetailResponse, ApiError> {
    let change = visible_change(state, repo, entry_id).await?;
    let repo_seq = change.change.repo_seq;
    let older = scan(
        state,
        repo,
        NativeChangeWindow::Before(Some(repo_seq)),
        None,
        HistoryFeed::All,
        1,
    )
    .await?;
    let newer = scan(
        state,
        repo,
        NativeChangeWindow::After(repo_seq),
        None,
        HistoryFeed::All,
        1,
    )
    .await?;
    let files = file_changes(state, repo, &change).await?;
    let handles = author_handles(state, std::slice::from_ref(&change)).await?;
    Ok(HistoryEntryDetailResponse {
        native_commits: None,
        view: repo.view.clone().into(),
        repo_id: repo.repo_id.clone(),
        occurred_at_unix: change.time,
        id: change.id(),
        source_id: change.id(),
        older_source_id: older.first().map(VisibleChange::id),
        newer_source_id: newer.first().map(VisibleChange::id),
        kind: change.kind().into(),
        author: change.author_label(&handles),
        message: change.change.message.clone(),
        file_change_count: files.len(),
        visibility_summary: quiet_visibility(),
        files: files.iter().map(file_response).collect(),
        visibility_changes: Vec::new(),
        views: None,
    })
}

async fn file_diff(
    state: &AppState,
    repo: &NativeRepo,
    zone: &ZoneId,
    path: &ScopePath,
    (old, new): (Option<&ZoneEntry>, Option<&ZoneEntry>),
) -> Result<ReviewFileDiffResponse, ApiError> {
    let kind = match (old, new) {
        (None, _) => FileChangeKind::Added,
        (Some(_), None) => FileChangeKind::Deleted,
        (Some(_), Some(_)) => FileChangeKind::Modified,
    };
    let old_content = match old {
        Some(entry) => Some(rendered(state, repo, (zone, entry), true).await?),
        None => None,
    };
    let new_content = match new {
        Some(entry) => Some(rendered(state, repo, (zone, entry), true).await?),
        None => None,
    };
    Ok(ReviewFileDiffResponse {
        path: path.as_str().to_string(),
        old_path: None,
        kind: kind.into(),
        old_mode: old.map(|entry| mode_name(entry.mode)),
        new_mode: new.map(|entry| mode_name(entry.mode)),
        old_content,
        new_content,
        patch: None,
    })
}

pub(crate) async fn history_file_diff(
    state: &AppState,
    repo: &WebRepo,
    entry_id: &str,
    path: &ScopePath,
) -> Result<ReviewFileDiffResponse, ApiError> {
    let repo = &repo.0;
    read_unchanged(state, repo, entry_diff(state, repo, entry_id, path)).await
}

async fn entry_diff(
    state: &AppState,
    repo: &NativeRepo,
    entry_id: &str,
    path: &ScopePath,
) -> Result<ReviewFileDiffResponse, ApiError> {
    let change = visible_change(state, repo, entry_id).await?;
    let (zone, op) = change
        .change
        .zones
        .iter()
        .find_map(|zone| {
            zone.ops
                .iter()
                .find(|op| op.path() == path)
                .map(|op| (zone, op))
        })
        .ok_or_else(|| ApiError::not_found("file not found"))?;
    let old = previous_entries(state, repo, zone, std::slice::from_ref(path))
        .await?
        .remove(path);
    let new = applied(op);
    file_diff(state, repo, &zone.zone, path, (old.as_ref(), new.as_ref())).await
}
