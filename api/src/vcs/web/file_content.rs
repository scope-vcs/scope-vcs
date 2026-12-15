use super::{
    NativeRepo, WebRepo, access::web_read_access_from_source, rendered, storage, tree_at,
    unreadable,
};
use crate::{
    error::ApiError,
    http::{
        file_diffs::{binary_content_response, review_content_response_for_bytes},
        responses::{RepoFileContentResponse, ReviewFileContentResponse},
    },
    state::AppState,
    use_cases::request_revision_list::MAX_RENDERED_TEXT_BYTES,
};
use scope_domain::{policy::ScopePath, views::ViewId};
use scope_postgres::db::{NativeLiveObjectPayload, NativeLivePathObject};

fn select_live_file_object(
    repo: &NativeRepo,
    path: &ScopePath,
    candidates: Vec<NativeLivePathObject>,
) -> Result<Option<NativeLivePathObject>, ApiError> {
    let mut shown = candidates
        .into_iter()
        .filter(|found| repo.zones.contains(&found.zone) && repo.shows(&found.zone, path));
    let found = shown.next();
    if shown.next().is_some() {
        return Err(unreadable(format!(
            "{path} is stored in more than one zone"
        )));
    }
    Ok(found)
}

async fn live_file_object(
    state: &AppState,
    repo: &NativeRepo,
    path: &ScopePath,
) -> Result<Option<NativeLivePathObject>, ApiError> {
    let candidates = state
        .metadata
        .native_vcs()
        .live_path_object(
            &repo.repo_id,
            &repo.zones,
            path,
            MAX_RENDERED_TEXT_BYTES as u64,
        )
        .await?;
    select_live_file_object(repo, path, candidates)
}

async fn live_file_response(
    state: &AppState,
    repo: &NativeRepo,
    path: &ScopePath,
    found: NativeLivePathObject,
) -> Result<RepoFileContentResponse, ApiError> {
    let oid = found.entry.object_id.to_hex();
    let label = found.zone.clone().into();
    let size_bytes = found.entry.size_bytes;
    Ok(RepoFileContentResponse {
        path: path.as_str().to_string(),
        oid,
        content: rendered_live(state, repo, found).await?,
        label,
        size_bytes,
    })
}

pub(crate) async fn live_file_content(
    state: &AppState,
    viewer_user_id: Option<&str>,
    owner: &str,
    repo_name: &str,
    view: Option<ViewId>,
    path: &ScopePath,
) -> Result<RepoFileContentResponse, ApiError> {
    let read = state
        .metadata
        .repositories()
        .live_file_read_source(
            owner,
            repo_name,
            viewer_user_id,
            path,
            MAX_RENDERED_TEXT_BYTES as u64,
        )
        .await?
        .ok_or_else(|| ApiError::not_found("file not found"))?;
    let policy_stale = read.source.policy_stale;
    let repo = web_read_access_from_source(state, read.source, owner, repo_name, view)
        .await
        .map_err(|error| {
            if error.kind == crate::error::ErrorKind::NotFound {
                ApiError::not_found("file not found")
            } else {
                error
            }
        })?;
    let found = if policy_stale {
        live_file_object(state, &repo, path).await?
    } else {
        select_live_file_object(&repo, path, read.objects)?
    }
    .ok_or_else(|| ApiError::not_found("file not found"))?;
    live_file_response(state, &repo, path, found).await
}

async fn rendered_live(
    state: &AppState,
    repo: &NativeRepo,
    found: NativeLivePathObject,
) -> Result<ReviewFileContentResponse, ApiError> {
    let oid = found.entry.object_id.to_hex();
    if found.entry.size_bytes > MAX_RENDERED_TEXT_BYTES as u64 {
        return Ok(binary_content_response(&oid, found.entry.size_bytes));
    }
    let _permit = state.runtime_budgets.admit_native_vcs_read().await?;
    if found
        .object_size_bytes
        .is_some_and(|size| size > found.entry.size_bytes)
    {
        return Err(storage::too_large(found.entry.size_bytes));
    }
    let missing = || ApiError::conflict(format!("file content {oid} is no longer stored"));
    let bytes = match found.payload {
        NativeLiveObjectPayload::Missing => return Err(missing()),
        NativeLiveObjectPayload::Inline(Some(sealed)) => {
            storage::open_inline_single(
                state,
                repo.incarnation(),
                found.zone,
                found.entry.object_id,
                sealed,
            )
            .await?
        }
        NativeLiveObjectPayload::Inline(None) => {
            let ids = [found.entry.object_id];
            storage::load_with_mode(
                state,
                (repo.incarnation(), std::slice::from_ref(&found.zone)),
                &ids,
                found.entry.size_bytes,
                true,
                storage::SlabRead::Web,
            )
            .await?
            .remove(&found.entry.object_id)
            .ok_or_else(missing)?
        }
        NativeLiveObjectPayload::Slab {
            slab_id,
            object_key,
            compressed_bytes,
        } => {
            let slab = storage::SlabRef {
                zone: found.zone,
                slab_id,
                object_key,
                compressed_bytes,
            };
            storage::open_slab(
                state,
                repo.incarnation(),
                &slab,
                vec![found.entry.object_id],
                storage::SlabRead::Web,
            )
            .await?
            .remove(&found.entry.object_id)
            .ok_or_else(missing)?
        }
    };
    Ok(review_content_response_for_bytes(&oid, &bytes))
}

pub(crate) async fn file_content(
    state: &AppState,
    repo: &WebRepo,
    update: &str,
    path: &ScopePath,
) -> Result<RepoFileContentResponse, ApiError> {
    let repo = &repo.0;
    let (zone, entry) = tree_at(state, repo, update)
        .await?
        .into_iter()
        .find(|entry| entry.path() == path)
        .map(|entry| (entry.zone, entry.entry))
        .ok_or_else(|| ApiError::not_found("file not found"))?;
    Ok(RepoFileContentResponse {
        path: path.as_str().to_string(),
        oid: entry.object_id.to_hex(),
        content: rendered(state, repo, (&zone, &entry), true).await?,
        label: zone.into(),
        size_bytes: entry.size_bytes,
    })
}
