use crate::support::{view, zone};
use scope_vcs::{
    ChangeId, MasterKey, NATIVE_PROTOCOL_VERSION, OpenResponse, WireObject, ZoneFrontierSummary,
    blob_id, derive_zone_kek, slab_storage_key,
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
