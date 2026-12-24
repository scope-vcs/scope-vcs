use super::{APP, Harness, clone_args, paths, read, server::MAX_WANTED_OBJECTS};
use scope_vcs::{NATIVE_PROTOCOL_VERSION, ObjectId, blob_id};
use std::path::Path;

const SECRET: &str = "export const secret = 2;\n";

fn clone_failure(harness: &Harness) -> String {
    harness.failure(harness.work.path(), &clone_args("private", "private"))
}

fn stored(store: &Path, id: ObjectId) -> bool {
    let hex = id.to_hex();
    store.join("objects").join(&hex[..2]).join(&hex).is_file()
}

fn sorted(mut ids: Vec<ObjectId>) -> Vec<ObjectId> {
    ids.sort();
    ids
}

#[test]
fn cold_clone_fetches_only_head_objects_through_the_want_list() {
    let harness = Harness::new();
    {
        let mut repo = harness.repo.lock().unwrap();
        repo.commit(
            &[("/src/app.ts", Some("rewritten\n")), ("/docs/old.md", None)],
            false,
        );
        repo.commit(&[("/internal/secret.ts", Some("rotated\n"))], true);
    }

    let cloned = harness.run(harness.work.path(), &clone_args("private", "private"));
    assert_eq!(harness.take_log(), ["open private", "objects private 4"]);
    assert_eq!(cloned["files"], 4, "{cloned}");
    assert_eq!(cloned["slabs_fetched"], 0, "{cloned}");
    assert_eq!(cloned["objects_stored"], 4, "{cloned}");
    assert_eq!(cloned["round_trips"], 2, "{cloned}");
    let head = sorted(vec![
        blob_id(b"hello\n"),
        blob_id(b"agent notes\n"),
        blob_id(b"rewritten\n"),
        blob_id(b"rotated\n"),
    ]);
    assert_eq!(harness.repo.lock().unwrap().wanted, [head]);
    let store = harness.store();
    for historical in [
        blob_id(APP.as_bytes()),
        blob_id(b"old\n"),
        blob_id(SECRET.as_bytes()),
    ] {
        assert!(!stored(&store, historical), "{historical} was downloaded");
    }
    let private = harness.dir("private");
    assert_eq!(read(private.join("src/app.ts")), "rewritten\n");
    assert_eq!(read(private.join("internal/secret.ts")), "rotated\n");
    assert!(!private.join("docs").exists());
}

#[test]
fn sync_downloads_only_missing_objects_and_a_rerun_finishes_a_cut_download() {
    let harness = Harness::new();
    let private = harness.clone_private();
    {
        let mut repo = harness.repo.lock().unwrap();
        repo.commit(
            &[
                ("/internal/fresh.ts", Some("slabbed private\n")),
                ("/internal/renamed.ts", Some(SECRET)),
                ("/internal/secret.ts", None),
                ("/README.md", Some("slabbed public\n")),
            ],
            true,
        );
        repo.truncate_next_objects = true;
    }
    harness.take_log();

    harness.failure(&private, &["workspace", "sync"]);
    assert_eq!(read(private.join("README.md")), "hello\n");
    assert_eq!(read(private.join("internal/secret.ts")), SECRET);

    let synced = harness.run(&private, &["workspace", "sync"]);
    let attempt = ["sync private", "objects private 2"];
    assert_eq!(harness.take_log(), [attempt, attempt].concat());
    let fresh = sorted(vec![
        blob_id(b"slabbed private\n"),
        blob_id(b"slabbed public\n"),
    ]);
    assert_eq!(harness.repo.lock().unwrap().wanted.last(), Some(&fresh));
    assert_eq!(synced["objects_stored"], 2, "{synced}");
    assert_eq!(
        paths(&synced["written"]),
        ["/README.md", "/internal/fresh.ts", "/internal/renamed.ts"]
    );
    assert_eq!(paths(&synced["removed"]), ["/internal/secret.ts"]);
    assert_eq!(read(private.join("README.md")), "slabbed public\n");
    assert_eq!(read(private.join("internal/fresh.ts")), "slabbed private\n");
    assert_eq!(read(private.join("internal/renamed.ts")), SECRET);
}

#[test]
fn sync_downloads_a_slab_that_replaces_several_object_batches() {
    let harness = Harness::new();
    let private = harness.clone_private();
    let files = (0..=MAX_WANTED_OBJECTS)
        .map(|index| (format!("/internal/bulk/{index}.txt"), index.to_string()))
        .collect::<Vec<_>>();
    let added = files
        .iter()
        .map(|(path, content)| (path.as_str(), Some(content.as_str())))
        .collect::<Vec<_>>();
    harness.repo.lock().unwrap().commit(&added, true);
    harness.take_log();

    let synced = harness.run(&private, &["workspace", "sync"]);
    assert_eq!(
        harness.take_log(),
        ["sync private", "slab private slab-private-2"]
    );
    assert_eq!(synced["slabs_fetched"], 1);
    assert_eq!(synced["objects_stored"], files.len());
    assert_eq!(read(private.join("internal/bulk/4096.txt")), "4096");
}

#[test]
fn unsupported_protocol_version_is_rejected_before_any_download() {
    let harness = Harness::new();
    harness.repo.lock().unwrap().protocol_version = Some(NATIVE_PROTOCOL_VERSION + 1);

    let stderr = clone_failure(&harness);
    assert!(
        stderr.contains(&format!("protocol version {}", NATIVE_PROTOCOL_VERSION + 1)),
        "{stderr}"
    );
    assert!(stderr.contains("upgrade the Scope CLI"), "{stderr}");
    assert_eq!(harness.take_log(), ["open private"]);
    assert!(!harness.dir("private").join("src").exists());
}
