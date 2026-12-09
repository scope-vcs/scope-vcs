use crate::support::{entry, manifest, path};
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
