use crate::{
    auth::viewer::Viewer,
    error::ApiError,
    http::{
        file_diffs::review_file_diff_response_for_blobs,
        responses::{
            HistoryEntryFileDiffRequest, HistoryEntryRequest, HistoryFeed, HistoryPageRequest,
            ReviewFileDiffResponse, history_entry_detail_response, history_page_response,
            repo_scope_path,
        },
    },
    repo_access::find_read_access,
    state::AppState,
};
use axum::{
    Json,
    extract::{Path, Query, State},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use scope_domain::{
    history::{HistoryEntry, HistoryEntryFile},
    projection::NativeCommitLabels,
    repository::access::RepositoryAccessContext,
    views::ViewId,
};
use serde::{Deserialize, Serialize};

const HISTORY_PAGE_SIZE: usize = 50;
const HISTORY_CURSOR_VERSION: u8 = 4;

#[derive(Debug, Deserialize, Serialize)]
struct HistoryCursor {
    version: u8,
    feed: HistoryFeed,
    repo_id: String,
    view: ViewId,
    generation: String,
    boundary_position: u64,
}

pub(crate) async fn get_history_page(
    State(state): State<AppState>,
    Path((owner, repo_name)): Path<(String, String)>,
    Query(input): Query<HistoryPageRequest>,
    viewer: Viewer,
) -> Result<Json<crate::http::responses::HistoryPageResponse>, ApiError> {
    if let Some(repo) = crate::vcs::web::web_repo(
        &state,
        viewer.user_id(),
        &owner,
        &repo_name,
        input.view.clone().map(Into::into),
    )
    .await?
    {
        return Ok(Json(
            crate::vcs::web::history_page(
                &state,
                &repo,
                input.feed.unwrap_or_default(),
                input.before.as_deref(),
                input.search.as_deref(),
            )
            .await?,
        ));
    }
    let (repo, view) = repo_and_view(&state, &viewer, &owner, &repo_name, input.view).await?;
    let feed = input.feed.unwrap_or_default();
    let boundary = input
        .before
        .as_deref()
        .map(|cursor| parse_history_cursor(cursor, &repo.record.id, &view, feed))
        .transpose()?;
    let page = state
        .metadata
        .repositories()
        .repository_history_page(scope_postgres::db::RepositoryHistoryQuery {
            incarnation: &repo.incarnation(),
            change_version: repo.record.change_version,
            view: &view,
            feed: feed.into(),
            before: boundary.as_ref(),
            entry_source_id: None,
            search: input.search.as_deref(),
            limit: HISTORY_PAGE_SIZE as u64,
        })
        .await?;
    let history = page.view;
    let entries = history.entries.as_slice();
    let next_cursor = page
        .next_boundary
        .as_ref()
        .map(|boundary| encode_history_cursor(&repo.record.id, &view, feed, boundary))
        .transpose()?;

    let users = state
        .metadata
        .auth()
        .users_by_ids(entries.iter().filter_map(|entry| entry.author.clone()))
        .await?;
    Ok(Json(history_page_response(
        feed,
        &history,
        &repo.views,
        entries,
        next_cursor,
        page.head_oid,
        &users,
    )))
}

async fn history_entry_page(
    state: &AppState,
    repo: &RepositoryAccessContext,
    view: &ViewId,
    entry_id: &str,
) -> Result<scope_postgres::db::RepositoryHistoryPage, ApiError> {
    Ok(state
        .metadata
        .repositories()
        .repository_history_page(scope_postgres::db::RepositoryHistoryQuery {
            incarnation: &repo.incarnation(),
            change_version: repo.record.change_version,
            view,
            feed: scope_domain::history::HistoryFeed::All,
            before: None,
            entry_source_id: Some(entry_id),
            search: None,
            limit: 1,
        })
        .await?)
}

pub(crate) async fn get_history_entry(
    State(state): State<AppState>,
    Path((owner, repo_name, entry_id)): Path<(String, String, String)>,
    Query(input): Query<HistoryEntryRequest>,
    viewer: Viewer,
) -> Result<Json<crate::http::responses::HistoryEntryDetailResponse>, ApiError> {
    if let Some(repo) = crate::vcs::web::web_repo(
        &state,
        viewer.user_id(),
        &owner,
        &repo_name,
        input.view.clone().map(Into::into),
    )
    .await?
    {
        return Ok(Json(
            crate::vcs::web::history_entry(&state, &repo, &entry_id).await?,
        ));
    }
    let (repo, view) = repo_and_view(&state, &viewer, &owner, &repo_name, input.view).await?;
    let page = history_entry_page(&state, &repo, &view, &entry_id).await?;
    let history = page.view;
    let entry = history_entry_for_id(&history.entries, &entry_id)?;
    let neighbors = page.neighbors.unwrap_or_default();

    let users = state
        .metadata
        .auth()
        .users_by_ids(entry.author.iter().cloned())
        .await?;
    let native_details = match &entry.native_commits {
        Some(native) => {
            crate::use_cases::native_commit_details::native_commit_details(
                &state,
                &repo.incarnation(),
                native_commit_labels(&state, &repo, entry).await?,
                &native.commits,
            )
            .await?
        }
        None => Default::default(),
    };
    Ok(Json(history_entry_detail_response(
        &history,
        &repo.views,
        entry,
        neighbors,
        &users,
        &native_details,
    )?))
}

pub(crate) async fn get_history_entry_file_diff(
    State(state): State<AppState>,
    Path((owner, repo_name, entry_id)): Path<(String, String, String)>,
    Query(input): Query<HistoryEntryFileDiffRequest>,
    viewer: Viewer,
) -> Result<Json<ReviewFileDiffResponse>, ApiError> {
    if let Some(repo) = crate::vcs::web::web_repo(
        &state,
        viewer.user_id(),
        &owner,
        &repo_name,
        input.view.clone().map(Into::into),
    )
    .await?
    {
        if input.commit_oid.is_some() || input.visibility_change.is_some() {
            return Err(ApiError::not_found(format!(
                "file {} not found",
                input.path
            )));
        }
        let path = repo_scope_path(&input.path)?;
        return Ok(Json(
            crate::vcs::web::history_file_diff(&state, &repo, &entry_id, &path).await?,
        ));
    }
    let (repo, view) = repo_and_view(&state, &viewer, &owner, &repo_name, input.view).await?;
    let page = history_entry_page(&state, &repo, &view, &entry_id).await?;
    let history = page.view;
    let entry = history_entry_for_id(&history.entries, &entry_id)?;
    let path = repo_scope_path(&input.path)?;
    if input.commit_oid.is_some() && input.visibility_change.is_some() {
        return Err(ApiError::bad_request(
            "commit_oid and visibility_change cannot be combined",
        ));
    }
    let native_file;
    let file = if let Some(oid) = input.commit_oid.as_deref() {
        let native = entry
            .native_commits
            .as_ref()
            .ok_or_else(|| ApiError::not_found("native commit not found in history entry"))?;
        let commit = native
            .commits
            .iter()
            .find(|commit| commit.oid == oid)
            .ok_or_else(|| ApiError::not_found("native commit not found in history entry"))?;
        let details = crate::use_cases::native_commit_details::native_commit_details(
            &state,
            &repo.incarnation(),
            native_commit_labels(&state, &repo, entry).await?,
            std::slice::from_ref(commit),
        )
        .await?;
        let change = details
            .get(oid)
            .and_then(|details| details.changes.iter().find(|change| change.path == path))
            .ok_or_else(|| ApiError::not_found(format!("file {path} not found")))?;
        native_file = crate::http::responses::native_history_file(change);
        &native_file
    } else {
        history_entry_file(entry, path.as_str(), input.visibility_change.as_deref())?
    };

    Ok(Json(
        history_entry_file_diff_response(&state, &repo, file).await?,
    ))
}

fn history_entry_file<'a>(
    entry: &'a HistoryEntry,
    path: &str,
    visibility_change: Option<&str>,
) -> Result<&'a HistoryEntryFile, ApiError> {
    let file = match visibility_change {
        Some(id) => entry
            .visibility_changes
            .iter()
            .find(|change| change.id == id && change.path.as_str() == path)
            .and_then(|change| change.file.as_ref())
            .filter(|file| file.path.as_str() == path),
        None => entry.files.iter().find(|file| file.path.as_str() == path),
    };
    file.ok_or_else(|| ApiError::not_found(format!("file {path} not found")))
}

pub(crate) async fn repo_and_view(
    state: &AppState,
    viewer: &Viewer,
    owner: &str,
    repo_name: &str,
    requested_view: Option<scope_api_contract::ViewId>,
) -> Result<(RepositoryAccessContext, ViewId), ApiError> {
    let repo = find_read_access(state, owner, repo_name, viewer.user_id()).await?;
    let view = match requested_view {
        Some(view) => view.into(),
        None => repo.access.required_reader_view()?.clone(),
    };
    if !repo.can_read_view(&view) {
        return Err(ApiError::forbidden("view access required"));
    }
    Ok((repo, view))
}

fn encode_history_cursor(
    repo_id: &str,
    view: &ViewId,
    feed: HistoryFeed,
    boundary: &scope_postgres::db::RepositoryHistoryBoundary,
) -> Result<String, ApiError> {
    let cursor = HistoryCursor {
        version: HISTORY_CURSOR_VERSION,
        feed,
        repo_id: repo_id.to_string(),
        view: view.clone(),
        generation: boundary.generation.clone(),
        boundary_position: boundary.position,
    };
    let encoded = serde_json::to_vec(&cursor).map_err(ApiError::internal)?;
    Ok(URL_SAFE_NO_PAD.encode(encoded))
}

fn parse_history_cursor(
    value: &str,
    repo_id: &str,
    view: &ViewId,
    feed: HistoryFeed,
) -> Result<scope_postgres::db::RepositoryHistoryBoundary, ApiError> {
    let invalid = || ApiError::bad_request("invalid history cursor");
    let decoded = URL_SAFE_NO_PAD.decode(value).map_err(|_| invalid())?;
    let cursor: HistoryCursor = serde_json::from_slice(&decoded).map_err(|_| invalid())?;
    if cursor.version != HISTORY_CURSOR_VERSION || cursor.boundary_position > i64::MAX as u64 {
        return Err(invalid());
    }
    if cursor.repo_id != repo_id || &cursor.view != view || cursor.feed != feed {
        return Err(ApiError::bad_request(
            "history cursor does not match the repository, view and feed",
        ));
    }
    Ok(scope_postgres::db::RepositoryHistoryBoundary {
        generation: cursor.generation,
        position: cursor.boundary_position,
    })
}

async fn native_commit_labels(
    state: &AppState,
    repo: &RepositoryAccessContext,
    entry: &HistoryEntry,
) -> Result<NativeCommitLabels, ApiError> {
    let policy = state
        .metadata
        .repositories()
        .repository_policy(repo)
        .await?;
    Ok(NativeCommitLabels::new(
        entry
            .files
            .iter()
            .map(|file| (file.path.clone(), file.label.clone())),
        policy,
        repo.views.clone(),
    ))
}

fn history_entry_for_id<'a>(
    entries: &'a [HistoryEntry],
    entry_source_id: &str,
) -> Result<&'a HistoryEntry, ApiError> {
    entries
        .iter()
        .find(|entry| entry.source_id == entry_source_id)
        .ok_or_else(|| ApiError::not_found(format!("history entry {entry_source_id} not found")))
}

async fn history_entry_file_diff_response(
    state: &AppState,
    repo: &RepositoryAccessContext,
    file: &HistoryEntryFile,
) -> Result<ReviewFileDiffResponse, ApiError> {
    let head = state
        .metadata
        .repositories()
        .repository_content_source(&repo.incarnation())
        .await?;
    review_file_diff_response_for_blobs(
        state,
        head.as_ref().map(|head| (repo.incarnation(), head)),
        file.path.as_str().to_string(),
        file.kind,
        file.old_content.as_ref(),
        file.new_content.as_ref(),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_is_bound_to_repository_view_feed_and_version() {
        let boundary = scope_postgres::db::RepositoryHistoryBoundary {
            generation: "generation-1".into(),
            position: 50,
        };
        let encoded = encode_history_cursor(
            "owner/repo",
            &ViewId::parse("public").unwrap(),
            HistoryFeed::Updates,
            &boundary,
        )
        .unwrap();

        assert_eq!(
            parse_history_cursor(
                &encoded,
                "owner/repo",
                &ViewId::parse("public").unwrap(),
                HistoryFeed::Updates
            )
            .unwrap(),
            boundary
        );
        assert!(
            parse_history_cursor(
                &encoded,
                "owner/repo",
                &ViewId::parse("private").unwrap(),
                HistoryFeed::Updates
            )
            .is_err()
        );
        assert!(
            parse_history_cursor(
                &encoded,
                "owner/other",
                &ViewId::parse("public").unwrap(),
                HistoryFeed::Updates
            )
            .is_err()
        );
        assert!(
            parse_history_cursor(
                "not-a-cursor",
                "owner/repo",
                &ViewId::parse("public").unwrap(),
                HistoryFeed::Updates,
            )
            .is_err()
        );
        assert!(
            parse_history_cursor(
                &encoded,
                "owner/repo",
                &ViewId::parse("public").unwrap(),
                HistoryFeed::All
            )
            .is_err()
        );
        let mut cursor: HistoryCursor =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(&encoded).unwrap()).unwrap();
        cursor.version = HISTORY_CURSOR_VERSION - 1;
        let old = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&cursor).unwrap());
        assert!(
            parse_history_cursor(
                &old,
                "owner/repo",
                &ViewId::parse("public").unwrap(),
                HistoryFeed::Updates
            )
            .is_err()
        );
        cursor.version = HISTORY_CURSOR_VERSION;
        cursor.boundary_position = u64::MAX;
        let overflow = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&cursor).unwrap());
        assert!(
            parse_history_cursor(
                &overflow,
                "owner/repo",
                &ViewId::parse("public").unwrap(),
                HistoryFeed::Updates
            )
            .is_err()
        );
    }
}
