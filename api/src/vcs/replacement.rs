use super::storage::{self, Incarnation};
use crate::{
    background_work::{BackgroundLoop, BackgroundWork, Cadence, Readiness},
    config::non_empty_env,
    error::ApiError,
    state::AppState,
};
use scope_postgres::db::{NativeSlabReplacement, NativeSlabWrite};
use scope_storage::BackendErrorKind;
use scope_vcs::{ObjectId, SlabReader, SlabWriter, VcsError, ZoneKek, blob_id, slab_storage_key};
use std::{collections::BTreeMap, time::Duration};
use tokio::io::AsyncReadExt;

impl BackgroundWork {
    pub(super) fn start_slab_replacement(&mut self) {
        if non_empty_env("SCOPE_NATIVE_VCS_REPLACE_SLABS").as_deref() == Some("true") {
            self.spawn(
                BackgroundLoop {
                    name: "native VCS slab replacement",
                    cadence: Cadence::AfterPass {
                        delay: Duration::from_secs(2),
                        wakeup: None,
                    },
                    readiness: Readiness::SchemaRequired,
                },
                |state| async move { replace_one(&state).await },
            );
        }
        if non_empty_env("SCOPE_NATIVE_VCS_DELETE_RETIRED_SLABS").as_deref() == Some("true") {
            self.spawn(
                BackgroundLoop {
                    name: "native VCS retired slab deletion",
                    cadence: Cadence::AfterPass {
                        delay: Duration::from_secs(600),
                        wakeup: None,
                    },
                    readiness: Readiness::SchemaRequired,
                },
                |state| async move { super::compaction::reclaim_retired_slabs(&state).await },
            );
        }
    }
}

pub(crate) async fn replace_one(state: &AppState) -> Result<(), ApiError> {
    let store = state.metadata.native_vcs();
    let Some(job) = store
        .claim_slab_replacement(state.vcs_master_keys.active().key_version())
        .await?
    else {
        return Ok(());
    };
    complete(state, job).await
}

pub(crate) async fn complete(state: &AppState, job: NativeSlabReplacement) -> Result<(), ApiError> {
    let store = state.metadata.native_vcs();
    let repo = Incarnation {
        repo_id: &job.source.repo_id,
        incarnation_id: &job.source.incarnation_id,
    };
    let source_kek = storage::reader_kek(
        &state.vcs_master_keys,
        repo,
        &job.source.zone,
        job.source_version,
    )?;
    let target_kek = storage::zone_kek(state, repo, &job.source.zone);
    let write = prepare(state, &job, source_kek, target_kek).await?;
    store.finish_slab_replacement(&job, write.as_ref()).await?;
    tracing::info!(
        repo_id = job.source.repo_id,
        slab_id = job.source.slab_id,
        live_objects = job.objects.len(),
        source_bytes = job.source.compressed_bytes,
        replacement_bytes = write.map(|slab| slab.compressed_bytes),
        "native VCS slab checked"
    );
    Ok(())
}

pub(crate) async fn prepare(
    state: &AppState,
    job: &NativeSlabReplacement,
    source_kek: ZoneKek,
    target_kek: ZoneKek,
) -> Result<Option<NativeSlabWrite>, ApiError> {
    let source = &job.source;
    let repo = Incarnation {
        repo_id: &source.repo_id,
        incarnation_id: &source.incarnation_id,
    };
    if source.object_key
        != slab_storage_key(
            repo.repo_id,
            repo.incarnation_id,
            &source.zone,
            &source.slab_id,
        )
        || source_kek.key_version() != job.source_version
        || target_kek.key_version() != job.target_version
    {
        return halt(state, job, VcsError::Integrity("source slab metadata")).await;
    }
    let bytes = read(state, job, &source.object_key, source.compressed_bytes).await?;
    let expected = job.objects.clone();
    let slab_id = source.slab_id.clone();
    let size = source.compressed_bytes;
    let sealed = tokio::task::spawn_blocking(move || {
        let objects = verified_objects(&bytes, &source_kek, &slab_id, size, &expected)?;
        let mut writer = SlabWriter::new(&target_kek)?;
        for (id, bytes) in objects {
            writer.append(id, &bytes)?;
        }
        writer.seal().map(|sealed| (sealed, target_kek))
    })
    .await
    .map_err(ApiError::internal)?;
    let (sealed, target_kek) = match sealed {
        Ok(slab) => slab,
        Err(error) => return halt(state, job, error).await,
    };
    let cost = sealed.bytes.len() as u64;
    let savings = source.compressed_bytes.saturating_sub(cost);
    if job.source_version == job.target_version && savings * 2 < cost {
        return Ok(None);
    }
    let write = storage::upload_slab(state, repo, &source.zone, sealed).await?;
    let bytes = read(state, job, &write.object_key, cost).await?;
    let expected = job.objects.clone();
    let slab_id = write.slab_id.clone();
    if let Err(error) = tokio::task::spawn_blocking(move || {
        verified_objects(&bytes, &target_kek, &slab_id, cost, &expected).map(drop)
    })
    .await
    .map_err(ApiError::internal)?
    {
        return halt(state, job, error).await;
    }
    Ok(Some(write))
}

async fn read(
    state: &AppState,
    job: &NativeSlabReplacement,
    key: &str,
    size: u64,
) -> Result<Vec<u8>, ApiError> {
    let reader = match state.object_backend.read(key).await {
        Ok(reader) => reader,
        Err(error) if error.kind() == BackendErrorKind::NotFound => {
            return halt(state, job, VcsError::Integrity("missing slab")).await;
        }
        Err(error) => return Err(ApiError::infrastructure_unavailable(error.to_string())),
    };
    let mut bytes = Vec::new();
    reader
        .take(size + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|error| ApiError::infrastructure_unavailable(error.to_string()))?;
    Ok(bytes)
}

async fn halt<T>(
    state: &AppState,
    job: &NativeSlabReplacement,
    error: VcsError,
) -> Result<T, ApiError> {
    state
        .metadata
        .native_vcs()
        .halt_slab_replacement(job)
        .await?;
    Err(storage::vcs_error(error))
}

fn verified_objects(
    bytes: &[u8],
    kek: &ZoneKek,
    slab_id: &str,
    size: u64,
    expected: &BTreeMap<ObjectId, u64>,
) -> Result<BTreeMap<ObjectId, Vec<u8>>, VcsError> {
    let reader = SlabReader::open(bytes, kek)?;
    if bytes.len() as u64 != size || hex::encode(reader.slab_id()) != slab_id {
        return Err(VcsError::Integrity("slab identity"));
    }
    let ids = expected.keys().copied().collect::<Vec<_>>();
    for (id, size) in expected {
        if reader.locate(id).map(|location| u64::from(location.length)) != Some(*size) {
            return Err(VcsError::Integrity("slab membership"));
        }
    }
    let objects = reader.read_objects(&ids)?;
    if objects.len() != expected.len() || objects.iter().any(|(id, bytes)| blob_id(bytes) != *id) {
        return Err(VcsError::Integrity("slab content"));
    }
    Ok(objects)
}
