use crate::storage_runtime::{encryption_key_from_env, s3_backend_from_env};
use scope_postgres::db::{
    MetadataStore, NativeVcsStore,
    native_integrity::{Inline, Report, Slab},
};
use scope_storage::{BackendErrorKind, ObjectBackend};
use scope_vcs::{
    Incarnation, MasterKey, ObjectId, SlabReader, blob_id, derive_zone_kek, inline_key_version,
    open_inline_object, slab_key_version, slab_storage_key,
};
use std::sync::Arc;
use tokio::io::AsyncReadExt;

pub(crate) fn backend() -> anyhow::Result<Arc<dyn ObjectBackend>> {
    #[cfg(feature = "local-dev")]
    if crate::dev::is_local_dev_env() {
        let root = crate::config::data_dir(&crate::config::git_repo_root());
        return crate::storage_runtime::file_backend_from_env(&root.join("objects"));
    }
    s3_backend_from_env()
}

pub async fn run(database_url: String, repo_id: &str) -> anyhow::Result<()> {
    let store = MetadataStore::connect(database_url).await?;
    let keys = crate::native_vcs_key_ring_from_env(&encryption_key_from_env()?)?;
    let report = check(
        &store.native_vcs(),
        repo_id,
        backend()?.as_ref(),
        |version| keys.get(version),
    )
    .await?;
    println!("{}", serde_json::to_string(&report)?);
    anyhow::ensure!(report.verified(), "native storage verification failed");
    Ok(())
}

pub(crate) async fn check<'a>(
    store: &NativeVcsStore,
    repo_id: &str,
    backend: &dyn ObjectBackend,
    key: impl Fn(u32) -> Option<&'a MasterKey>,
) -> anyhow::Result<Report> {
    let (mut snapshot, mut report) = store.integrity_snapshot(repo_id).await?;
    while let Some(inline) = snapshot.next_inline().await? {
        report.inline_bytes += inline.bytes.len() as u64;
        check_inline(&mut report, inline, &key);
    }
    while let Some(slab) = snapshot.next_slab().await? {
        if slab.retired {
            report.retired_bytes += slab.record.compressed_bytes;
            *report.retired_by_key.entry(slab.key_version).or_default() += 1;
        } else {
            report.slab_bytes += slab.record.compressed_bytes;
            *report.slabs_by_key.entry(slab.key_version).or_default() += 1;
        }
        check_slab(&mut report, slab, backend, &key).await;
    }
    while let Some(location) = snapshot.next_archive().await? {
        *report
            .archives_by_key
            .entry(location.key_version)
            .or_default() += 1;
        let label = format!(
            "{} archive {}-{}",
            location.zone, location.first_seq, location.last_seq
        );
        let Some(master) = key(location.key_version) else {
            report
                .unavailable
                .record(format!("{label} key {}", location.key_version));
            continue;
        };
        if location.incarnation_id != report.incarnation_id
            || !canonical_slab(
                &report.repo_id,
                &report.incarnation_id,
                &location.zone,
                &location.slab_id,
                &location.object_key,
            )
        {
            report.corrupt.record(format!("{label} location"));
            continue;
        }
        let Some(bytes) = read_object(
            backend,
            &location.object_key,
            location.stored_bytes,
            &label,
            &mut report,
        )
        .await
        else {
            continue;
        };
        let kek = derive_zone_kek(
            master,
            &report.repo_id,
            &report.incarnation_id,
            &location.zone,
        );
        let archived = SlabReader::open(&bytes, &kek).and_then(|reader| {
            if hex::encode(reader.slab_id()) != location.slab_id {
                return Err(scope_vcs::VcsError::Integrity("archive slab identity"));
            }
            reader.read_object(&location.digest)
        });
        match archived {
            Ok(Some(raw))
                if snapshot
                    .archive_matches(&location, &raw)
                    .await
                    .unwrap_or(false) => {}
            _ => report
                .corrupt
                .record(format!("{label} content or retained history")),
        }
    }
    while let Some(pending) = snapshot.next_pending().await? {
        let label = format!("{} pending slab {}", pending.zone, pending.slab_id);
        if !canonical_slab(
            &pending.repo_id,
            &pending.incarnation_id,
            &pending.zone,
            &pending.slab_id,
            &pending.object_key,
        ) {
            report.corrupt.record(format!("{label} location"));
            continue;
        }
        match backend.read(&pending.object_key).await {
            Ok(reader) => {
                let mut header = Vec::new();
                if reader.take(128).read_to_end(&mut header).await.is_err() {
                    report.unavailable.record(format!("{label} read"));
                } else if let Ok(version) = slab_key_version(&header) {
                    *report.pending_by_key.entry(version).or_default() += 1;
                    if key(version).is_none() {
                        report.unavailable.record(format!("{label} key {version}"));
                    }
                } else {
                    report.corrupt.record(format!("{label} header"));
                }
            }
            Err(error) if error.kind() == BackendErrorKind::NotFound => {
                report.pending_without_object += 1
            }
            Err(_) => report.unavailable.record(label),
        }
    }
    snapshot.finish().await?;
    if report.verified() {
        for zone in report.zones.values_mut() {
            if zone.head > zone.history_floor {
                zone.earliest_replayable_delta = Some(zone.history_floor + 1);
            }
        }
    }
    Ok(report)
}

fn check_inline<'a>(
    report: &mut Report,
    inline: Inline,
    key: impl Fn(u32) -> Option<&'a MasterKey>,
) {
    let label = || format!("{} inline {}", inline.zone, inline.id);
    let Ok(version) = inline_key_version(&inline.bytes) else {
        report.corrupt.record(format!("{} header", label()));
        return;
    };
    *report.inline_by_key.entry(version).or_default() += 1;
    let Some(master) = key(version) else {
        report
            .unavailable
            .record(format!("{} key {version}", label()));
        return;
    };
    let repo = Incarnation {
        repo_id: &report.repo_id,
        incarnation_id: &report.incarnation_id,
    };
    let kek = derive_zone_kek(master, repo.repo_id, repo.incarnation_id, &inline.zone);
    let result = ObjectId::from_hex(&inline.id)
        .and_then(|id| open_inline_object(&kek, repo, &id, &inline.bytes));
    match result {
        Ok(bytes) if bytes.len() as i64 == inline.size && blob_id(&bytes).to_hex() == inline.id => {
        }
        Ok(_) => report.corrupt.record(format!("{} size or hash", label())),
        Err(error) => report.corrupt.record(format!("{} {error}", label())),
    }
}

fn canonical_slab(
    repo: &str,
    incarnation: &str,
    zone: &scope_domain::views::ZoneId,
    id: &str,
    key: &str,
) -> bool {
    id.len() == 32
        && id.bytes().all(|b| b.is_ascii_hexdigit())
        && slab_storage_key(repo, incarnation, zone, id) == key
}

async fn check_slab<'a>(
    report: &mut Report,
    mut slab: Slab,
    backend: &dyn ObjectBackend,
    key: impl Fn(u32) -> Option<&'a MasterKey>,
) {
    let record = &slab.record;
    let label = format!("{} slab {}", record.zone, record.slab_id);
    if !slab.retired && slab.members.is_empty() {
        report.unreferenced.record(label.clone());
    }
    if record.incarnation_id != report.incarnation_id
        || !canonical_slab(
            &report.repo_id,
            &report.incarnation_id,
            &record.zone,
            &record.slab_id,
            &record.object_key,
        )
    {
        report.corrupt.record(format!("{label} location"));
        return;
    }
    let Some(master) = key(slab.key_version) else {
        report
            .unavailable
            .record(format!("{label} key {}", slab.key_version));
        return;
    };
    let Some(bytes) = read_object(
        backend,
        &record.object_key,
        record.compressed_bytes,
        &label,
        report,
    )
    .await
    else {
        return;
    };
    let kek = derive_zone_kek(
        master,
        &report.repo_id,
        &report.incarnation_id,
        &record.zone,
    );
    let reader = match SlabReader::open(&bytes, &kek) {
        Ok(reader) => reader,
        Err(error) => {
            report.corrupt.record(format!("{label} {error}"));
            return;
        }
    };
    if hex::encode(reader.slab_id()) != record.slab_id {
        report.corrupt.record(format!("{label} identity"));
        return;
    }
    if !slab.retired {
        if let Some(wrapped_key) = slab.wrapped_key.as_deref()
            && wrapped_key != reader.directory().wrapped_key()
        {
            report
                .corrupt
                .record(format!("{label} wrapped key metadata"));
        }
        if let Some(frame_table) = slab.frame_table.as_deref()
            && frame_table != reader.directory().frame_table().as_slice()
        {
            report
                .corrupt
                .record(format!("{label} frame table metadata"));
        }
    }
    let result = reader.visit_blobs(|id, bytes| {
        if blob_id(bytes) != id {
            report.corrupt.record(format!("{label} blob {id} hash"));
        }
        match slab.members.remove(&id.to_hex()) {
            Some(member) => {
                if member.size != bytes.len() as u64 {
                    report.corrupt.record(format!("{label} blob {id} size"));
                }
                if !slab.retired
                    && let (Some(frame_index), Some(frame_offset)) =
                        (member.frame_index, member.frame_offset)
                {
                    let matches = reader.locate(&id).is_some_and(|loc| {
                        i32::try_from(loc.frame_index).ok() == Some(frame_index)
                            && i32::try_from(loc.offset_in_frame).ok() == Some(frame_offset)
                    });
                    if !matches {
                        report
                            .corrupt
                            .record(format!("{label} blob {id} location metadata"));
                    }
                }
            }
            None if !slab.retired => report.unreferenced.record(format!("{label} member {id}")),
            _ => {}
        }
    });
    if let Err(error) = result {
        report.corrupt.record(format!("{label} {error}"));
        return;
    }
    for id in slab.members.into_keys() {
        report.missing.record(format!("{label} member {id}"));
    }
}

async fn read_object(
    backend: &dyn ObjectBackend,
    object_key: &str,
    expected: u64,
    label: &str,
    report: &mut Report,
) -> Option<Vec<u8>> {
    let reader = match backend.read(object_key).await {
        Ok(reader) => reader,
        Err(error) => {
            match error.kind() {
                BackendErrorKind::NotFound => report.missing.record(label.to_owned()),
                BackendErrorKind::Unavailable => report.unavailable.record(label.to_owned()),
            }
            return None;
        }
    };
    let mut bytes = Vec::new();
    if reader
        .take(expected.min(256 * 1024 * 1024) + 1)
        .read_to_end(&mut bytes)
        .await
        .is_err()
    {
        report.unavailable.record(format!("{label} read"));
        return None;
    }
    if bytes.len() as u64 != expected {
        report.corrupt.record(format!("{label} length"));
        return None;
    }
    Some(bytes)
}
