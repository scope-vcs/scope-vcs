use super::*;
use scope_dependency_analyzer::write_snapshot_manifest;

fn write(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().expect("fixture parent")).expect("fixture directory");
    fs::write(path, contents).expect("fixture file");
}

#[cfg(unix)]
#[test]
fn non_utf8_names_are_skipped_instead_of_aliasing_a_symlink_outside_the_root() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt, os::unix::fs::symlink};
    let outside = tempfile::tempdir().unwrap();
    write(&outside.path().join("secret.py"), "outside = True\n");
    let snapshot = tempfile::tempdir().unwrap();
    let root = snapshot.path();
    let raw = root.join(OsStr::from_bytes(b"pkg\xff"));
    write(&raw.join("secret.py"), "inside = True\n");
    symlink(outside.path(), root.join("pkg\u{fffd}")).unwrap();

    let mut opened = Snapshot::open(root, None).unwrap();

    assert_eq!(opened.paths().collect::<Vec<_>>(), Vec::<&str>::new());
    assert!(opened.read("pkg\u{fffd}/secret.py").is_err());
    let gaps = opened.take_gaps();
    assert!(
        gaps.iter()
            .any(|gap| gap.path.is_empty() && gap.reason.contains("not valid UTF-8")),
        "{gaps:?}"
    );
    assert!(gaps.iter().any(|gap| gap.path == "pkg\u{fffd}"), "{gaps:?}");
}

#[cfg(unix)]
#[test]
fn reads_never_follow_a_symlinked_ancestor_or_leaf_swapped_in_after_opening() {
    use std::os::unix::fs::symlink;
    let outside = tempfile::tempdir().unwrap();
    write(&outside.path().join("a.py"), "outside = True\n");
    write(&outside.path().join("b.py"), "outside = True\n");
    let snapshot = tempfile::tempdir().unwrap();
    let root = snapshot.path().join("source");
    let inside = "inside = True\n";
    write(&root.join("lib/a.py"), inside);
    write(&root.join("app/b.py"), inside);
    let manifest = snapshot.path().join("manifest.json");
    write_snapshot_manifest(
        &manifest,
        &SnapshotManifest {
            files: ["app/b.py", "lib/a.py"]
                .map(|path| SnapshotManifestEntry {
                    path: path.into(),
                    size_bytes: inside.len() as u64,
                    materialized: true,
                })
                .into(),
        },
    )
    .unwrap();
    let opened = Snapshot::open(&root, Some(&manifest)).unwrap();
    assert_eq!(opened.read("lib/a.py").unwrap(), inside);

    fs::remove_dir_all(root.join("lib")).unwrap();
    symlink(outside.path(), root.join("lib")).unwrap();
    fs::remove_file(root.join("app/b.py")).unwrap();
    symlink(outside.path().join("b.py"), root.join("app/b.py")).unwrap();

    assert!(opened.read("lib/a.py").unwrap_err().contains("ancestor"));
    assert!(opened.read("app/b.py").is_err());
}

#[test]
fn a_file_left_out_for_its_size_is_reported_as_too_large() {
    let snapshot = tempfile::tempdir().unwrap();
    let root = snapshot.path().join("source");
    fs::create_dir(&root).unwrap();
    let manifest = snapshot.path().join("manifest.json");
    let entry = SnapshotManifestEntry {
        path: "data/large.json".into(),
        size_bytes: MAX_SOURCE_BYTES + 1,
        materialized: false,
    };
    write_snapshot_manifest(&manifest, &SnapshotManifest { files: vec![entry] }).unwrap();

    let opened = Snapshot::open(&root, Some(&manifest)).unwrap();

    let reason = opened.read("data/large.json").unwrap_err();
    assert!(reason.contains("over 4 MB"), "{reason}");
}
