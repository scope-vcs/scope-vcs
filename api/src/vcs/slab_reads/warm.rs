use super::{
    DirectoryWarm, MAX_SLAB_READ_BYTES, SlabIo, SlabReads, WEB_RANGE_THRESHOLD, cache::CacheKey,
    directory_probe_bytes,
};
use crate::{
    state::AppState,
    use_cases::request_revision_list::MAX_RENDERED_TEXT_BYTES,
    vcs::{access::NativeRepo, storage::SlabRef},
};
use futures_util::{StreamExt as _, stream};
use scope_domain::views::ZoneId;
use scope_vcs::Incarnation;
use std::{
    sync::PoisonError,
    time::{Duration, Instant},
};

const WARM_MAX_DIRECTORY_SLABS: usize = 4;
const WARM_DIRECTORY_PROBE_BUDGET_BYTES: u64 = 512 * 1024;
pub(super) const WARM_CONCURRENCY: usize = 4;
pub(super) const WARM_COOLDOWN: Duration = Duration::from_secs(30);
const MAX_WARM_COOLDOWN_ENTRIES: usize = 256;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct WarmKey {
    pub(super) repo_id: String,
    pub(super) incarnation_id: String,
    pub(super) zone_heads: Vec<(ZoneId, u64)>,
}

impl SlabReads {
    pub(super) fn claim_warm(&self, key: WarmKey, now: Instant) -> bool {
        let mut recent = self
            .recent_warms
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(pos) = recent.iter().position(|(candidate, _)| *candidate == key) {
            if now.saturating_duration_since(recent[pos].1) < WARM_COOLDOWN {
                return false;
            }
            recent.remove(pos);
        }
        recent.push_back((key, now));
        while recent.len() > MAX_WARM_COOLDOWN_ENTRIES {
            recent.pop_front();
        }
        true
    }
}

pub(super) fn plan_directory_targets(
    reads: &SlabReads,
    repo: Incarnation<'_>,
    slabs: Vec<SlabRef>,
) -> Vec<(SlabRef, CacheKey)> {
    if reads.enabled == Some(false) {
        return Vec::new();
    }
    let mut targets = Vec::new();
    let mut probe_bytes = 0_u64;
    for slab in slabs {
        if !(WEB_RANGE_THRESHOLD + 1..=MAX_SLAB_READ_BYTES).contains(&slab.compressed_bytes) {
            continue;
        }
        let key = CacheKey::new(repo, &slab);
        if reads.directories.contains(&key) || reads.skipped_warm_directories.contains(&key) {
            continue;
        }
        if targets.len() >= WARM_MAX_DIRECTORY_SLABS {
            break;
        }
        let probe = directory_probe_bytes(slab.compressed_bytes);
        if probe_bytes.saturating_add(probe) > WARM_DIRECTORY_PROBE_BUDGET_BYTES {
            continue;
        }
        probe_bytes = probe_bytes.saturating_add(probe);
        targets.push((slab, key));
    }
    targets
}

fn slab_refs(records: Vec<scope_postgres::db::NativeSlabRecord>) -> Vec<SlabRef> {
    records
        .into_iter()
        .map(|record| SlabRef {
            zone: record.zone,
            slab_id: record.slab_id,
            object_key: record.object_key,
            compressed_bytes: record.compressed_bytes,
        })
        .collect()
}

pub(in crate::vcs) fn on_web_tree_opened(
    state: &AppState,
    repo: &NativeRepo,
    mut zone_heads: Vec<(ZoneId, u64)>,
) {
    if repo.zones.is_empty() || state.slab_reads.enabled == Some(false) {
        return;
    }
    zone_heads.sort_by(|left, right| left.0.cmp(&right.0));
    let Ok(warm_job) = state.slab_reads.warm_jobs.clone().try_acquire_owned() else {
        return;
    };
    let warm_key = WarmKey {
        repo_id: repo.repo_id.clone(),
        incarnation_id: repo.incarnation_id.clone(),
        zone_heads,
    };
    if !state.slab_reads.claim_warm(warm_key, Instant::now()) {
        return;
    }
    let state = state.clone();
    let repo_id = repo.repo_id.clone();
    let incarnation_id = repo.incarnation_id.clone();
    let zones = repo.zones.clone();
    tokio::spawn(async move {
        let _warm_job = warm_job;
        let Ok(records) = state
            .metadata
            .native_vcs()
            .live_large_web_slabs(
                &repo_id,
                &incarnation_id,
                &zones,
                MAX_RENDERED_TEXT_BYTES as u64,
                WEB_RANGE_THRESHOLD,
                WARM_MAX_DIRECTORY_SLABS,
            )
            .await
        else {
            return;
        };
        let incarnation = Incarnation {
            repo_id: &repo_id,
            incarnation_id: &incarnation_id,
        };
        let targets = plan_directory_targets(&state.slab_reads, incarnation, slab_refs(records));
        if targets.is_empty() {
            return;
        }
        stream::iter(targets)
            .for_each_concurrent(WARM_CONCURRENCY, |(slab, key)| {
                let state = state.clone();
                let repo_id = repo_id.clone();
                let incarnation_id = incarnation_id.clone();
                async move {
                    let Ok(_io_slot) = state.slab_reads.warm_io_slots.acquire().await else {
                        return;
                    };
                    let incarnation = Incarnation {
                        repo_id: &repo_id,
                        incarnation_id: &incarnation_id,
                    };
                    let mut io = SlabIo::new(&state, &slab);
                    let start = Instant::now();
                    let result = io.warm_directory(&state, incarnation, &key).await;
                    if io.requests > 0 {
                        let outcome = match &result {
                            Ok(DirectoryWarm::Loaded) => "loaded",
                            Ok(DirectoryWarm::IndexExceedsProbe) => "index_exceeds_probe",
                            Ok(DirectoryWarm::UnsupportedRanges) => "unsupported",
                            Ok(DirectoryWarm::Skipped) => "skipped",
                            Err(_) => "error",
                        };
                        tracing::info!(
                            kind = "directory",
                            outcome,
                            requests = io.requests,
                            transferred_bytes = io.transferred,
                            slab_bytes = io.total,
                            elapsed_us = start.elapsed().as_micros() as u64,
                            success = matches!(result, Ok(DirectoryWarm::Loaded)),
                            "native VCS web directory warm"
                        );
                    }
                    if let Err(error) = result {
                        tracing::debug!(
                            ?error,
                            slab_id = %slab.slab_id,
                            "background web slab directory warm failed"
                        );
                    }
                }
            })
            .await;
    });
}
