use super::{APP, Harness, paths, read};
use scope_vcs::{NATIVE_PROTOCOL_VERSION, ObjectId, blob_id};
use std::path::Path;

const SECRET: &str = "export const secret = 2;\n";

fn clone_args(destination: &str) -> [&str; 6] {
    [
        "clone",
        "owner/repo",
        destination,
        "--view",
        "private",
        "--native",
    ]
}

fn clone_failure(harness: &Harness) -> String {
    let output = harness.output(harness.work.path(), &clone_args("private"));
    assert!(!output.status.success(), "clone unexpectedly passed");
    String::from_utf8_lossy(&output.stderr).into_owned()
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

    let cloned = harness.run(harness.work.path(), &clone_args("private"));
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
fn clone_installs_binary_slabs_the_server_offers_on_open() {
    let harness = Harness::new();
    harness.repo.lock().unwrap().always_send_slabs = true;

    let cloned = harness.run(harness.work.path(), &clone_args("private"));
    assert_eq!(
        harness.take_log(),
        [
            "open private",
            "slab private slab-private-1",
            "objects private 4"
        ]
    );
    assert_eq!(cloned["slabs_fetched"], 1, "{cloned}");
    assert_eq!(cloned["objects_stored"], 5, "{cloned}");
    assert_eq!(
        read(harness.dir("private").join("internal/secret.ts")),
        SECRET
    );
}

#[test]
fn sync_decodes_binary_slabs_named_by_the_server() {
    let harness = Harness::new();
    let private = harness.clone_private();
    harness.repo.lock().unwrap().commit(
        &[
            ("/internal/fresh.ts", Some("slabbed private\n")),
            ("/README.md", Some("slabbed public\n")),
        ],
        true,
    );
    harness.take_log();

    let synced = harness.run(&private, &["workspace", "sync"]);
    assert_eq!(
        harness.take_log(),
        [
            "sync private",
            "slab private slab-private-2",
            "slab private slab-public-2"
        ]
    );
    assert_eq!(synced["slabs_fetched"], 2, "{synced}");
    assert_eq!(synced["objects_received"], 2, "{synced}");
    assert_eq!(synced["objects_stored"], 2, "{synced}");
    assert_eq!(
        paths(&synced["written"]),
        ["/README.md", "/internal/fresh.ts"]
    );
    assert_eq!(read(private.join("README.md")), "slabbed public\n");
    assert_eq!(read(private.join("internal/fresh.ts")), "slabbed private\n");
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

#[test]
fn omitted_objects_fail_once_with_the_missing_path() {
    let harness = Harness::new();
    let withheld = blob_id(APP.as_bytes());
    harness.repo.lock().unwrap().withheld.insert(withheld);

    let stderr = clone_failure(&harness);
    assert!(
        stderr.contains(&format!(
            "Scope did not provide object {withheld} for /src/app.ts"
        )),
        "{stderr}"
    );
    assert_eq!(harness.take_log(), ["open private", "objects private 5"]);
    assert!(!harness.dir("private").join("src").exists());
}

#[test]
fn large_want_lists_are_split_into_server_sized_batches() {
    let harness = Harness::new();
    let files = (0..4100)
        .map(|index| (format!("/bulk/file-{index}.txt"), format!("bulk {index}\n")))
        .collect::<Vec<_>>();
    let borrowed = files
        .iter()
        .map(|(path, content)| (path.as_str(), Some(content.as_str())))
        .collect::<Vec<_>>();
    harness.repo.lock().unwrap().commit(&borrowed, false);

    let cloned = harness.run(harness.work.path(), &clone_args("private"));
    assert_eq!(cloned["files"], 4105, "{cloned}");
    assert_eq!(cloned["objects_stored"], 4105, "{cloned}");
    assert_eq!(
        harness.take_log(),
        ["open private", "objects private 4096", "objects private 9"]
    );
    assert_eq!(
        read(harness.dir("private").join("bulk/file-4099.txt")),
        "bulk 4099\n"
    );
}
