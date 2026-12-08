use super::{Harness, paths, read};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn stored_object(path: &Path) -> String {
    String::from_utf8(zstd::decode_all(fs::read(path).unwrap().as_slice()).unwrap()).unwrap()
}

fn failure(harness: &Harness, cwd: &std::path::Path, args: &[&str]) -> String {
    let output = harness.output(cwd, args);
    assert!(
        !output.status.success(),
        "scope {args:?} unexpectedly passed"
    );
    String::from_utf8_lossy(&output.stderr).into_owned()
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
    harness
        .repo
        .lock()
        .unwrap()
        .commit(&[("/assets/logo.txt", Some("logo\n"))], false);

    let stderr = failure(&harness, &private, &["workspace", "sync"]);
    assert!(stderr.contains("symbolic link"), "{stderr}");
    assert!(!outside.join("logo.txt").exists());
    assert_eq!(read(outside.join("keep.txt")), "outside\n");

    let moved = harness.dir("moved-docs");
    fs::rename(private.join("docs"), &moved).unwrap();
    std::os::unix::fs::symlink(&moved, private.join("docs")).unwrap();
    let stderr = failure(&harness, &private, &["workspace", "status"]);
    assert!(stderr.contains("symbolic link"), "{stderr}");
    let stderr = failure(&harness, &private, &["workspace", "push", "-m", "escape"]);
    assert!(stderr.contains("symbolic link"), "{stderr}");
    assert!(
        !harness
            .take_log()
            .iter()
            .any(|entry| entry.starts_with("prepare"))
    );

    harness
        .repo
        .lock()
        .unwrap()
        .commit(&[("/docs/old.md", None)], false);
    fs::remove_file(private.join("assets")).unwrap();
    let stderr = failure(&harness, &private, &["workspace", "sync"]);
    assert!(stderr.contains("symbolic link"), "{stderr}");
    assert_eq!(read(moved.join("old.md")), "old\n");
    assert_eq!(read(outside.join("keep.txt")), "outside\n");
}

#[test]
fn sync_replaces_a_clean_tracked_directory_with_a_file() {
    let harness = Harness::new();
    let private = harness.clone_private();
    harness.repo.lock().unwrap().commit(
        &[("/docs/old.md", None), ("/docs", Some("docs file\n"))],
        false,
    );

    let synced = harness.run(&private, &["workspace", "sync"]);
    assert_eq!(paths(&synced["written"]), ["/docs"]);
    assert_eq!(paths(&synced["removed"]), ["/docs/old.md"]);
    assert_eq!(read(private.join("docs")), "docs file\n");
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["clean"], true, "{status}");
}

#[test]
fn sync_keeps_untracked_files_in_a_directory_replaced_by_a_file() {
    let harness = Harness::new();
    let private = harness.clone_private();
    fs::write(private.join("docs/extra.txt"), "mine\n").unwrap();
    harness.repo.lock().unwrap().commit(
        &[("/docs/old.md", None), ("/docs", Some("docs file\n"))],
        false,
    );

    let stderr = failure(&harness, &private, &["workspace", "sync"]);
    assert!(
        stderr.contains("local edits would be overwritten in /docs"),
        "{stderr}"
    );
    assert_eq!(read(private.join("docs/extra.txt")), "mine\n");
    assert_eq!(read(private.join("docs/old.md")), "old\n");
}

#[test]
fn restricted_clone_pushes_edits_and_new_files_in_its_visible_zone() {
    let harness = Harness::with_access("public");
    let result = harness.run(
        harness.work.path(),
        &[
            "clone",
            "owner/repo",
            "public",
            "--view",
            "public",
            "--native",
        ],
    );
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
fn sync_adopts_files_an_interrupted_sync_already_wrote() {
    let harness = Harness::new();
    let private = harness.clone_private();
    harness.repo.lock().unwrap().commit(
        &[
            ("/README.md", Some("remote\n")),
            ("/docs/new.md", Some("new\n")),
            ("/docs/other.md", Some("theirs\n")),
        ],
        false,
    );
    fs::write(private.join("README.md"), "remote\n").unwrap();
    fs::write(private.join("docs/new.md"), "new\n").unwrap();
    fs::write(private.join("docs/other.md"), "mine\n").unwrap();

    let stderr = failure(&harness, &private, &["workspace", "sync"]);
    assert!(
        stderr.contains("local edits would be overwritten in /docs/other.md"),
        "{stderr}"
    );
    assert!(!stderr.contains("/README.md"), "{stderr}");
    assert!(!stderr.contains("/docs/new.md"), "{stderr}");

    fs::remove_file(private.join("docs/other.md")).unwrap();
    let synced = harness.run(&private, &["workspace", "sync"]);
    assert_eq!(paths(&synced["written"]), ["/docs/other.md"], "{synced}");
    assert_eq!(read(private.join("README.md")), "remote\n");
    assert_eq!(read(private.join("docs/new.md")), "new\n");
    assert_eq!(read(private.join("docs/other.md")), "theirs\n");
    assert!(marker_zones(&private).contains(&"/docs/new.md public".to_string()));
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["clean"], true, "{status}");
}

#[cfg(unix)]
#[test]
fn sync_replaces_a_symlink_atomically_without_leaving_temp_files() {
    let harness = Harness::new();
    let private = harness.clone_private();
    harness
        .repo
        .lock()
        .unwrap()
        .commit_symlink("/docs/link", "old.md");
    harness.run(&private, &["workspace", "sync"]);
    assert_eq!(
        fs::read_link(private.join("docs/link")).unwrap(),
        std::path::Path::new("old.md")
    );

    harness
        .repo
        .lock()
        .unwrap()
        .commit_symlink("/docs/link", "../README.md");
    let synced = harness.run(&private, &["workspace", "sync"]);
    assert_eq!(paths(&synced["written"]), ["/docs/link"], "{synced}");
    assert_eq!(
        fs::read_link(private.join("docs/link")).unwrap(),
        std::path::Path::new("../README.md")
    );
    let leftovers = fs::read_dir(private.join("docs"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".tmp"))
        .collect::<Vec<_>>();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["clean"], true, "{status}");
}

#[test]
fn sync_replaces_a_clean_tracked_file_with_a_directory() {
    let harness = Harness::new();
    let private = harness.clone_private();
    harness.repo.lock().unwrap().commit(
        &[
            ("/AGENTS.md", None),
            ("/AGENTS.md/new.txt", Some("nested\n")),
        ],
        false,
    );

    let synced = harness.run(&private, &["workspace", "sync"]);
    assert_eq!(
        paths(&synced["written"]),
        ["/AGENTS.md/new.txt"],
        "{synced}"
    );
    assert_eq!(paths(&synced["removed"]), ["/AGENTS.md"], "{synced}");
    assert!(private.join("AGENTS.md").is_dir());
    assert_eq!(read(private.join("AGENTS.md/new.txt")), "nested\n");
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["clean"], true, "{status}");
}

#[test]
fn sync_keeps_dirty_or_untracked_files_a_directory_would_replace() {
    let harness = Harness::new();
    let private = harness.clone_private();
    fs::write(private.join("AGENTS.md"), "my notes\n").unwrap();
    fs::write(private.join("notes"), "untracked\n").unwrap();
    harness.repo.lock().unwrap().commit(
        &[
            ("/AGENTS.md", None),
            ("/AGENTS.md/new.txt", Some("nested\n")),
            ("/notes/new.txt", Some("theirs\n")),
        ],
        false,
    );

    let stderr = failure(&harness, &private, &["workspace", "sync"]);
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
    second
        .repo
        .lock()
        .unwrap()
        .commit(&[("/README.md", Some("second server\n"))], false);
    let private = first.clone_private();
    first.take_log();

    let output = second.output_in(
        first.home.path(),
        first.work.path(),
        &[
            "clone",
            "owner/repo",
            "other",
            "--view",
            "private",
            "--native",
        ],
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
fn local_directory_replaced_by_file_scans_and_pushes_cleanly() {
    let harness = Harness::new();
    harness
        .repo
        .lock()
        .unwrap()
        .commit(&[("/docs/old.md", Some("old\n"))], false);
    let private = harness.clone_private();
    fs::remove_dir_all(private.join("docs")).unwrap();
    fs::write(private.join("docs"), "now a file\n").unwrap();

    let status = harness.run(&private, &["workspace", "status"]);
    let changes = status["changes"].as_array().unwrap();
    assert!(
        changes
            .iter()
            .any(|change| change["path"] == "/docs/old.md" && change["status"] == "deleted"),
        "{status}"
    );
    assert!(
        changes
            .iter()
            .any(|change| change["path"] == "/docs" && change["status"] == "added"),
        "{status}"
    );

    let pushed = harness.run(&private, &["workspace", "push", "-m", "replace dir"]);
    assert_eq!(pushed["operations"], 2, "{pushed}");
    let after = harness.run(&private, &["workspace", "status"]);
    assert_eq!(after["clean"], true, "{after}");
}

#[test]
fn sync_adopts_converged_dir_to_file_replacement_without_failing_removal() {
    let harness = Harness::new();
    harness
        .repo
        .lock()
        .unwrap()
        .commit(&[("/docs/old.md", Some("old\n"))], false);
    let private = harness.clone_private();
    fs::remove_dir_all(private.join("docs")).unwrap();
    fs::write(private.join("docs"), "same replacement\n").unwrap();
    harness.repo.lock().unwrap().commit(
        &[
            ("/docs/old.md", None),
            ("/docs", Some("same replacement\n")),
        ],
        false,
    );

    let synced = harness.run(&private, &["workspace", "sync"]);
    assert_eq!(read(private.join("docs")), "same replacement\n");
    assert_eq!(paths(&synced["removed"]), vec!["/docs/old.md"]);
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["clean"], true, "{status}");
}

#[test]
fn sync_preserves_converged_file_to_dir_replacement_on_removal() {
    let harness = Harness::new();
    let private = harness.clone_private();
    fs::remove_file(private.join("AGENTS.md")).unwrap();
    fs::create_dir(private.join("AGENTS.md")).unwrap();
    fs::write(private.join("AGENTS.md/new.txt"), "child content\n").unwrap();
    harness.repo.lock().unwrap().commit(
        &[
            ("/AGENTS.md", None),
            ("/AGENTS.md/new.txt", Some("child content\n")),
        ],
        false,
    );

    let synced = harness.run(&private, &["workspace", "sync"]);
    assert!(private.join("AGENTS.md").is_dir());
    assert_eq!(read(private.join("AGENTS.md/new.txt")), "child content\n");
    assert_eq!(paths(&synced["removed"]), vec!["/AGENTS.md"]);
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["clean"], true, "{status}");
}

#[test]
fn recreated_repository_incarnation_uses_a_fresh_native_store() {
    let harness = Harness::new();
    harness
        .repo
        .lock()
        .unwrap()
        .commit(&[("/README.md", Some("first incarnation\n"))], false);
    let first_checkout = harness.clone_private();
    let first_store = harness.store();
    assert_eq!(
        read(first_checkout.join("README.md")),
        "first incarnation\n"
    );

    {
        let mut recreated = super::server::FakeRepo::default();
        recreated.incarnation_id = Some("inc-2".into());
        recreated.commit(&[("/README.md", Some("recreated repo\n"))], true);
        *harness.repo.lock().unwrap() = recreated;
    }

    let second_checkout = harness.dir("recreated");
    let cloned = harness.run(
        harness.work.path(),
        &[
            "clone",
            "owner/repo",
            "recreated",
            "--view",
            "private",
            "--native",
        ],
    );
    let second_store = harness.store();
    assert_ne!(first_store, second_store);
    assert_eq!(cloned["store"], json!(second_store), "{cloned}");
    assert_eq!(read(second_checkout.join("README.md")), "recreated repo\n");
    assert_eq!(
        read(first_checkout.join("README.md")),
        "first incarnation\n"
    );
}

#[cfg(unix)]
#[test]
fn clean_tracked_symlink_can_be_replaced_by_directory_without_following_target() {
    let harness = Harness::new();
    let private = harness.clone_private();
    let outside = crate::support::TempDir::new("tracked-link-target");
    let target = outside.path().to_str().unwrap();
    harness
        .repo
        .lock()
        .unwrap()
        .commit_symlink("/assets", target);
    harness.run(&private, &["workspace", "sync"]);
    assert!(
        fs::symlink_metadata(private.join("assets"))
            .unwrap()
            .file_type()
            .is_symlink()
    );

    harness.repo.lock().unwrap().commit(
        &[("/assets", None), ("/assets/new.txt", Some("inside\n"))],
        false,
    );
    let synced = harness.run(&private, &["workspace", "sync"]);
    assert_eq!(paths(&synced["removed"]), vec!["/assets"]);
    assert_eq!(paths(&synced["written"]), vec!["/assets/new.txt"]);
    assert!(private.join("assets").is_dir());
    assert_eq!(read(private.join("assets/new.txt")), "inside\n");
    assert!(!outside.path().join("new.txt").exists());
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

    harness.repo.lock().unwrap().commit(
        &[("/README.md", Some("remote\n")), ("/docs/old.md", None)],
        false,
    );

    let stderr = failure(&harness, &private, &["workspace", "sync"]);
    assert!(stderr.contains("/README.md"), "{stderr}");
    assert!(stderr.contains("/docs/old.md"), "{stderr}");
    assert_eq!(read(readme), "HELLO\n");
    assert_eq!(read(doc), "OLD\n");
}

#[test]
fn sync_refreshes_cached_view_definitions_when_server_adds_a_zone() {
    let harness = Harness::with_access("partner");
    let config_with_partner_zones =
        |partner_zones: &[&str]| -> scope_domain::repo_config::RepoConfig {
            let mut config = super::server::native_config();
            config.views = serde_json::from_value(json!({
            "zones": ["public", "partner", "private"],
            "views": [
                {"id": "public", "name": "Public", "zones": ["public"], "readers": "anyone"},
                {"id": "partner", "name": "Partner", "zones": partner_zones, "readers": "assigned"},
                {"id": "private", "name": "Private", "zones": "all", "readers": "assigned"},
            ]
        }))
        .unwrap();
            config
                .files
                .rules
                .push(scope_domain::repo_config::RepoConfigFileRule {
                    path: "/partner/**".to_string(),
                    zone: super::server::zone("partner"),
                });
            config.validate().unwrap();
            config
        };
    {
        let mut repo = harness.repo.lock().unwrap();
        repo.config = Some(config_with_partner_zones(&["public"]));
        repo.commit(&[("/partner/notes.txt", Some("partner info\n"))], false);
    }

    let cloned = harness.run(
        harness.work.path(),
        &[
            "clone",
            "owner/repo",
            "partner",
            "--view",
            "partner",
            "--native",
        ],
    );
    assert_eq!(cloned["files"], 4, "{cloned}");
    let partner = harness.dir("partner");
    assert!(!partner.join("partner/notes.txt").exists());
    assert!(!partner.join("internal/secret.ts").exists());

    harness.repo.lock().unwrap().config = Some(config_with_partner_zones(&["public", "partner"]));

    let synced = harness.run(&partner, &["workspace", "sync"]);
    assert_eq!(paths(&synced["written"]), vec!["/partner/notes.txt"]);
    assert_eq!(read(partner.join("partner/notes.txt")), "partner info\n");
    assert!(!partner.join("internal/secret.ts").exists());

    let second = harness.run(&partner, &["workspace", "sync"]);
    assert!(paths(&second["written"]).is_empty(), "{second}");
    assert!(paths(&second["removed"]).is_empty(), "{second}");
    let status = harness.run(&partner, &["workspace", "status"]);
    assert_eq!(status["clean"], true, "{status}");
}

fn change_list(status: &Value) -> Vec<String> {
    status["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| format!("{} {}", change["status"].as_str().unwrap(), change["path"]))
        .collect()
}

#[test]
fn auto_rebased_push_fetches_the_concurrent_commit_instead_of_faking_a_delta() {
    let harness = Harness::new();
    let private = harness.clone_private();
    harness.run(
        &private,
        &["workspace", "add", "../public", "--view", "public"],
    );
    harness
        .repo
        .lock()
        .unwrap()
        .commit(&[("/docs/theirs.md", Some("theirs\n"))], false);
    fs::write(private.join("README.md"), "ours\n").unwrap();
    harness.take_log();

    let pushed = harness.run(&private, &["workspace", "push", "-m", "ours"]);
    assert_eq!(
        harness.take_log(),
        ["prepare private", "apply private", "sync private"]
    );
    assert_eq!(pushed["frontier"], json!({"private": 1, "public": 3}));
    assert_eq!(read(private.join("README.md")), "ours\n");
    assert_eq!(read(private.join("docs/theirs.md")), "theirs\n");
    let zone: Value =
        serde_json::from_str(&read(harness.store().join("zones/public.json"))).unwrap();
    assert_eq!(zone["head_seq"], 3, "{zone}");
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["clean"], true, "{status}");

    let synced = harness.run(&private, &["workspace", "sync"]);
    assert!(paths(&synced["written"]).is_empty(), "{synced}");
    assert_eq!(read(private.join("docs/theirs.md")), "theirs\n");

    let public = harness.dir("public");
    let synced = harness.run(&public, &["workspace", "sync"]);
    assert_eq!(paths(&synced["written"]), ["/README.md", "/docs/theirs.md"]);
    assert_eq!(read(public.join("README.md")), "ours\n");
    assert_eq!(read(public.join("docs/theirs.md")), "theirs\n");
}

#[test]
fn gitignore_hides_untracked_files_but_keeps_tracked_files_tracked() {
    let harness = Harness::new();
    let private = harness.clone_private();
    fs::write(
        private.join(".gitignore"),
        ".env\ntarget/\n*.log\nREADME.md\n",
    )
    .unwrap();
    fs::write(private.join(".env"), "SECRET=1\n").unwrap();
    fs::create_dir_all(private.join("target/debug")).unwrap();
    fs::write(private.join("target/debug/out.bin"), "bin\n").unwrap();
    fs::write(private.join("src/trace.log"), "log\n").unwrap();
    fs::write(private.join("docs/.gitignore"), "!keep.log\n").unwrap();
    fs::write(private.join("docs/keep.log"), "kept\n").unwrap();
    fs::write(private.join("README.md"), "tracked edit\n").unwrap();

    let status = harness.run(&private, &["workspace", "status"]);
    let expected = [
        r#"added "/.gitignore""#,
        r#"modified "/README.md""#,
        r#"added "/docs/.gitignore""#,
        r#"added "/docs/keep.log""#,
    ];
    assert_eq!(change_list(&status), expected, "{status}");

    let pushed = harness.run(&private, &["workspace", "push", "-m", "ignore"]);
    assert_eq!(pushed["operations"], 4, "{pushed}");
    {
        let repo = harness.repo.lock().unwrap();
        assert_eq!(repo.content("/README.md").unwrap(), "tracked edit\n");
        assert_eq!(repo.content("/docs/keep.log").unwrap(), "kept\n");
        for ignored in ["/.env", "/target/debug/out.bin", "/src/trace.log"] {
            assert!(repo.content(ignored).is_none(), "{ignored} was pushed");
        }
    }
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["clean"], true, "{status}");

    fs::remove_file(private.join("README.md")).unwrap();
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(change_list(&status), [r#"deleted "/README.md""#]);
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

    let stderr = failure(&harness, &private, &["workspace", "sync"]);
    assert!(stderr.contains("recreated"), "{stderr}");
    assert!(stderr.contains("scope clone --native"), "{stderr}");
    assert_eq!(read(private.join("README.md")), "hello\n");
    assert_eq!(read(private.join(".scope-workspace.json")), marker);
    assert_eq!(read(store.join("zones/public.json")), zone);
}

#[test]
fn cached_workspace_add_needs_no_session_or_network() {
    let harness = Harness::new();
    let private = harness.clone_private();
    fs::remove_dir_all(harness.server.config.path().join("scope/sessions")).unwrap();
    harness.take_log();
    harness.repo.lock().unwrap().session_calls = 0;

    let added = harness.run(
        &private,
        &["workspace", "add", "../public", "--view", "public"],
    );
    assert_eq!(added["files"], 4, "{added}");
    assert_eq!(added["round_trips"], 0, "{added}");
    assert!(harness.take_log().is_empty());
    assert_eq!(harness.repo.lock().unwrap().session_calls, 0);
    assert_eq!(read(harness.dir("public").join("README.md")), "hello\n");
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

    let stderr = failure(
        &harness,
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
    harness
        .repo
        .lock()
        .unwrap()
        .commit(&[("/docs/copy.md", Some("hello\n"))], false);
    let synced = harness.run(&private, &["workspace", "sync"]);
    assert_eq!(paths(&synced["written"]), ["/docs/copy.md"], "{synced}");
    assert_eq!(read(private.join("docs/copy.md")), "hello\n");
    assert_eq!(stored_object(&object), "hello\n");
}

#[test]
fn push_syncs_server_deltas_when_file_label_rules_changed_on_server() {
    let harness = Harness::new();
    let private = harness.clone_private();
    {
        let mut updated = super::server::native_config();
        updated
            .files
            .rules
            .push(scope_domain::repo_config::RepoConfigFileRule {
                path: "/notes/**".to_string(),
                zone: super::server::zone("private"),
            });
        updated.validate().unwrap();
        harness.repo.lock().unwrap().config = Some(updated);
    }
    fs::create_dir_all(private.join("notes")).unwrap();
    fs::write(private.join("notes/secret.md"), "classified\n").unwrap();
    harness.take_log();

    let pushed = harness.run(&private, &["workspace", "push", "-m", "add note"]);
    assert_eq!(
        harness.take_log(),
        ["prepare private", "apply private", "sync private"]
    );
    assert_eq!(pushed["frontier"], json!({"private": 2, "public": 1}));
    assert!(marker_zones(&private).contains(&"/notes/secret.md private".to_string()));
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["clean"], true, "{status}");
}

#[test]
fn push_rejects_a_recreated_repository_incarnation() {
    let harness = Harness::new();
    let private = harness.clone_private();
    {
        let mut recreated = super::server::FakeRepo::default();
        recreated.incarnation_id = Some("inc-2".into());
        recreated.commit(&[("/README.md", Some("recreated\n"))], false);
        recreated.commit(&[("/internal/secret.ts", Some("new\n"))], false);
        *harness.repo.lock().unwrap() = recreated;
    }
    fs::write(private.join("README.md"), "stale checkout edit\n").unwrap();

    let stderr = failure(&harness, &private, &["workspace", "push", "-m", "stale"]);
    assert!(stderr.contains("conflict"), "{stderr}");
    assert_eq!(
        harness.repo.lock().unwrap().content("/README.md").unwrap(),
        "recreated\n"
    );
}

#[cfg(unix)]
#[test]
fn scan_skips_special_files_such_as_unix_sockets() {
    let harness = Harness::new();
    let private = harness.clone_private();
    let _listener = std::os::unix::net::UnixListener::bind(private.join("agent.sock")).unwrap();

    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["clean"], true, "{status}");
    assert!(status["changes"].as_array().unwrap().is_empty(), "{status}");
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

    let stderr = failure(
        &harness,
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

    let status = harness.run(&public, &["workspace", "status"]);
    assert_eq!(status["clean"], true, "{status}");
    assert!(status["changes"].as_array().unwrap().is_empty(), "{status}");
}

#[test]
fn sync_follows_paginated_server_responses_until_caught_up() {
    let harness = Harness::new();
    let private = harness.clone_private();
    {
        let mut repo = harness.repo.lock().unwrap();
        repo.commit(&[("/p1.txt", Some("one\n"))], false);
        repo.commit(&[("/p2.txt", Some("two\n"))], false);
        repo.commit(&[("/internal/p3.txt", Some("three\n"))], false);
        repo.sync_page_limit = Some(1);
    }
    harness.take_log();

    let synced = harness.run(&private, &["workspace", "sync"]);
    assert_eq!(
        harness.take_log(),
        ["sync private", "sync private", "sync private"]
    );
    assert_eq!(synced["frontier"], json!({"private": 2, "public": 3}));
    assert_eq!(read(private.join("p1.txt")), "one\n");
    assert_eq!(read(private.join("p2.txt")), "two\n");
    assert_eq!(read(private.join("internal/p3.txt")), "three\n");
}

#[cfg(unix)]
#[test]
fn non_utf8_symlink_targets_round_trip_through_push_and_sync() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let harness = Harness::new();
    let private = harness.clone_private();
    let public = harness.dir("public");
    harness.run(
        &private,
        &["workspace", "add", "../public", "--view", "public"],
    );

    let raw_target = b"target-\xff.txt";
    std::os::unix::fs::symlink(OsStr::from_bytes(raw_target), private.join("raw-link")).unwrap();
    harness.run(&private, &["workspace", "push", "-m", "add raw symlink"]);
    let status = harness.run(&private, &["workspace", "status"]);
    assert_eq!(status["clean"], true, "{status}");

    harness.run(&public, &["workspace", "sync"]);
    assert_eq!(
        fs::read_link(public.join("raw-link"))
            .unwrap()
            .as_os_str()
            .as_bytes(),
        raw_target
    );
    let public_status = harness.run(&public, &["workspace", "status"]);
    assert_eq!(public_status["clean"], true, "{public_status}");
}
