use super::{access::NativeRepo, keyed_locks::KeyedLocks, web::unreadable};
use crate::{
    error::ApiError,
    http::{
        conditional::weak_etag,
        responses::{RepoFileResponse, language_responses},
    },
    lru::Lru,
    state::AppState,
};
use axum::{
    body::{Body, Bytes},
    http::{HeaderValue, header::CONTENT_TYPE},
    response::{IntoResponse, Response},
};
use scope_domain::views::ZoneId;
use scope_postgres::db::NativeZoneFrontier;
use scope_vcs::{ObjectId, UnionEntry, ZoneManifest};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};

const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 512;
const ETAG_BYTES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ViewReply {
    Files,
    Languages,
}

type TreeId = [u8; 32];

#[derive(Clone, PartialEq, Eq)]
struct ReplyKey {
    tree: TreeId,
    reply: ViewReply,
    encoding: Option<HeaderValue>,
}

impl ReplyKey {
    fn lock_name(&self) -> String {
        let (tree, reply) = (hex::encode(self.tree), self.reply);
        format!("{tree}/{reply:?}/{:?}", self.encoding)
    }
}

#[derive(Clone)]
pub(crate) struct StoredJson {
    key: ReplyKey,
    pub(crate) bytes: Bytes,
    pub(crate) etag: Option<HeaderValue>,
}

impl StoredJson {
    fn new(tree: TreeId, reply: ViewReply, value: &impl Serialize) -> Result<Self, ApiError> {
        let json = serde_json::to_vec(value).map_err(ApiError::internal)?;
        let bytes = Bytes::from(json.into_boxed_slice());
        Ok(Self {
            key: ReplyKey {
                tree,
                reply,
                encoding: None,
            },
            etag: weak_etag(&bytes),
            bytes,
        })
    }
}

impl IntoResponse for StoredJson {
    fn into_response(self) -> Response {
        let json = HeaderValue::from_static("application/json");
        let mut response = ([(CONTENT_TYPE, json)], self.bytes.clone()).into_response();
        response.extensions_mut().insert(self);
        response
    }
}

pub(crate) struct ViewFiles {
    replies: Lru<ReplyKey, StoredJson>,
    building: KeyedLocks,
}

impl Default for ViewFiles {
    fn default() -> Self {
        Self {
            replies: Lru::new(MAX_BYTES, MAX_ENTRIES),
            building: KeyedLocks::default(),
        }
    }
}

impl ViewFiles {
    fn insert(&self, reply: StoredJson) {
        let bytes = reply.bytes.len() + ETAG_BYTES;
        self.replies
            .insert(reply.key.clone(), Arc::new(reply), bytes);
    }

    pub(crate) async fn encoded(
        &self,
        reply: StoredJson,
        encoding: HeaderValue,
        body: Body,
    ) -> Result<Bytes, ApiError> {
        let key = ReplyKey {
            encoding: Some(encoding),
            ..reply.key
        };
        if let Some(stored) = self.replies.get(&key) {
            return Ok(stored.bytes.clone());
        }
        let lock = self.building.get(&key.lock_name());
        let _building = lock.lock().await;
        if let Some(stored) = self.replies.get(&key) {
            return Ok(stored.bytes.clone());
        }
        let runtime = tokio::runtime::Handle::current();
        let bytes = tokio::task::spawn_blocking(move || {
            runtime.block_on(axum::body::to_bytes(body, usize::MAX))
        })
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?;
        self.insert(StoredJson {
            key,
            bytes: bytes.clone(),
            etag: reply.etag,
        });
        Ok(bytes)
    }
}

fn tree_id(repo: &NativeRepo, manifests: &BTreeMap<ZoneId, ObjectId>) -> Result<TreeId, ApiError> {
    let identity = serde_json::to_vec(&(
        &repo.repo_id,
        &repo.incarnation_id,
        &repo.view,
        &repo.policy_digest,
        manifests,
    ))
    .map_err(ApiError::internal)?;
    Ok(Sha256::digest(identity).into())
}

pub(super) async fn read(
    state: &AppState,
    repo: &NativeRepo,
    reply: ViewReply,
) -> Result<StoredJson, ApiError> {
    let cache = &state.view_files;
    let store = state.metadata.native_vcs();
    let manifests = store.zone_manifest_ids(&repo.repo_id, &repo.zones);
    let tree = tree_id(repo, &manifests.await?)?;
    let key = ReplyKey {
        tree,
        reply,
        encoding: None,
    };
    if let Some(stored) = cache.replies.get(&key) {
        return Ok((*stored).clone());
    }
    let lock = cache.building.get(&hex::encode(tree));
    let _building = lock.lock().await;
    if let Some(stored) = cache.replies.get(&key) {
        return Ok((*stored).clone());
    }
    #[cfg(test)]
    if let Ok(Some(change)) = super::AFTER_VIEW_FILES_LOOKUP.try_with(std::cell::Cell::take) {
        change.await;
    }
    let frontiers = store.zone_frontiers(&repo.repo_id, &repo.zones).await?;
    let repo = repo.clone();
    let (files, languages) = tokio::task::spawn_blocking(move || build(&repo, frontiers))
        .await
        .map_err(ApiError::internal)??;
    cache.insert(files.clone());
    cache.insert(languages.clone());
    Ok(match reply {
        ViewReply::Files => files,
        ViewReply::Languages => languages,
    })
}

fn build(
    repo: &NativeRepo,
    frontiers: BTreeMap<ZoneId, NativeZoneFrontier>,
) -> Result<(StoredJson, StoredJson), ApiError> {
    let mut ids = BTreeMap::new();
    let mut manifests = BTreeMap::new();
    for (zone, frontier) in frontiers {
        if let Some((id, bytes)) = frontier.manifest_id.zip(frontier.manifest) {
            let manifest = ZoneManifest::decode_canonical(&bytes).map_err(unreadable)?;
            ids.insert(zone.clone(), id);
            manifests.insert(zone, manifest);
        }
    }
    let tree = tree_id(repo, &ids)?;
    let entries = scope_vcs::union_view_manifests(repo.repo_config.views(), &repo.view, &manifests)
        .map_err(unreadable)?;
    drop(manifests);
    let sizes = entries
        .iter()
        .map(|entry| (entry.path().as_str(), entry.entry.size_bytes));
    let languages = StoredJson::new(tree, ViewReply::Languages, &language_responses(sizes))?;
    let files = StoredJson::new(tree, ViewReply::Files, &file_responses(entries))?;
    Ok((files, languages))
}

pub(super) fn file_responses(entries: Vec<UnionEntry>) -> Vec<RepoFileResponse> {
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
