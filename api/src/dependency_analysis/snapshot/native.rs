use super::{MAX_SOURCE_BYTES, check_cancellation, deterministic_failure};
use crate::{state::AppState, vcs::load_dependency_objects};
use scope_domain::{repository::RepositoryIncarnation, views::ZoneId};
use scope_git_process::ProcessCancellation;
use scope_vcs::ObjectId;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

#[derive(Clone, Copy)]
pub(super) enum NativeSource<'a> {
    Published,
    Request(&'a BTreeMap<ObjectId, Vec<u8>>),
}

#[derive(Default)]
pub(in crate::dependency_analysis) struct NativeTargets {
    zones: BTreeSet<ZoneId>,
    objects: BTreeMap<ObjectId, (u64, Vec<PathBuf>)>,
}

impl NativeTargets {
    pub(super) fn add(
        &mut self,
        (zone, id): &(ZoneId, ObjectId),
        size_bytes: u64,
        path: PathBuf,
    ) -> anyhow::Result<()> {
        self.zones.insert(zone.clone());
        let (expected, paths) = self
            .objects
            .entry(*id)
            .or_insert_with(|| (size_bytes, Vec::new()));
        if *expected != size_bytes {
            anyhow::bail!("dependency source object size does not match metadata");
        }
        paths.push(path);
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    pub(super) async fn write(
        self,
        state: &AppState,
        incarnation: &RepositoryIncarnation,
        source: NativeSource<'_>,
        cancellation: &ProcessCancellation,
    ) -> anyhow::Result<()> {
        let empty = BTreeMap::new();
        let (published_only, merged) = match source {
            NativeSource::Published => (true, &empty),
            NativeSource::Request(merged) => (false, merged),
        };
        let ids = self
            .objects
            .keys()
            .filter(|id| !merged.contains_key(id))
            .copied()
            .collect::<Vec<_>>();
        let loaded = if ids.is_empty() {
            BTreeMap::new()
        } else {
            check_cancellation(cancellation)?;
            let zones = self.zones.into_iter().collect::<Vec<_>>();
            let load = load_dependency_objects(
                state,
                incarnation,
                (&zones, published_only),
                &ids,
                MAX_SOURCE_BYTES as u64,
            );
            tokio::select! {
                loaded = load => loaded.map_err(|error| anyhow::anyhow!(error.into_operator_diagnostic()))?,
                () = cancellation.cancelled() => anyhow::bail!("dependency snapshot was canceled"),
            }
        };
        for (id, (size_bytes, paths)) in self.objects {
            let Some(bytes) = merged
                .get(&id)
                .or_else(|| loaded.get(&id))
                .filter(|bytes| bytes.len() as u64 == size_bytes)
            else {
                return Err(match source {
                    NativeSource::Published => {
                        anyhow::anyhow!("dependency snapshot native object is unavailable")
                    }
                    NativeSource::Request(_) => {
                        deterministic_failure("dependency snapshot request object is unavailable")
                    }
                });
            };
            for path in paths {
                check_cancellation(cancellation)?;
                tokio::fs::write(&path, bytes).await?;
            }
        }
        Ok(())
    }
}
