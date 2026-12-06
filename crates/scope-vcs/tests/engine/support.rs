use scope_domain::{
    policy::ScopePath,
    repo_config::{RepoConfig, RepoConfigFileRule},
    views::{ViewDefinition, ViewId, ViewReaders, ViewZones, Views, ZoneId},
};
use scope_vcs::{
    ChangeId, DeltaOp, FileMode, MainHistory, VersionSide, ZoneDelta, ZoneEntry, ZoneManifest,
    blob_id,
};

pub(crate) struct ManifestHistory<'a, F> {
    pub(crate) base: &'a ZoneManifest,
    pub(crate) head: &'a ZoneManifest,
    pub(crate) last_modified: F,
}

impl<F: Fn(&ScopePath) -> Option<u64>> MainHistory for ManifestHistory<'_, F> {
    fn last_modified(&self, path: &ScopePath) -> Option<u64> {
        (self.last_modified)(path)
    }

    fn base_entry(&self, path: &ScopePath) -> Option<VersionSide> {
        self.base.get(path).map(VersionSide::from)
    }

    fn head_entry(&self, path: &ScopePath) -> Option<VersionSide> {
        self.head.get(path).map(VersionSide::from)
    }
}

pub(crate) fn path(raw: &str) -> ScopePath {
    ScopePath::parse(raw).unwrap()
}

pub(crate) fn zone(raw: &str) -> ZoneId {
    ZoneId::parse(raw).unwrap()
}

pub(crate) fn view(raw: &str) -> ViewId {
    ViewId::parse(raw).unwrap()
}

pub(crate) fn entry(raw: &str, contents: &[u8]) -> ZoneEntry {
    ZoneEntry {
        path: path(raw),
        mode: FileMode::Regular,
        object_id: blob_id(contents),
        size_bytes: contents.len() as u64,
    }
}

pub(crate) fn upsert(raw: &str, contents: &[u8]) -> DeltaOp {
    DeltaOp::Upsert {
        path: path(raw),
        mode: FileMode::Regular,
        object_id: blob_id(contents),
        size_bytes: contents.len() as u64,
    }
}

pub(crate) fn delete(raw: &str) -> DeltaOp {
    DeltaOp::Delete { path: path(raw) }
}

pub(crate) fn manifest(entries: &[(&str, &[u8])]) -> ZoneManifest {
    ZoneManifest::from_entries(
        entries
            .iter()
            .map(|(raw, contents)| entry(raw, contents))
            .collect(),
    )
    .unwrap()
}

pub(crate) fn delta(parent_seq: u64, ops: Vec<DeltaOp>) -> ZoneDelta {
    ZoneDelta {
        zone_seq: parent_seq + 1,
        change_id: ChangeId::from_bytes([7; 16]),
        parent_seq,
        author_id: "author".into(),
        message: "change".into(),
        occurred_at_unix: 1_700_000_000,
        ops: ZoneDelta::sorted_ops(ops),
    }
}

pub(crate) fn deterministic_bytes(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed ^ 0x9e37_79b9_7f4a_7c15;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[0]
        })
        .collect()
}

pub(crate) fn partner_views() -> Views {
    let partner = ViewDefinition {
        id: view("partner-agent"),
        name: "Partner agent".into(),
        zones: ViewZones::Some([zone("public"), zone("partner")].into()),
        readers: ViewReaders::Assigned,
    };
    Views::new(
        vec![zone("public"), zone("partner"), zone("private")],
        Views::builtin().iter().cloned().chain([partner]).collect(),
    )
    .unwrap()
}

pub(crate) fn partner_config() -> RepoConfig {
    let mut config = RepoConfig::with_default_zone(zone("public"));
    config.views = partner_views();
    config.files.rules = vec![
        RepoConfigFileRule {
            path: "/partner/**".into(),
            zone: zone("partner"),
        },
        RepoConfigFileRule {
            path: "/secret/**".into(),
            zone: zone("private"),
        },
    ];
    config.validate().unwrap();
    config
}
