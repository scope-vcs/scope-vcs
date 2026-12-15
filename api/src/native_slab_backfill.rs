use crate::storage_runtime::encryption_key_from_env;
use scope_postgres::db::{MetadataStore, NativeSlabLocationCoverage, NativeVcsStore};
use scope_storage::ObjectBackend;
use scope_vcs::{MasterKey, derive_zone_kek, slab_storage_key};
use serde::Serialize;

pub const DEFAULT_BACKFILL_LIMIT: u64 = 64;
pub const MAX_BACKFILL_LIMIT: u64 = 1024;

#[derive(Debug, Serialize)]
pub struct BackfillReport {
    pub repo_id: String,
    pub incarnation_id: String,
    pub limit: u64,
    pub slabs_scanned: u64,
    pub slabs_populated: u64,
    pub objects_populated: u64,
    pub transferred_bytes: u64,
    pub coverage: NativeSlabLocationCoverage,
}

pub async fn run(database_url: String, repo_id: &str, limit: u64) -> anyhow::Result<()> {
    anyhow::ensure!(
        (1..=MAX_BACKFILL_LIMIT).contains(&limit),
        "backfill limit must be between 1 and {MAX_BACKFILL_LIMIT}"
    );
    let store = MetadataStore::connect(database_url).await?;
    let keys = crate::native_vcs_key_ring_from_env(&encryption_key_from_env()?)?;
    let report = populate(
        &store.native_vcs(),
        repo_id,
        limit,
        crate::native_integrity::backend()?.as_ref(),
        |version| keys.get(version),
    )
    .await?;
    println!("{}", serde_json::to_string(&report)?);
    Ok(())
}

pub(crate) async fn populate<'a>(
    store: &NativeVcsStore,
    repo_id: &str,
    limit: u64,
    backend: &dyn ObjectBackend,
    key: impl Fn(u32) -> Option<&'a MasterKey>,
) -> anyhow::Result<BackfillReport> {
    anyhow::ensure!(
        (1..=MAX_BACKFILL_LIMIT).contains(&limit),
        "backfill limit must be between 1 and {MAX_BACKFILL_LIMIT}"
    );
    let batch = store.slabs_missing_locations(repo_id, limit).await?;
    let mut slabs_scanned = 0_u64;
    let mut slabs_populated = 0_u64;
    let mut objects_populated = 0_u64;
    let mut transferred_bytes = 0_u64;

    for slab in &batch.slabs {
        let record = &slab.record;
        let expected_key = slab_storage_key(
            &record.repo_id,
            &record.incarnation_id,
            &record.zone,
            &record.slab_id,
        );
        anyhow::ensure!(
            record.object_key == expected_key,
            "slab {} has noncanonical object key",
            record.slab_id
        );
        let master = key(slab.key_version).ok_or_else(|| {
            anyhow::anyhow!(
                "native VCS key version {} is unavailable for slab {}",
                slab.key_version,
                record.slab_id
            )
        })?;
        let kek = derive_zone_kek(
            master,
            &record.repo_id,
            &record.incarnation_id,
            &record.zone,
        );
        let slab_ref = crate::vcs::SlabRef {
            zone: record.zone.clone(),
            slab_id: record.slab_id.clone(),
            object_key: record.object_key.clone(),
            compressed_bytes: record.compressed_bytes,
        };
        let (directory, bytes) =
            crate::vcs::load_slab_directory_for_backfill(backend, &slab_ref, kek)
                .await
                .map_err(|error| {
                    anyhow::anyhow!("failed loading slab {}: {error:?}", record.slab_id)
                })?;
        let wrapped_key = directory.wrapped_key();
        let frame_table = directory.frame_table();
        let counts = store
            .populate_slab_locations(slab, &wrapped_key, &frame_table, directory.objects())
            .await?;
        slabs_scanned += 1;
        transferred_bytes += bytes;
        if counts.slab_updated || counts.objects_updated > 0 {
            slabs_populated += 1;
        }
        objects_populated += counts.objects_updated;
    }

    let coverage = store
        .slab_location_coverage(repo_id, &batch.incarnation_id)
        .await?;
    Ok(BackfillReport {
        repo_id: repo_id.to_owned(),
        incarnation_id: batch.incarnation_id,
        limit,
        slabs_scanned,
        slabs_populated,
        objects_populated,
        transferred_bytes,
        coverage,
    })
}
