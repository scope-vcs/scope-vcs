use super::{Harness, read};
use scope_vcs::{MARKER_FILE, ObjectId, blob_id};
use std::{fs, path::Path};

fn object_file(store: &Path, id: ObjectId) -> std::path::PathBuf {
    let hex = id.to_hex();
    store.join("objects").join(&hex[..2]).join(hex)
}

fn clone_with_large_source(harness: &Harness, source: &str) {
    harness
        .repo
        .lock()
        .unwrap()
        .commit(&[("/src/generated.ts", Some(source))], false);
    let cloned = harness.run(
        harness.work.path(),
        &[
            "clone",
            "owner/repo",
            "private",
            "--view",
            "private",
            "--native",
        ],
    );
    assert_eq!(cloned["files"], 6, "{cloned}");
}

#[test]
fn native_store_keeps_objects_zstd_compressed_and_reuses_them_across_workspaces() {
    let harness = Harness::new();
    let source = "export const generated = [1, 2, 3, 4, 5, 6, 7, 8];\n".repeat(4096);
    clone_with_large_source(&harness, &source);
    let private = harness.dir("private");
    assert_eq!(read(private.join("src/generated.ts")), source);

    let store = harness.store();
    let id = blob_id(source.as_bytes());
    let object = object_file(&store, id);
    assert_eq!(read(store.join("format")), "2\n");
    let compressed = fs::metadata(&object).unwrap().len();
    assert!(
        compressed * 20 < source.len() as u64,
        "{compressed} on disk for {} raw bytes",
        source.len()
    );

    fs::remove_file(private.join("src/generated.ts")).unwrap();
    harness.run(
        &private,
        &["workspace", "add", "../public", "--view", "public"],
    );
    assert_eq!(read(harness.dir("public").join("src/generated.ts")), source);
    assert_eq!(read(harness.dir("public").join("README.md")), "hello\n");
}

#[test]
fn clean_status_leaves_the_workspace_marker_untouched() {
    let harness = Harness::new();
    let private = harness.clone_private();
    let marker = private.join(MARKER_FILE);
    let before = fs::metadata(&marker).unwrap().modified().unwrap();
    for _ in 0..2 {
        let status = harness.run(&private, &["workspace", "status"]);
        assert_eq!(status["clean"], true, "{status}");
    }
    assert_eq!(fs::metadata(&marker).unwrap().modified().unwrap(), before);
}
