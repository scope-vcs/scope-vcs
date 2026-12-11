use scope_service_runtime::env;
use scope_vcs::ObjectId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const PILOT: &str = "SCOPE_NATIVE_VCS_MAINTENANCE_REPOS";
const RESTORES: &str = "SCOPE_NATIVE_VCS_VERIFIED_RESTORES";

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VerifiedRestore {
    pub repo_id: String,
    pub incarnation_id: String,
    pub writer_version: u32,
    pub evidence: ObjectId,
    pub archived_through: BTreeMap<String, u64>,
    pub captured_at_unix: i64,
}

#[derive(Default, Serialize)]
pub(crate) struct NativeRollout {
    pub(crate) replace_slabs: bool,
    pub(crate) delete_retired: bool,
    pilot: BTreeSet<String>,
    restores: BTreeMap<String, VerifiedRestore>,
}

impl NativeRollout {
    pub(crate) fn from_env() -> anyhow::Result<Self> {
        let mut rollout = Self::parse(env::var(PILOT)?.as_deref(), env::var(RESTORES)?.as_deref())?;
        rollout.replace_slabs =
            env::parse(env::var, "SCOPE_NATIVE_VCS_REPLACE_SLABS")?.unwrap_or(false);
        rollout.delete_retired =
            env::parse(env::var, "SCOPE_NATIVE_VCS_DELETE_RETIRED_SLABS")?.unwrap_or(false);
        tracing::info!(
            repositories = rollout.pilot.len(),
            restores = rollout.restores.len(),
            "native maintenance rollout"
        );
        Ok(rollout)
    }

    pub(crate) fn record(
        &self,
        keys: &scope_vcs::MasterKeyRing,
        history: crate::config::NativeHistoryWindow,
        rotate_inline: bool,
    ) -> anyhow::Result<()> {
        let readers = keys
            .versions()
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let cohort = scope_vcs::blob_id(&serde_json::to_vec(self)?);
        tracing::info!(
            replica=env::var("RAILWAY_REPLICA_ID")?.as_deref().unwrap_or_default(),
            deployment=env::var("RAILWAY_DEPLOYMENT_ID")?.as_deref().unwrap_or_default(),
            archive=history.archive,evict=history.evict,prune=false, rotate_inline,
            replace_slabs=self.replace_slabs,delete_retired=self.delete_retired,
            keep_seqs=history.keep_seqs,keep_seconds=history.keep_seconds,
            writer=keys.active().key_version(), %readers,%cohort,
            "native VCS storage policy"
        );
        Ok(())
    }

    pub(crate) fn parse(pilot: Option<&str>, restores: Option<&str>) -> anyhow::Result<Self> {
        let mut rollout = Self::default();
        if let Some(pilot) = pilot.filter(|s| !s.trim().is_empty()) {
            for id in pilot.split(',').map(str::trim) {
                anyhow::ensure!(
                    !id.is_empty() && id != "*" && rollout.pilot.insert(id.to_owned()),
                    "{PILOT} must list distinct repository IDs"
                );
            }
        }
        if let Some(reports) = restores.filter(|s| !s.trim().is_empty()) {
            let reports: Vec<VerifiedRestore> = serde_json::from_str(reports)
                .map_err(|_| anyhow::anyhow!("invalid {RESTORES} report"))?;
            for report in reports {
                anyhow::ensure!(
                    (1..=i16::MAX as u32).contains(&report.writer_version)
                        && report
                            .archived_through
                            .values()
                            .all(|seq| i64::try_from(*seq).is_ok())
                        && !report.incarnation_id.is_empty()
                        && report.captured_at_unix > 0
                        && report.captured_at_unix
                            <= std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)?
                                .as_secs() as i64
                        && rollout.pilot.contains(&report.repo_id),
                    "{RESTORES} requires a pilot repository and valid restore details"
                );
                anyhow::ensure!(
                    rollout
                        .restores
                        .insert(report.repo_id.clone(), report)
                        .is_none(),
                    "{RESTORES} contains duplicate repositories"
                );
            }
        }
        Ok(rollout)
    }

    pub(crate) fn allows(&self, repo_id: &str) -> bool {
        self.pilot.contains(repo_id)
    }

    pub(crate) fn repos(&self) -> Vec<String> {
        self.pilot.iter().cloned().collect()
    }

    pub(crate) fn backups(&self, writer: u32) -> Vec<&VerifiedRestore> {
        self.restores
            .values()
            .filter(|entry| entry.writer_version == writer)
            .collect()
    }

    pub(crate) fn verified(
        &self,
        repo_id: &str,
        incarnation: &str,
        writer: u32,
    ) -> Option<&VerifiedRestore> {
        self.restores.get(repo_id).filter(|report| {
            report.incarnation_id == incarnation && report.writer_version == writer
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restoration_is_bound_to_the_pilot_incarnation_and_writer() {
        let release = VerifiedRestore {
            repo_id: "repo".into(),
            incarnation_id: "original".into(),
            writer_version: 2,
            evidence: scope_vcs::blob_id(b"verified"),
            archived_through: BTreeMap::from([("public".into(), 9)]),
            captured_at_unix: 123,
        };
        let report = serde_json::to_string(&[release]).unwrap();
        assert!(NativeRollout::parse(Some("*"), None).is_err());
        assert!(NativeRollout::parse(Some("another"), Some(&report)).is_err());
        let rollout = NativeRollout::parse(Some("repo,second"), Some(&report)).unwrap();
        assert!(rollout.verified("repo", "recreated", 2).is_none());
        assert!(rollout.verified("repo", "original", 1).is_none());
        assert!(rollout.verified("second", "original", 2).is_none());
        assert_eq!(
            rollout
                .verified("repo", "original", 2)
                .unwrap()
                .archived_through["public"],
            9
        );
    }
}
