use super::{Harness, clone_args, paths, read};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn stored_object(path: &Path) -> String {
    String::from_utf8(zstd::decode_all(fs::read(path).unwrap().as_slice()).unwrap()).unwrap()
}

fn marker_zones(root: &std::path::Path) -> Vec<String> {
    let marker: Value = serde_json::from_str(&read(root.join(".scope-workspace.json"))).unwrap();
    marker["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| {
            format!(
                "{} {}",
                file["p"].as_str().unwrap(),
                file["z"].as_str().unwrap()
            )
        })
        .collect()
}

#[cfg(unix)]
#[test]
fn symlinked_directories_block_writes_reads_and_removals_outside_the_workspace() {
    let harness = Harness::new();
    let private = harness.clone_private();
    let outside = harness.dir("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), "outside\n").unwrap();
    std::os::unix::fs::symlink(&outside, private.join("assets")).unwrap();
    harness.commit(&[("/assets/logo.txt", Some("logo\n"))]);

    let stderr = harness.failure(&private, &["workspace", "sync"]);
    assert!(stderr.contains("symbolic link"), "{stderr}");
    assert!(!outside.join("logo.txt").exists());
    assert_eq!(read(outside.join("keep.txt")), "outside\n");

    let moved = harness.dir("moved-docs");
    fs::rename(private.join("docs"), &moved).unwrap();
    std::os::unix::fs::symlink(&moved, private.join("docs")).unwrap();
    let stderr = harness.failure(&private, &["workspace", "status"]);
    assert!(stderr.contains("symbolic link"), "{stderr}");
    let stderr = harness.failure(&private, &["workspace", "push", "-m", "escape"]);
    assert!(stderr.contains("symbolic link"), "{stderr}");
    assert!(
        !harness
            .take_log()
            .iter()
            .any(|entry| entry.starts_with("prepare"))
    );

    harness.commit(&[("/docs/old.md", None)]);
    fs::remove_file(private.join("assets")).unwrap();
    let stderr = harness.failure(&private, &["workspace", "sync"]);
    assert!(stderr.contains("symbolic link"), "{stderr}");
    assert_eq!(read(moved.join("old.md")), "old\n");
    assert_eq!(read(outside.join("keep.txt")), "outside\n");
}

#[test]
fn restricted_clone_pushes_edits_and_new_files_in_its_visible_zone() {
    let harness = Harness::with_access("public");
    let result = harness.clone_view("public", "public");
    assert_eq!(result["files"], 4, "{result}");
    let public = harness.dir("public");
    let labels: Value =
        serde_json::from_str(&read(harness.store().join("repo-config-labels.json"))).unwrap();
    assert_eq!(labels, json!({"authoritative": false}));
    fs::write(public.join("README.md"), "public edit\n").unwrap();
    fs::write(public.join("src/new.ts"), "export const added = 4;\n").unwrap();

    let status = harness.run(&public, &["workspace", "status"]);
    let changes = status["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| format!("{} {} {}", change["status"], change["path"], change["zone"]))
        .collect::<Vec<_>>();
    assert_eq!(
        changes,
        [
            r#""modified" "/README.md" "public""#,
            r#""added" "/src/new.ts" "public""#,
        ]
    );
    harness.take_log();

    let pushed = harness.run(&public, &["workspace", "push", "-m", "public work"]);
    assert_eq!(harness.take_log(), ["prepare public", "apply public"]);
    assert_eq!(pushed["operations"], 2);
    assert_eq!(pushed["frontier"], json!({"public": 2}));
    {
        let repo = harness.repo.lock().unwrap();
        assert_eq!(repo.content("/README.md").unwrap(), "public edit\n");
        assert_eq!(
            repo.content("/src/new.ts").unwrap(),
            "export const added = 4;\n"
        );
    }
    assert!(
        marker_zones(&public)
            .iter()
            .all(|entry| entry.ends_with(" public")),
        "{:?}",
        marker_zones(&public)
    );
    assert!(marker_zones(&public).contains(&"/src/new.ts public".to_string()));
    let status = harness.run(&public, &["workspace", "status"]);
    assert_eq!(status["clean"], true, "{status}");
    assert_eq!(status["frontier"], json!({"public": 2}));

    let synced = harness.run(&public, &["workspace", "sync"]);
    assert!(paths(&synced["written"]).is_empty(), "{synced}");
    assert!(paths(&synced["removed"]).is_empty(), "{synced}");
    assert_eq!(synced["frontier"], json!({"public": 2}));
    assert_eq!(read(public.join("README.md")), "public edit\n");
}

#[test]
fn sync_keeps_dirty_or_untracked_files_a_directory_would_replace() {
    let harness = Harness::new();
    let private = harness.clone_private();
    fs::write(private.join("AGENTS.md"), "my notes\n").unwrap();
    fs::write(private.join("notes"), "untracked\n").unwrap();
    harness.commit(&[
        ("/AGENTS.md", None),
        ("/AGENTS.md/new.txt", Some("nested\n")),
        ("/notes/new.txt", Some("theirs\n")),
    ]);

    let stderr = harness.failure(&private, &["workspace", "sync"]);
    assert!(
        stderr.contains("local edits would be overwritten"),
        "{stderr}"
    );
    assert!(stderr.contains("/AGENTS.md/new.txt"), "{stderr}");
    assert!(stderr.contains("/notes/new.txt"), "{stderr}");
    assert_eq!(read(private.join("AGENTS.md")), "my notes\n");
    assert_eq!(read(private.join("notes")), "untracked\n");
}

#[test]
fn servers_sharing_a_repository_name_keep_separate_native_stores() {
    let first = Harness::new();
    let second = Harness::new();
    second.commit(&[("/README.md", Some("second server\n"))]);
    let private = first.clone_private();
    first.take_log();

    let output = second.output_in(
        first.home.path(),
        first.work.path(),
        &clone_args("other", "private"),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let cloned: Value = serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].clone();
    let other_store = scope_cli::native_vcs::store_root(
        first.home.path(),
        &second.server.api_url,
        super::server::REPO_ID,
        Some(super::server::DEFAULT_INCARNATION),
    )
    .unwrap();
    assert_ne!(first.store(), other_store);
    assert_eq!(cloned["store"], json!(other_store), "{cloned}");
    assert_eq!(cloned["objects_stored"], 5, "{cloned}");
    assert_eq!(
        read(first.dir("other").join("README.md")),
        "second server\n"
    );
    assert_eq!(read(private.join("README.md")), "hello\n");
    assert!(first.take_log().is_empty());

    let synced = first.run(&private, &["workspace", "sync"]);
    assert!(paths(&synced["written"]).is_empty(), "{synced}");
    assert_eq!(read(private.join("README.md")), "hello\n");
}

#[test]
fn sync_detects_same_length_local_edit_with_preserved_mtime() {
    let harness = Harness::new();
    let private = harness.clone_private();
    let readme = private.join("README.md");
    let readme_mtime = fs::metadata(&readme).unwrap().modified().unwrap();
    fs::write(&readme, "HELLO\n").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&readme)
        .unwrap()
        .set_modified(readme_mtime)
        .unwrap();

    let doc = private.join("docs/old.md");
    let doc_mtime = fs::metadata(&doc).unwrap().modified().unwrap();
    fs::write(&doc, "OLD\n").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&doc)
        .unwrap()
        .set_modified(doc_mtime)
        .unwrap();

    harness.commit(&[("/README.md", Some("remote\n")), ("/docs/old.md", None)]);

    let stderr = harness.failure(&private, &["workspace", "sync"]);
    assert!(stderr.contains("/README.md"), "{stderr}");
    assert!(stderr.contains("/docs/old.md"), "{stderr}");
    assert_eq!(read(readme), "HELLO\n");
    assert_eq!(read(doc), "OLD\n");
}

#[test]
fn sync_refuses_a_recreated_repository_without_touching_the_checkout() {
    let harness = Harness::new();
    let private = harness.clone_private();
    let store = harness.store();
    let marker = read(private.join(".scope-workspace.json"));
    let zone = read(store.join("zones/public.json"));
    {
        let mut recreated = super::server::FakeRepo::default();
        recreated.incarnation_id = Some("inc-2".into());
        for round in 0..3 {
            let content = format!("recreated {round}\n");
            recreated.commit(&[("/README.md", Some(content.as_str()))], false);
        }
        recreated.commit(&[("/internal/secret.ts", Some("new secret\n"))], false);
        *harness.repo.lock().unwrap() = recreated;
    }

    let stderr = harness.failure(&private, &["workspace", "sync"]);
    assert!(stderr.contains("recreated"), "{stderr}");
    assert!(stderr.contains("scope clone --native"), "{stderr}");
    assert_eq!(read(private.join("README.md")), "hello\n");
    assert_eq!(read(private.join(".scope-workspace.json")), marker);
    assert_eq!(read(store.join("zones/public.json")), zone);
}

#[cfg(unix)]
#[test]
fn corrupt_cached_objects_are_caught_and_refetched() {
    use std::os::unix::fs::PermissionsExt;
    let harness = Harness::new();
    let private = harness.clone_private();
    let hex = scope_vcs::blob_id(b"hello\n").to_hex();
    let object = harness.store().join("objects").join(&hex[..2]).join(&hex);
    let tamper = || {
        fs::set_permissions(&object, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(&object, "tampered\n").unwrap();
    };
    tamper();

    let stderr = harness.failure(
        &private,
        &["workspace", "add", "../public", "--view", "public"],
    );
    assert!(stderr.contains("corrupt"), "{stderr}");
    assert!(!harness.dir("public").join("README.md").exists());
    assert!(!object.exists());
    harness.take_log();

    harness.run(
        &private,
        &["workspace", "add", "../public-again", "--view", "public"],
    );
    assert_eq!(harness.take_log(), ["objects public 1"]);
    assert_eq!(
        read(harness.dir("public-again").join("README.md")),
        "hello\n"
    );
    assert_eq!(stored_object(&object), "hello\n");

    tamper();
    harness.commit(&[("/docs/copy.md", Some("hello\n"))]);
    let synced = harness.run(&private, &["workspace", "sync"]);
    assert_eq!(paths(&synced["written"]), ["/docs/copy.md"], "{synced}");
    assert_eq!(read(private.join("docs/copy.md")), "hello\n");
    assert_eq!(stored_object(&object), "hello\n");
}

#[test]
fn nested_workspaces_are_rejected_on_add_and_ignored_during_scan() {
    let harness = Harness::new();
    let private = harness.clone_private();
    let public = harness.dir("public");
    harness.run(
        &private,
        &["workspace", "add", "../public", "--view", "public"],
    );

    let stderr = harness.failure(
        &public,
        &["workspace", "add", "nested", "--view", "private"],
    );
    assert!(
        stderr.contains("cannot create a native workspace inside existing workspace"),
        "{stderr}"
    );

    let nested = public.join("nested-private");
    fs::create_dir_all(nested.join("internal")).unwrap();
    fs::write(nested.join(".scope-workspace.json"), "{}\n").unwrap();
    fs::write(nested.join("internal/secret.txt"), "top secret\n").unwrap();
    fs::write(public.join(".scope-vcs-0123456789abcdef.tmp"), "cut off").unwrap();

    let status = harness.run(&public, &["workspace", "status"]);
    assert_eq!(status["clean"], true, "{status}");
    assert!(status["changes"].as_array().unwrap().is_empty(), "{status}");
}

#[test]
fn stale_sync_refreshes_without_overwriting_edits_or_accepting_changed_policy() {
    let harness = Harness::new();
    let private = harness.clone_private();
    let marker_path = private.join(".scope-workspace.json");
    let original = read(marker_path.clone());
    fs::write(private.join("src/app.ts"), "local edit\n").unwrap();
    fs::write(private.join("README.md"), "overlap\n").unwrap();
    let next = {
        let mut repo = harness.repo.lock().unwrap();
        repo.public_floor = 1;
        repo.commit(
            &[("/README.md", Some("updated\n")), ("/docs/old.md", None)],
            false,
        )
    };
    let error = harness.failure(&private, &["workspace", "sync"]);
    assert!(error.contains("/README.md"), "{error}");
    assert_eq!(read(private.join("README.md")), "overlap\n");
    assert_eq!(read(private.join("docs/old.md")), "old\n");
    assert_eq!(read(marker_path.clone()), original);
    fs::write(private.join("README.md"), "hello\n").unwrap();
    harness.take_log();
    let synced = harness.run(&private, &["workspace", "sync"]);
    assert_eq!(harness.take_log(), ["sync private", "open private"]);
    assert_eq!(read(private.join("README.md")), "updated\n");
    assert_eq!(read(private.join("src/app.ts")), "local edit\n");
    assert!(!private.join("docs/old.md").exists());
    let installed = read(marker_path.clone());
    let marker: Value = serde_json::from_str(&installed).unwrap();
    assert_eq!(marker["change_id"], json!(next));
    assert_eq!(marker["frontier"], json!({"private": 1, "public": 2}));
    assert_eq!(synced["frontier"], marker["frontier"]);
    let readme = marker["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["p"] == "/README.md")
        .unwrap();
    assert_eq!(readme["o"], json!(scope_vcs::blob_id(b"updated\n")));

    {
        let mut repo = harness.repo.lock().unwrap();
        let mut config = repo.config();
        config.files.rules[0].path = "/hidden/**".into();
        repo.config = Some(config);
        repo.public_floor = 2;
        repo.commit(&[("/README.md", Some("reclassified\n"))], false);
    }
    let error = harness.failure(&private, &["workspace", "sync"]);
    assert!(error.contains("policy"), "{error}");
    assert_eq!(harness.take_log(), ["sync private"]);
    assert_eq!(read(marker_path), installed);
    assert_eq!(read(private.join("README.md")), "updated\n");
}

#[test]
fn sync_does_not_label_a_newer_shared_manifest_with_an_older_response() {
    let harness = Harness::new();
    let private = harness.clone_private();
    let marker = private.join(".scope-workspace.json");
    let original = read(marker.clone());
    let repo = harness.repo.clone();
    let mut clone = harness.server.command(harness.work.path());
    clone
        .env("SCOPE_VCS_HOME", harness.home.path())
        .arg("--json")
        .args(clone_args("other", "private"));
    harness.repo.lock().unwrap().before_sync_reply = Some(Box::new(move |_| {
        repo.lock()
            .unwrap()
            .commit(&[("/README.md", Some("newer\n"))], false);
        crate::support::assert_success(&clone.output().unwrap(), "clone while sync is in flight");
    }));
    let error = harness.failure(&private, &["workspace", "sync"]);
    assert!(error.contains("shared cache"), "{error}");
    assert_eq!(read(marker.clone()), original);
    assert_eq!(read(private.join("README.md")), "hello\n");
    let other: Value =
        serde_json::from_str(&read(harness.dir("other/.scope-workspace.json"))).unwrap();
    harness.run(&private, &["workspace", "sync"]);
    let marker: Value = serde_json::from_str(&read(marker)).unwrap();
    assert_eq!(marker["change_id"], other["change_id"]);
    assert_eq!(marker["frontier"]["public"], 2);
    assert_eq!(read(private.join("README.md")), "newer\n");
}

#[test]
fn sync_discards_partial_pages_when_only_policy_changes() {
    let harness = Harness::new();
    let private = harness.clone_private();
    let zone_path = harness.store().join("zones/public.json");
    let marker_path = private.join(".scope-workspace.json");
    let zone = read(zone_path.clone());
    let marker = read(marker_path.clone());
    {
        let mut repo = harness.repo.lock().unwrap();
        repo.commit(&[("/README.md", Some("updated\n"))], false);
        repo.before_sync_reply = Some(Box::new(|page| {
            page.has_more = true;
            page.change_id = None;
            page.policy_digest = Some("previous-policy".into());
        }));
    }
    harness.take_log();
    let error = harness.failure(&private, &["workspace", "sync"]);
    assert!(error.contains("changed snapshots"), "{error}");
    assert_eq!(harness.take_log(), ["sync private", "sync private"]);
    assert_eq!(read(zone_path), zone);
    assert_eq!(read(marker_path), marker);
    assert_eq!(read(private.join("README.md")), "hello\n");
}

#[test]
fn cached_subset_can_refresh_after_another_workspace_advanced_the_store() {
    let harness = Harness::new();
    let original = harness.clone_private();
    harness.commit(&[("/README.md", Some("cached\n"))]);
    harness.clone_view("other", "private");
    harness.take_log();
    harness.run(
        &original,
        &["workspace", "add", "../public", "--view", "public"],
    );
    let public = harness.dir("public");
    assert!(harness.take_log().is_empty());
    assert_eq!(read(public.join("README.md")), "cached\n");
    {
        let mut repo = harness.repo.lock().unwrap();
        repo.public_floor = 2;
        repo.commit(&[("/README.md", Some("current\n"))], false);
    }
    harness.run(&public, &["workspace", "sync"]);
    assert!(harness.take_log().contains(&"open public".to_owned()));
    assert_eq!(read(public.join("README.md")), "current\n");
}

#[test]
fn a_sync_cut_off_midway_never_turns_older_remote_content_into_local_edits() {
    let harness = Harness::new();
    let private = harness.clone_private();
    harness.commit(&[
        ("/README.md", Some("second\n")),
        ("/early.txt", Some("early\n")),
        ("/docs/old.md", None),
        ("/zz.txt", Some("last\n")),
    ]);
    harness.clone_view("other", "private");
    let hex = scope_vcs::blob_id(b"last\n").to_hex();
    let object = harness.store().join("objects").join(&hex[..2]).join(&hex);
    fs::remove_file(&object).unwrap();
    fs::write(&object, "damaged").unwrap();
    fs::write(private.join("src/app.ts"), "local edit\n").unwrap();
    let error = harness.failure(&private, &["workspace", "sync"]);
    assert!(error.contains("corrupt"), "{error}");
    assert_eq!(read(private.join("README.md")), "second\n");
    let marker =
        || serde_json::from_str::<Value>(&read(private.join(".scope-workspace.json"))).unwrap();
    assert_eq!(marker()["version"], 2);
    let status = harness.failure(&private, &["workspace", "status"]);
    assert!(status.contains("interrupted"), "{status}");
    for push in [
        &["workspace", "push", "-m", "mine"][..],
        &["request", "push"],
    ] {
        let error = harness.failure(&private, push);
        assert!(error.contains("interrupted"), "{error}");
    }

    harness.commit(&[
        ("/README.md", Some("hello\n")),
        ("/early.txt", None),
        ("/docs/old.md", Some("old\n")),
    ]);
    fs::write(private.join("README.md"), "edited second\n").unwrap();
    let error = harness.failure(&private, &["workspace", "sync"]);
    assert!(error.contains("/README.md"), "{error}");
    assert_eq!(read(private.join("README.md")), "edited second\n");
    fs::remove_file(private.join("README.md")).unwrap();
    harness.run(&private, &["workspace", "sync"]);
    assert_eq!(read(private.join("README.md")), "hello\n");
    assert_eq!(read(private.join("docs/old.md")), "old\n");
    assert_eq!(read(private.join("zz.txt")), "last\n");
    assert_eq!(marker()["version"], 1);
    assert!(!private.join("early.txt").exists());
    let status = harness.run(&private, &["workspace", "status"]);
    let changes = status["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1, "{status}");
    assert_eq!(changes[0]["path"], "/src/app.ts");
}

#[test]
fn interrupted_refresh_after_a_push_retries_without_publishing_partial_files() {
    let harness = Harness::new();
    let private = harness.clone_private();
    fs::write(private.join("src/app.ts"), "local edit\n").unwrap();
    harness.commit(&[("/early.txt", Some("early\n")), ("/zz.txt", Some("last\n"))]);
    harness.clone_view("other", "private");
    let hex = scope_vcs::blob_id(b"last\n").to_hex();
    let object = harness.store().join("objects").join(&hex[..2]).join(&hex);
    fs::remove_file(&object).unwrap();
    fs::write(&object, "damaged").unwrap();
    let push = ["workspace", "push", "-m", "mine"];
    let error = harness.failure(&private, &push);
    assert!(error.contains("corrupt"), "{error}");
    assert_eq!(read(private.join("early.txt")), "early\n");
    harness.commit(&[("/early.txt", None)]);
    harness.take_log();
    let receipt = harness.run(&private, &push);
    assert_eq!(receipt["recovered"], true);
    assert!(
        !harness
            .take_log()
            .iter()
            .any(|call| call.starts_with("apply"))
    );
    assert!(!private.join("early.txt").exists());
    assert_eq!(read(private.join("zz.txt")), "last\n");
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["changes"], json!([]));
}
