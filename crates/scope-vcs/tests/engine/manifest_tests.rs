use crate::support::{delete, delta, entry, manifest, path, upsert};
use scope_vcs::{VcsError, ZoneManifest};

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
fn applying_a_delta_upserts_and_deletes_in_sorted_order() {
    let base = manifest(&[("/a", b"1"), ("/c", b"3"), ("/e", b"5")]);
    let next = base
        .apply_delta(&delta(
            4,
            vec![upsert("/d", b"4"), delete("/a"), upsert("/c", b"33")],
        ))
        .unwrap();
    assert_eq!(next, manifest(&[("/c", b"33"), ("/d", b"4"), ("/e", b"5")]));
}

#[test]
fn invalid_deltas_are_rejected() {
    let base = manifest(&[("/a", b"1")]);
    assert!(matches!(
        base.apply_delta(&delta(0, vec![delete("/missing")])),
        Err(VcsError::InvalidDelta(_))
    ));
    assert_eq!(
        base.apply_delta(&delta(0, vec![upsert("/a/child", b"x")])),
        Err(VcsError::OverlappingPath(path("/a/child")))
    );
    let mut skipped = delta(0, vec![upsert("/b", b"2")]);
    skipped.zone_seq = 5;
    assert!(matches!(
        base.apply_delta(&skipped),
        Err(VcsError::InvalidDelta(_))
    ));
    let replaced = base
        .apply_delta(&delta(0, vec![delete("/a"), upsert("/a/child", b"x")]))
        .unwrap();
    assert_eq!(replaced, manifest(&[("/a/child", b"x")]));
}

#[test]
fn deltas_with_noncanonical_or_root_paths_are_rejected() {
    let base = manifest(&[("/a", b"1")]);
    for raw in [
        "/../outside.txt",
        "outside.txt",
        "/a//b",
        "/a/./b",
        "/b/",
        "/",
    ] {
        let smuggled = serde_json::from_value(serde_json::json!({
            "op": "delete",
            "path": raw,
        }))
        .unwrap();
        let mut forged = delta(0, vec![smuggled]);
        assert!(
            matches!(forged.validate(), Err(VcsError::InvalidDelta(_))),
            "{raw}"
        );
        assert!(
            matches!(base.apply_delta(&forged), Err(VcsError::InvalidDelta(_))),
            "{raw}"
        );
        forged.ops = vec![upsert("/b", b"2")];
        assert!(forged.validate().is_ok());
    }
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
