use crate::support::{path, upsert, view, zone};
use scope_vcs::{
    ApplyMode, ApplyRequest, ChangeId, DeltaOp, MasterKey, OpenResponse, UploadedObject,
    WireObject, ZoneFrontierSummary, chunking::blob_id, derive_zone_kek, slab_storage_key,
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
    assert_eq!(
        serde_json::from_value::<OpenResponse>(json).unwrap(),
        response
    );
}

#[test]
fn apply_requests_name_their_mode_and_reject_malformed_bytes() {
    let request = ApplyRequest {
        ticket_id: "ticket".into(),
        message: "change".into(),
        ops: vec![upsert("/a.txt", b"a"), DeltaOp::Delete { path: path("/b") }],
        uploaded_objects: vec![UploadedObject {
            object_id: blob_id(b"a"),
            bytes: b"a".to_vec(),
        }],
        mode: ApplyMode::Request {
            request_id: "req_1".into(),
        },
    };
    let json = serde_json::to_value(&request).unwrap();
    assert_eq!(json["mode"]["kind"], "request");
    assert_eq!(json["ops"][1]["op"], "delete");
    assert_eq!(
        serde_json::from_value::<ApplyRequest>(json.clone()).unwrap(),
        request
    );
    let mut malformed = json;
    malformed["uploaded_objects"][0]["bytes"] = "not base64!".into();
    assert!(serde_json::from_value::<ApplyRequest>(malformed).is_err());
}

#[test]
fn slab_storage_keys_hide_repository_and_zone_names() {
    let key = slab_storage_key("owner/repo", &zone("private"), "ab");
    assert!(key.starts_with("vcs/slabs/v1/"));
    assert!(key.ends_with("/ab.slab"));
    assert!(!key.contains("owner") && !key.contains("private"));
    assert_ne!(key, slab_storage_key("owner/repo", &zone("public"), "ab"));
    assert_ne!(key, slab_storage_key("owner/other", &zone("private"), "ab"));
    let master = MasterKey::derive_from_root(&[9; 32], 1);
    let kek = derive_zone_kek(&master, "owner/repo", &zone("private"));
    assert_eq!(kek.key_version(), 1);
    assert_eq!(kek.zone(), &zone("private"));
}
