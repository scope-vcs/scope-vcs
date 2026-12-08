use crate::support::{upsert, view, zone};
use scope_domain::repo_config::{
    HistoryRewriteAction, HistoryRewriteRequest, RepoConfig, RepoConfigFileRule,
};
use scope_vcs::{
    ApplyResponse, ChangeId, MasterKey, NATIVE_PROTOCOL_VERSION, OpenResponse, PrepareRequest,
    SyncResponse, WireObject, ZoneFrontierSummary, blob_id, derive_zone_kek, policy_digest,
    slab_storage_key,
};
use std::collections::BTreeMap;

#[test]
fn wire_bytes_travel_as_base64_strings_and_round_trip() {
    let contents = vec![0_u8, 1, 2, 250, 255];
    let object = WireObject {
        zone: zone("public"),
        id: blob_id(&contents),
        bytes: contents.clone(),
    };
    let json = serde_json::to_value(&object).unwrap();
    assert_eq!(json["bytes"], "AAEC+v8=");
    assert_eq!(json["zone"], "public");
    assert_eq!(serde_json::from_value::<WireObject>(json).unwrap(), object);

    let response = OpenResponse {
        protocol_version: NATIVE_PROTOCOL_VERSION,
        repo_id: "owner/repo".into(),
        incarnation_id: Some("inc-1".into()),
        view: view("public"),
        change_id: Some(ChangeId::from_bytes([3; 16])),
        zones: vec![ZoneFrontierSummary {
            zone: zone("public"),
            head_seq: 4,
            manifest_id: None,
        }],
        inline_manifests: BTreeMap::from([(zone("public"), b"manifest".to_vec())]),
        published_slabs: Vec::new(),
        manifest_chunks: Vec::new(),
        next_manifest_cursor: None,
    };
    let json = serde_json::to_value(&response).unwrap();
    assert_eq!(json["inline_manifests"]["public"], "bWFuaWZlc3Q=");
    assert_eq!(json["change_id"], "03".repeat(16));
    assert_eq!(json["protocol_version"], 1);
    assert_eq!(
        serde_json::from_value::<OpenResponse>(json).unwrap(),
        response
    );
}

#[test]
fn slab_storage_keys_hide_repository_and_zone_names() {
    let key = slab_storage_key("owner/repo", "repoi_1", &zone("private"), "ab");
    assert!(key.starts_with("vcs/slabs/v1/"));
    assert!(key.ends_with("/ab.slab"));
    assert!(!key.contains("owner") && !key.contains("private") && !key.contains("repoi"));
    for other in [
        slab_storage_key("owner/repo", "repoi_1", &zone("public"), "ab"),
        slab_storage_key("owner/other", "repoi_1", &zone("private"), "ab"),
        slab_storage_key("owner/repo", "repoi_2", &zone("private"), "ab"),
    ] {
        assert_ne!(key, other);
    }
    let master = MasterKey::derive_from_root(&[9; 32], 1);
    let kek = derive_zone_kek(&master, "owner/repo", "repoi_1", &zone("private"));
    assert_eq!(kek.key_version(), 1);
    assert_eq!(kek.zone(), &zone("private"));
}

#[test]
fn incarnation_and_policy_fields_are_optional_on_the_wire() {
    let mut prepare = PrepareRequest {
        expected_zone_seqs: BTreeMap::new(),
        ops: vec![upsert("/a.txt", b"a")],
        expected_incarnation_id: None,
    };
    let json = serde_json::to_value(&prepare).unwrap();
    assert!(json.get("expected_incarnation_id").is_none());
    assert_eq!(
        serde_json::from_value::<PrepareRequest>(json).unwrap(),
        prepare
    );
    prepare.expected_incarnation_id = Some("repoi_1".into());
    let json = serde_json::to_value(&prepare).unwrap();
    assert_eq!(json["expected_incarnation_id"], "repoi_1");
    assert_eq!(
        serde_json::from_value::<PrepareRequest>(json).unwrap(),
        prepare
    );

    let mut applied = ApplyResponse {
        change_id: ChangeId::from_bytes([5; 16]),
        frontier: BTreeMap::new(),
        committed_zones: BTreeMap::new(),
        merged_paths: 0,
        policy_digest: String::new(),
    };
    let json = serde_json::to_value(&applied).unwrap();
    assert!(json.get("policy_digest").is_none());
    assert_eq!(
        serde_json::from_value::<ApplyResponse>(json).unwrap(),
        applied
    );
    applied.policy_digest = "digest".into();
    let json = serde_json::to_value(&applied).unwrap();
    assert_eq!(json["policy_digest"], "digest");
    assert_eq!(
        serde_json::from_value::<ApplyResponse>(json).unwrap(),
        applied
    );
}

#[test]
fn policy_digests_track_file_rules_views_and_history_rewrites() {
    let base = RepoConfig::with_default_zone(zone("public"));
    let digest = policy_digest(&base);
    assert_eq!(digest.len(), 64);
    let mut with_deps = base.clone();
    with_deps.dependencies.roots = vec!["/tools/**".into()];
    assert_eq!(policy_digest(&with_deps), digest);

    let mut ruled = base.clone();
    ruled.files.rules = vec![RepoConfigFileRule {
        path: "/secret/**".into(),
        zone: zone("private"),
    }];
    assert_ne!(policy_digest(&ruled), digest);

    let mut redacted = base;
    redacted.history.rewrites = vec![HistoryRewriteRequest {
        path: "/leaked.txt".into(),
        action: HistoryRewriteAction::RedactHistory {
            to: zone("private"),
        },
    }];
    assert_ne!(policy_digest(&redacted), digest);

    let mut synced = SyncResponse {
        incarnation_id: Some("repoi_1".into()),
        change_id: None,
        frontier: BTreeMap::new(),
        deltas: BTreeMap::new(),
        objects: Vec::new(),
        published_slabs: Vec::new(),
        has_more: false,
    };
    let json = serde_json::to_value(&synced).unwrap();
    assert!(json.get("has_more").is_none());
    assert_eq!(
        serde_json::from_value::<SyncResponse>(json).unwrap(),
        synced
    );
    synced.has_more = true;
    let json = serde_json::to_value(&synced).unwrap();
    assert_eq!(json["has_more"], true);
    assert_eq!(
        serde_json::from_value::<SyncResponse>(json).unwrap(),
        synced
    );
}
