use super::storage;
use crate::{
    background_work::{BackgroundLoop, BackgroundWork, Cadence, Readiness},
    error::ApiError,
    state::AppState,
};
use scope_postgres::db::{NativeInlineCandidate, NativeInlineReplacement, NativeRotationCursor};
use scope_vcs::{
    Incarnation, MasterKeyRing, VcsError, derive_zone_kek, inline_key_version, seal_inline_object,
};
use std::{collections::BTreeMap, time::Duration};

const ROTATION_ROWS: u64 = 64;
const ROTATION_BYTES: u64 = 2 * 1024 * 1024;
const ROTATION_DELAY: Duration = Duration::from_secs(1);
const ROTATION_IDLE: Duration = Duration::from_secs(15 * 60);

type Replacements = BTreeMap<(String, String), Vec<NativeInlineReplacement>>;

fn reseal(keys: &MasterKeyRing, object: &NativeInlineCandidate) -> Result<Vec<u8>, ApiError> {
    let version = inline_key_version(&object.sealed).map_err(storage::vcs_error)?;
    let repo = Incarnation {
        repo_id: &object.repo_id,
        incarnation_id: &object.incarnation_id,
    };
    let reader = storage::reader_kek(keys, repo, &object.zone, version)?;
    let bytes = storage::open_inline(&reader, repo, &object.object_id, &object.sealed)?;
    if bytes.len() as u64 != object.size_bytes {
        return Err(storage::vcs_error(VcsError::Integrity("inline blob size")));
    }
    let writer = derive_zone_kek(
        keys.active(),
        repo.repo_id,
        repo.incarnation_id,
        &object.zone,
    );
    let replacement =
        seal_inline_object(&writer, repo, &object.object_id, &bytes).map_err(storage::vcs_error)?;
    storage::open_inline(&writer, repo, &object.object_id, &replacement)?;
    Ok(replacement)
}

fn prepare_replacements(
    keys: &MasterKeyRing,
    objects: Vec<NativeInlineCandidate>,
) -> (Replacements, Option<ApiError>) {
    let mut updates = Replacements::new();
    let mut failure = None;
    for object in objects {
        let replacement = match reseal(keys, &object) {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::error!(repo_id=object.repo_id,zone=%object.zone,id=%object.object_id,?error,"native inline object could not be rotated");
                failure = Some(error);
                continue;
            }
        };
        updates
            .entry((object.repo_id, object.incarnation_id))
            .or_default()
            .push(NativeInlineReplacement {
                zone: object.zone,
                object_id: object.object_id,
                original: object.sealed,
                replacement,
            });
    }
    (updates, failure)
}

pub(crate) async fn rotate_inline_page(
    state: &AppState,
    after: &mut NativeRotationCursor,
    max_rows: u64,
    max_bytes: u64,
) -> Result<usize, ApiError> {
    let store = state.metadata.native_vcs();
    let (next, objects) = store
        .inline_rotation_page(
            after,
            state.native_rollout.repos(),
            state.vcs_master_keys.active().key_version(),
            max_rows,
            max_bytes,
        )
        .await?;
    *after = next;
    let keys = state.vcs_master_keys.clone();
    let (updates, mut failure) =
        tokio::task::spawn_blocking(move || prepare_replacements(&keys, objects))
            .await
            .map_err(|error| {
                ApiError::internal_message(format!("inline rotation task failed: {error}"))
            })?;
    let mut rotated = 0;
    for ((repo_id, incarnation_id), replacements) in updates {
        let repo = Incarnation {
            repo_id: &repo_id,
            incarnation_id: &incarnation_id,
        };
        rotated += replacements.len();
        if let Err(error) = store.replace_inline_objects(repo, replacements).await {
            failure = Some(error.into());
        }
    }
    failure.map_or(Ok(rotated), Err)
}

impl BackgroundWork {
    pub(crate) fn start_inline_rotation(&mut self) {
        let stopping = self.stopping();
        self.spawn_with_progress(
            BackgroundLoop {
                name: "native VCS inline key rotation",
                cadence: Cadence::AfterPass {
                    delay: ROTATION_DELAY,
                    wakeup: None,
                },
                readiness: Readiness::SchemaRequired,
            },
            NativeRotationCursor::default(),
            move |state, mut after| {
                let mut stopped = stopping.clone();
                async move {
                    match rotate_inline_page(&state, &mut after, ROTATION_ROWS, ROTATION_BYTES)
                        .await
                    {
                        Ok(rotated) => {
                            if rotated > 0 {
                                tracing::info!(
                                    rotated,
                                    version = state.vcs_master_keys.active().key_version(),
                                    "rotated native VCS inline objects"
                                );
                            }
                            if rotated == 0 {
                                tokio::select! {
                                    _ = stopped.set() => (),
                                    _ = tokio::time::sleep(ROTATION_IDLE) => (),
                                }
                            }
                            (after, Ok(()))
                        }
                        Err(error) => (after, Err(error)),
                    }
                }
            },
        );
    }
}
