use crate::support::{delete, entry, manifest, path, upsert};
use scope_vcs::{ChangeId, DeltaOp, VcsError, ZoneDelta, ZoneManifest};

fn delta(ops: Vec<DeltaOp>) -> ZoneDelta {
    ZoneDelta {
        zone_seq: 1,
        change_id: ChangeId::from_bytes([1; 16]),
        parent_seq: 0,
        author_id: String::new(),
        message: String::new(),
        occurred_at_unix: 0,
        ops: ZoneDelta::sorted_ops(ops),
    }
}

#[test]
fn manifests_sort_by_path_bytes_and_reject_shadowed_paths() {
    let sorted = manifest(&[("/b", b"2"), ("/a-z", b"1"), ("/a/c", b"3")]);
    let paths = sorted
        .entries()
        .iter()
        .map(|entry| entry.path.as_str())
        .collect::<Vec<_>>();
    assert_eq!(paths, ["/a-z", "/a/c", "/b"]);
    assert_eq!(
        ZoneManifest::from_entries(vec![entry("/a", b"1"), entry("/a/b", b"2")]),
        Err(VcsError::OverlappingPath(path("/a")))
    );
    assert_eq!(
        ZoneManifest::from_entries(vec![entry("/a", b"1"), entry("/a", b"2")]),
        Err(VcsError::OverlappingPath(path("/a")))
    );
}

#[test]
fn manifests_round_trip_with_a_version_byte_and_reject_tampering() {
    let original = manifest(&[("/README.md", b"hi"), ("/src/lib.rs", b"code")]);
    let encoded = original.encode_canonical();
    assert_eq!(encoded[0], 1);
    assert_eq!(ZoneManifest::decode_canonical(&encoded).unwrap(), original);
    let mut wrong_version = encoded.clone();
    wrong_version[0] = 2;
    assert_eq!(
        ZoneManifest::decode_canonical(&wrong_version),
        Err(VcsError::Malformed("zone manifest version"))
    );
    let mut truncated = encoded;
    truncated.pop();
    assert!(ZoneManifest::decode_canonical(&truncated).is_err());
    let empty = ZoneManifest::empty().encode_canonical();
    assert_eq!(
        ZoneManifest::decode_canonical(&empty).unwrap(),
        ZoneManifest::empty()
    );
}

#[test]
fn deltas_edit_add_and_delete_in_path_order_and_reject_invalid_results() {
    let base = manifest(&[
        ("/a", b"1"),
        ("/c/d", b"2"),
        ("/c/e", b"3"),
        ("/f", b"4"),
        ("/g", b"5"),
    ]);
    let applied = base.clone().apply_delta(&delta(vec![
        delete("/a"),
        upsert("/a/b", b"directory over file"),
        upsert("/c", b"file over directory"),
        delete("/c/d"),
        delete("/c/e"),
        upsert("/f", b"edited"),
        upsert("/z", b"added"),
    ]));
    assert_eq!(
        applied.unwrap(),
        manifest(&[
            ("/a/b", b"directory over file"),
            ("/c", b"file over directory"),
            ("/f", b"edited"),
            ("/g", b"5"),
            ("/z", b"added"),
        ])
    );
    for (ops, rejected) in [
        (vec![upsert("/a/b", b"x")], "/a/b"),
        (vec![upsert("/c", b"x"), delete("/c/d")], "/c"),
    ] {
        assert_eq!(
            base.clone().apply_delta(&delta(ops)),
            Err(VcsError::OverlappingPath(path(rejected)))
        );
    }
    assert!(matches!(
        base.apply_delta(&delta(vec![delete("/missing")])),
        Err(VcsError::InvalidDelta(_))
    ));
}
