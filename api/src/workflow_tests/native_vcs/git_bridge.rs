use super::*;
mod blob_packs;
mod direct;
mod direct_pushes;
mod first_push;
mod full_history;
mod held_requests;
mod large_files;
mod long_gaps;
mod moving_main;
mod over_limit;
mod request_tips;
mod restore;
mod retired_history;
mod sealed_packs;
mod shared_objects;
mod stacks;
mod stale_pushes;
mod stalled_downloads;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn git_first_push_initializes_native_repo_and_clones_respect_views() {
    let bridge = ViewRepo::serve(native_with(RepoLifecycleState::AwaitingFirstPush).await).await;
    let anonymous = bridge.clone("public", None, "early").await;
    assert!(!anonymous.status.success(), "{}", text(&anonymous));

    bridge
        .ok("", None, &["init", "--quiet", "-b", "main", "seed"])
        .await;
    let files = [
        ("README.md", "hello from git\n"),
        ("src/lib.rs", "pub fn lib() {}\n"),
        ("secret/key.txt", "private key material\n"),
    ];
    bridge.commit("seed", &files, "Initial import").await;
    bridge
        .push_ok("seed", &owner(), "private", "HEAD:refs/heads/main")
        .await;

    let opened = bridge.native.open("private", &owner()).await;
    assert_eq!(
        manifest_paths(&opened, "public"),
        ["/README.md", "/src/lib.rs"]
    );
    assert_eq!(manifest_paths(&opened, "private"), ["/secret/key.txt"]);

    bridge.clone_ok("private", Some(&owner()), "private").await;
    assert_eq!(
        bridge.read("private", "secret/key.txt").as_deref(),
        Some(files[2].1)
    );
    let log = bridge
        .ok("private", None, &["log", "--format=%an|%s"])
        .await;
    assert_eq!(log, "View Tester|Initial import");

    bridge.clone_ok("public", None, "public").await;
    assert_eq!(
        bridge.read("public", "README.md").as_deref(),
        Some(files[0].1)
    );
    assert_eq!(bridge.read("public", "secret/key.txt"), None);
    let objects = bridge
        .ok("public", None, &["rev-list", "--objects", "--all"])
        .await;
    assert!(!objects.contains("secret"), "{objects}");
    let blobs = bridge
        .ok(
            "public",
            None,
            &["cat-file", "--batch-all-objects", "--batch-check"],
        )
        .await;
    assert_eq!(blobs.matches(" blob ").count(), 2, "{blobs}");

    let deletes = [
        DeltaOp::Delete {
            path: ScopePath::parse("/README.md").unwrap(),
        },
        DeltaOp::Delete {
            path: ScopePath::parse("/src/lib.rs").unwrap(),
        },
    ];
    bridge
        .native
        .push("private", &owner(), &deletes, Vec::new())
        .await;
    let hidden = bridge.clone("public", None, "hidden").await;
    assert!(!hidden.status.success(), "{}", text(&hidden));
    assert!(bridge.read("hidden", "secret/key.txt").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_first_push_keeps_local_history_through_visibility_changes() {
    let bridge = ViewRepo::serve(native_with(RepoLifecycleState::AwaitingFirstPush).await).await;
    let (private, public) = (bridge.url("private"), bridge.url("public"));
    bridge
        .ok("", None, &["init", "--quiet", "-b", "main", "seed"])
        .await;
    bridge
        .commit("seed", &[("README.md", "one\n")], "First")
        .await;
    bridge
        .commit("seed", &[("README.md", "two\n")], "Second")
        .await;
    let local = bridge.ok("seed", None, &["rev-parse", "HEAD"]).await;
    bridge
        .push_ok("seed", &owner(), "private", "HEAD:refs/heads/main")
        .await;
    let main = ["ls-remote", &private, "refs/heads/main"];
    let listed = bridge.ok("", Some(&owner()), &main).await;
    assert!(listed.starts_with(&local), "{listed}");
    let main = ["ls-remote", &public, "refs/heads/main"];
    let listed = bridge.ok("", None, &main).await;
    assert!(!listed.starts_with(&local), "{listed}");

    let pull = ["pull", "--quiet", "--ff-only", &private, "main"];
    bridge.clone_ok("private", Some(&owner()), "behind").await;
    let guide = [("/guide.md", b"guide\n".as_slice())];
    let native = &bridge.native;
    native.push_files("private", &owner(), &guide).await;
    bridge.ok("seed", Some(&owner()), &pull).await;
    let log = bridge.ok("seed", None, &["log", "--format=%s"]).await;
    assert_eq!(log.lines().skip(1).collect::<Vec<_>>(), ["Second", "First"]);
    let before = bridge.ok("seed", None, &["rev-parse", "HEAD"]).await;

    set_test_file_zones(&native.state, &[("/README.md", "private")]).await;
    bridge.ok("seed", Some(&owner()), &pull).await;
    let after = bridge.ok("seed", None, &["rev-parse", "HEAD"]).await;
    assert_eq!(after, before);
    let guide = [("/guide.md", b"newer guide\n".as_slice())];
    native.push_files("private", &owner(), &guide).await;
    bridge.ok("seed", Some(&owner()), &pull).await;
    let parent = bridge.ok("seed", None, &["rev-parse", "HEAD~1"]).await;
    assert_eq!(parent, before);

    let log = bridge.ok("seed", None, &["log", "--format=%s"]).await;
    assert!(log.ends_with("Second\nFirst"), "{log}");

    let fetch = bridge.git("behind", Some(&owner()), &["fetch"]).await;
    assert!(!fetch.status.success(), "{}", text(&fetch));
    assert!(text(&fetch).contains("Clone again"), "{}", text(&fetch));
    let deep = ["fetch", "--depth=1000000", "origin"];
    let rebase = ["pull", "--rebase", "origin", "main"];
    bridge.ok("behind", Some(&owner()), &deep).await;
    bridge.ok("behind", Some(&owner()), &rebase).await;
    let head = bridge.ok("seed", None, &["rev-parse", "HEAD"]).await;
    let caught_up = ["rev-parse", "HEAD"];
    assert_eq!(bridge.ok("behind", None, &caught_up).await, head);

    bridge.clone_ok("private", Some(&owner()), "ahead").await;
    set_test_file_zones(&native.state, &[("/guide.md", "private")]).await;
    bridge.ok("seed", Some(&owner()), &pull).await;
    assert_eq!(bridge.ok("seed", None, &["rev-parse", "HEAD"]).await, head);
    let commit = "alias.later=!GIT_COMMITTER_DATE='@4102444800 +0000' \
                  git commit --quiet --allow-empty -m Local";
    for _ in 0..20 {
        bridge.ok("ahead", None, &["-c", commit, "later"]).await;
    }
    let newest = [("/guide.md", b"newest guide\n".as_slice())];
    native.push_files("private", &owner(), &newest).await;
    bridge.ok("ahead", Some(&owner()), &["fetch"]).await;

    bridge.clone_ok("private", Some(&owner()), "unseen").await;
    bridge
        .commit("unseen", &[("mine.txt", "mine\n")], "Mine")
        .await;
    let unseen = [("/guide.md", b"unseen guide\n".as_slice())];
    native.push_files("private", &owner(), &unseen).await;
    set_test_file_zones(&native.state, &[("/README.md", "private")]).await;
    let fetch = bridge.git("unseen", Some(&owner()), &["fetch"]).await;
    assert!(text(&fetch).contains("Clone again"), "{}", text(&fetch));
    bridge.ok("unseen", Some(&owner()), &deep).await;
    bridge.ok("unseen", Some(&owner()), &rebase).await;
    let log = bridge
        .ok("unseen", None, &["log", "-2", "--format=%s"])
        .await;
    assert!(log.starts_with("Mine\n"), "{log}");
    assert_eq!(
        bridge.read("unseen", "guide.md").as_deref(),
        Some("unseen guide\n")
    );
    set_test_file_zones(&native.state, &[("/guide.md", "private")]).await;

    bridge.clone_ok("private", Some(&owner()), "fresh").await;
    assert_eq!(bridge.read("fresh", "README.md").as_deref(), Some("two\n"));
    bridge.clone_ok("public", None, "outside").await;
    let public = bridge.read("outside", "README.md");
    assert_eq!(public.as_deref(), Some("two\n"));
    assert_eq!(bridge.read("outside", "guide.md"), None);
    let log = bridge
        .ok("outside", None, &["log", "--format=%an|%s"])
        .await;
    assert!(!log.contains("View Tester"), "{log}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn git_push_and_pull_fast_forward_across_native_writes() {
    let bridge = ViewRepo::serve(native().await).await;
    let readme = b"version one\n".to_vec();
    bridge
        .native
        .push_files("private", &owner(), &[("/README.md", &readme)])
        .await;
    bridge.clone_ok("private", Some(&owner()), "a").await;
    let first = bridge.ok("a", None, &["rev-parse", "HEAD"]).await;
    let remote = bridge.url("private");
    let listed = bridge
        .ok(
            "",
            Some(&owner()),
            &["ls-remote", &remote, "refs/heads/main"],
        )
        .await;
    assert!(listed.starts_with(&first), "{listed}");

    let guide = b"native guide\n".to_vec();
    bridge
        .native
        .push_files("private", &owner(), &[("/docs/guide.md", &guide)])
        .await;
    bridge
        .ok("a", Some(&owner()), &["pull", "--quiet", "--ff-only"])
        .await;
    assert_eq!(
        bridge.read("a", "docs/guide.md").as_deref(),
        Some("native guide\n")
    );
    let parent = bridge.ok("a", None, &["rev-parse", "HEAD~1"]).await;
    assert_eq!(parent, first);

    bridge
        .commit(
            "a",
            &[("README.md", "version two\n")],
            "Edit readme over Git",
        )
        .await;
    bridge
        .push_ok("a", &owner(), "private", "HEAD:refs/heads/main")
        .await;
    let synced = bridge.native.sync("private", &owner(), true).await;
    assert!(
        synced
            .objects
            .iter()
            .any(|object| object.bytes == b"version two\n")
    );
    let history = bridge
        .native
        .json_ok(
            "GET",
            &routes::repo_history(TEST_REPO_OWNER, TEST_REPO_NAME),
            &owner(),
            None,
        )
        .await;
    assert!(
        history.to_string().contains("Edit readme over Git"),
        "{history}"
    );

    bridge.clone_ok("private", Some(&owner()), "b").await;
    assert_eq!(
        bridge.read("b", "README.md").as_deref(),
        Some("version two\n")
    );
    bridge
        .ok("a", Some(&owner()), &["pull", "--quiet", "--rebase"])
        .await;
    let a_head = bridge.ok("a", None, &["rev-parse", "HEAD"]).await;
    assert_eq!(a_head, bridge.ok("b", None, &["rev-parse", "HEAD"]).await);

    bridge
        .commit("a", &[("notes.txt", "from a\n")], "Add notes")
        .await;
    bridge
        .push_ok("a", &owner(), "private", "HEAD:refs/heads/main")
        .await;
    bridge
        .ok("b", Some(&owner()), &["pull", "--quiet", "--ff-only"])
        .await;
    assert_eq!(bridge.read("b", "notes.txt").as_deref(), Some("from a\n"));

    bridge
        .ok("b", None, &["reset", "--quiet", "--hard", "HEAD~1"])
        .await;
    bridge
        .commit("b", &[("stale.txt", "behind\n")], "Stale")
        .await;
    let before = bridge.frontier().await;
    bridge
        .push_err(
            ("b", &owner(), "private"),
            "+HEAD:refs/heads/main",
            "fast-forward",
        )
        .await;
    assert_eq!(bridge.frontier().await, before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn root_agent_instructions_require_a_direct_full_view_main_push() {
    let bridge = ViewRepo::serve(native().await).await;
    bridge.native.seed_main().await;
    bridge
        .native
        .start_request_id(&owner(), "guidance", "private")
        .await;
    bridge.clone_ok("private", Some(&owner()), "work").await;
    bridge
        .commit(
            "work",
            &[("AGENTS.md", "Read the tests.\n")],
            "Set guidance",
        )
        .await;
    let before = bridge.frontier().await;
    bridge
        .push_err(
            ("work", &owner(), "private"),
            "HEAD:refs/requests/guidance",
            "maintainer-controlled path /AGENTS.md",
        )
        .await;
    assert_eq!(bridge.frontier().await, before);
    bridge
        .push_ok("work", &owner(), "private", "HEAD:refs/heads/main")
        .await;
    assert_eq!(
        bridge.native.main_file("/AGENTS.md").await.unwrap(),
        b"Read the tests.\n"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restricted_git_pushes_cannot_touch_private_or_control_paths() {
    let bridge = ViewRepo::serve(native().await).await;
    let member = member();
    bridge.native.seed_main().await;
    bridge.clone_ok("public", Some(&member), "member").await;
    assert_eq!(bridge.read("member", "secret/key.txt"), None);
    let before = bridge.frontier().await;
    for (path, reason) in [
        (
            "secret/leak.txt",
            "request view cannot change path /secret/leak.txt",
        ),
        (
            ".scope/config.toml",
            "maintainer-controlled path /.scope/config.toml",
        ),
    ] {
        bridge.commit("member", &[(path, "nope\n")], "Sneak").await;
        let member_push = ("member", member.as_str(), "public");
        bridge
            .push_err(member_push, "HEAD:refs/heads/main", reason)
            .await;
        assert_eq!(bridge.frontier().await, before);
        bridge
            .ok(
                "member",
                None,
                &["reset", "--quiet", "--hard", "origin/main"],
            )
            .await;
    }
    bridge
        .push_err(
            ("member", &member, "public"),
            "HEAD:refs/tags/v1",
            "refs/requests/<branch> only",
        )
        .await;

    bridge
        .commit("member", &[("README.md", "member edit\n")], "Member edit")
        .await;
    bridge
        .push_ok("member", &member, "public", "HEAD:refs/heads/main")
        .await;
    bridge.clone_ok("private", Some(&owner()), "owner").await;
    assert_eq!(
        bridge.read("owner", "README.md").as_deref(),
        Some("member edit\n")
    );
    assert_eq!(
        bridge
            .read("owner", "secret/key.txt")
            .as_deref()
            .map(str::as_bytes),
        Some(requests::KEY)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn git_pushes_to_request_refs_record_mergeable_native_revisions() {
    let bridge = ViewRepo::serve(native().await).await;
    bridge.native.seed_main().await;
    let request_id = bridge
        .native
        .start_request_id(&owner(), "git-feature", "private")
        .await;
    bridge.clone_ok("private", Some(&owner()), "work").await;
    bridge
        .ok("work", None, &["checkout", "--quiet", "-b", "feature"])
        .await;
    bridge
        .commit(
            "work",
            &[("feature.txt", "feature over git\n")],
            "Add feature",
        )
        .await;
    bridge
        .push_ok(
            "work",
            &owner(),
            "private",
            "HEAD:refs/requests/git-feature",
        )
        .await;

    let changes = bridge.native.changes(&owner(), &request_id, "").await;
    assert_eq!(requests::changed_paths(&changes), ["feature.txt"]);
    assert_eq!(
        changes["revisions"].as_array().unwrap().len(),
        1,
        "{changes}"
    );
    let revision_id = changes["comparison"]["revision_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, diff) = bridge
        .native
        .file_diff(&owner(), &request_id, &revision_id, "feature.txt")
        .await;
    assert_eq!(status, StatusCode::OK, "{diff}");
    assert_eq!(diff["new_content"]["text"], "feature over git\n", "{diff}");

    let remote = bridge.url("private");
    let listed = bridge
        .ok(
            "",
            Some(&owner()),
            &["ls-remote", &remote, "refs/requests/*"],
        )
        .await;
    assert!(listed.ends_with("refs/requests/git-feature"), "{listed}");
    bridge
        .ok(
            "work",
            Some(&owner()),
            &["fetch", "--quiet", &remote, "refs/requests/git-feature"],
        )
        .await;
    let fetched = bridge
        .ok("work", None, &["show", "FETCH_HEAD:feature.txt"])
        .await;
    assert_eq!(fetched, "feature over git");

    bridge
        .push_err(
            ("work", &owner(), "private"),
            "HEAD:refs/requests/nope",
            "no open request named nope",
        )
        .await;

    let (status, merged) = bridge.native.submit_and_merge(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    bridge
        .ok("work", None, &["checkout", "--quiet", "main"])
        .await;
    bridge
        .ok("work", Some(&owner()), &["pull", "--quiet", "--ff-only"])
        .await;
    assert_eq!(
        bridge.read("work", "feature.txt").as_deref(),
        Some("feature over git\n")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn negotiating_unrelated_history_does_not_read_file_contents() {
    use crate::git::upload::pkt_line;
    let bridge = ViewRepo::serve(native().await).await;
    bridge.native.seed_main().await;
    let bytes = slabs::large(1024 * 1024, 5);
    bridge
        .native
        .push(
            "private",
            &owner(),
            &[upsert("/asset", &bytes)],
            vec![upload(&bytes)],
        )
        .await;
    bridge.clone_ok("private", Some(&owner()), "reader").await;
    let tip = bridge.ok("reader", None, &["rev-parse", "HEAD"]).await;
    let parent = bridge.ok("reader", None, &["rev-parse", "HEAD^"]).await;
    let mut body = pkt_line(b"command=fetch\n");
    body.extend(b"0001");
    body.extend(pkt_line(format!("want {tip}\n").as_bytes()));
    for i in 1..=1024 {
        body.extend(pkt_line(format!("have {i:040x}\n").as_bytes()));
    }
    let request = |bearer: String, common: bool| {
        let mut body = body.clone();
        let last = if common { &parent } else { &"f".repeat(40) };
        body.extend(pkt_line(format!("have {last}\n").as_bytes()));
        body.extend(b"0000");
        Request::builder()
            .method("POST")
            .uri("/git/private/owner/repo/git-upload-pack")
            .header("Git-Protocol", "version=2")
            .header(AUTHORIZATION, bearer)
            .body(Body::from(body))
            .unwrap()
    };
    let mut state = bridge.native.state.clone();
    assert_eq!(state.test_object_backend.object_count(), 1);
    state.object_backend = Arc::new(scope_storage::MemoryBackend::default());
    state.slab_reads = Arc::new(crate::vcs::SlabReads::new(false));
    let app = router(state);
    let denied = app.clone().oneshot(request(member(), false)).await.unwrap();
    assert_eq!(denied.status(), StatusCode::NOT_FOUND);
    let response = app.oneshot(request(owner(), false)).await.unwrap();
    let data = to_bytes(response.into_body(), 1024).await.unwrap();
    assert_eq!(&data[..], b"0014acknowledgments\n0008NAK\n0000");

    let response = bridge
        .native
        .app
        .oneshot(request(owner(), true))
        .await
        .unwrap();
    let data = to_bytes(response.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap();
    assert!(data.windows(4).any(|window| window == b"PACK"));
}
