use super::*;
use crate::vcs::SlabReads;
use request_tips::{request_oid, restarted};
use stale_reads::PausedReads;
use std::{collections::BTreeSet, process::Output};
use tokio::sync::Semaphore;

const STRICT: [&str; 6] = [
    "-c",
    "transfer.fsckObjects=true",
    "-c",
    "fetch.unpackLimit=1",
    "fetch",
    "--quiet",
];

fn delete(path: &str) -> DeltaOp {
    DeltaOp::Delete {
        path: ScopePath::parse(path).unwrap(),
    }
}

impl ViewRepo {
    pub(in crate::workflow_tests) async fn without_repositories(&self) -> Self {
        let mut state = self.state().clone();
        state.data_dir = Arc::new("/dev/null".into());
        Self::serve(Native::of(state)).await
    }

    async fn fetch_from(&self, server: &Self, (dir, view): (&str, &str), wanted: &str) -> Output {
        let refspec = format!("+{wanted}:refs/remotes/origin/fetched");
        let url = server.url(view);
        let args = [&STRICT[..], &[&url, &refspec]].concat();
        self.git(dir, Some(&owner()), &args).await
    }

    async fn fetched(&self, server: &Self, from: (&str, &str), wanted: &str) -> String {
        let fetched = self.fetch_from(server, from, wanted).await;
        assert!(fetched.status.success(), "{}", text(&fetched));
        let tip = ["rev-parse", "refs/remotes/origin/fetched"];
        self.ok(from.0, None, &tip).await
    }

    async fn objects(&self, dir: &str, tip: &str) -> Vec<String> {
        let listed = self.ok(dir, None, &["rev-list", "--objects", tip]).await;
        let mut objects = listed.lines().map(str::to_string).collect::<Vec<_>>();
        objects.sort();
        objects
    }

    pub(super) async fn assert_matches_a_rebuild(
        &self,
        (dir, view): (&str, &str),
        tip: &str,
        name: &str,
    ) {
        let newest = format!(
            "DELETE FROM scope_vcs_git_anchors WHERE view_id = '{view}' AND repo_seq = (
                SELECT MAX(repo_seq) FROM scope_vcs_git_anchors WHERE view_id = '{view}')"
        );
        self.native.sql(&newest).await;
        let rebuilt = Self::serve(Native::of(restarted(self.state()))).await;
        rebuilt.clone_ok(view, Some(&owner()), name).await;
        let head = rebuilt.ok(name, None, &["rev-parse", "HEAD"]).await;
        assert_eq!(head, tip, "{view}");
        let expected = rebuilt.objects(name, "HEAD").await;
        assert_eq!(self.objects(dir, tip).await, expected, "{view}");
        self.ok(dir, None, &["fsck", "--full", "--strict"]).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn small_fetches_build_no_repository_and_match_a_full_export() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let native = &bridge.native;
    native.seed_main().await;
    let files: &[(&str, &[u8])] = &[
        ("/foo", b"file\n"),
        ("/foo.txt", b"dot\n"),
        ("/foo-bar/a", b"dash\n"),
        ("/deep/er/only", b"alone\n"),
        ("/\u{dc}n\u{ef} \"code\"/z", b"name\n"),
        ("/secret/deep/key", b"hidden\n"),
    ];
    native.push_files("private", &owner, files).await;
    for view in ["private", "public"] {
        bridge.clone_ok(view, Some(&owner), view).await;
    }
    let direct = bridge.without_repositories().await;

    let executable = DeltaOp::Upsert {
        path: ScopePath::parse("/tool").unwrap(),
        mode: scope_vcs::FileMode::Executable,
        object_id: scope_vcs::blob_id(b"run\n"),
        size_bytes: 4,
    };
    native
        .push("private", &owner, &[executable], vec![upload(b"run\n")])
        .await;
    let removed = [delete("/foo"), delete("/deep/er/only")];
    native.push("private", &owner, &removed, Vec::new()).await;
    let nested: &[(&str, &[u8])] = &[
        ("/foo/inside", b"folder\n"),
        ("/README.md", b"again\n"),
        ("/secret/deep/key", b"rotated\n"),
    ];
    native.push_files("private", &owner, nested).await;
    let returned: &[(&str, &[u8])] = &[("/deep/er/only", b"alone\n")];
    native.push_files("private", &owner, returned).await;
    for view in ["private", "public"] {
        let from = (view, view);
        let tip = bridge.fetched(&direct, from, "refs/heads/main").await;
        bridge.assert_matches_a_rebuild(from, &tip, view).await;
        let hidden = bridge.objects(view, &tip).await.join("\n");
        assert_eq!(hidden.contains("secret"), view == "private", "{hidden}");
    }

    let request = native.start_request_id(&owner, "draft", "private").await;
    let draft: &[(&str, &[u8])] = &[("/foo/draft", b"draft\n"), ("/secret/plan", b"plan\n")];
    bridge.pull("private", &owner).await;
    native
        .revise_files(("private", &owner), &request, draft)
        .await;
    let listed = direct.listed(Some(&owner), "private").await;
    assert_eq!(listed, bridge.rebuilt(Some(&owner), "private").await);
    let wanted = request_oid(&listed, "draft");
    let from = ("private", "private");
    let fetched = bridge.fetched(&direct, from, "refs/requests/draft").await;
    assert_eq!(fetched, wanted);
    bridge
        .ok("private", None, &["fsck", "--full", "--strict"])
        .await;
    let sent = ["show", "--format=", "--name-only", &fetched];
    let sent = bridge.ok("private", None, &sent).await;
    assert_eq!(sent, "foo/draft\nsecret/plan");

    let large = slabs::large(2 * 1024 * 1024, 5);
    let deep = format!("/{}file", "d/".repeat(200));
    for (name, path, contents) in [("large", "/large", &large[..]), ("deep", &deep, b"deep\n")] {
        native
            .push_files("private", &owner, &[(path, contents)])
            .await;
        let refused = bridge.fetch_from(&direct, from, "refs/heads/main").await;
        assert!(!refused.status.success(), "{name}: {}", text(&refused));
        let tip = bridge.fetched(&bridge, from, "refs/heads/main").await;
        bridge.assert_matches_a_rebuild(from, &tip, name).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remembered_folders_never_answer_another_view_policy_or_repository() {
    let bridge = ViewRepo::serve(native().await).await;
    let (owner, member) = (owner(), member());
    let native = &bridge.native;
    native.seed_main().await;
    let request = native.start_request_id(&owner, "draft", "private").await;
    native
        .revise_files(("private", &owner), &request, &[("/draft", b"draft\n")])
        .await;
    let listed = bridge.listed(Some(&owner), "private").await;
    let draft = request_oid(&listed, "draft");
    for (view, bearer) in [("private", &owner), ("public", &member)] {
        bridge.clone_ok(view, Some(bearer), view).await;
    }
    native
        .push_files("private", &owner, &[("/README.md", b"next\n")])
        .await;
    for (view, bearer) in [("private", &owner), ("public", &member)] {
        bridge.pull(view, bearer).await;
    }
    let old = bridge.ok("public", None, &["rev-parse", "HEAD~1"]).await;
    let hidden = bridge.ok("private", None, &["rev-parse", "HEAD"]).await;
    let held = bridge.ok("private", None, &["rev-parse", "HEAD~1"]).await;
    let shown = bridge.ok("public", None, &["rev-parse", "HEAD"]).await;
    let asked = |view: &'static str, bearer: &str, want: &str, have: &str| {
        let app = native.app.clone();
        let mut body = crate::git::upload::pkt_line(b"command=fetch\n");
        body.extend(b"0001");
        for line in [
            format!("want {want}\n"),
            format!("have {have}\n"),
            "done\n".to_string(),
        ] {
            body.extend(crate::git::upload::pkt_line(line.as_bytes()));
        }
        body.extend(b"0000");
        let request = Request::builder()
            .method("POST")
            .uri(format!("/git/{view}/owner/repo/git-upload-pack"))
            .header("Git-Protocol", "version=2")
            .header(AUTHORIZATION, bearer)
            .body(Body::from(body))
            .unwrap();
        async move {
            let response = app.oneshot(request).await.unwrap();
            let sent = to_bytes(response.into_body(), 1024 * 1024).await;
            let sent = sent.unwrap_or_default();
            sent.windows(4).any(|window| window == b"PACK")
        }
    };
    assert!(asked("private", &owner, &hidden, &held).await);
    assert!(asked("private", &owner, &draft, &held).await);
    assert!(asked("public", &member, &shown, &old).await);
    for (want, have) in [(&hidden, &held), (&hidden, &old), (&draft, &held)] {
        assert!(!asked("private", &member, want, have).await);
        assert!(!asked("public", &member, want, have).await);
    }

    let read_all = "UPDATE scope_repository_members
        SET permissions = jsonb_set(permissions, '{view}', '\"private\"')";
    native.sql(read_all).await;
    assert!(asked("private", &member, &hidden, &held).await);
    let read_public = read_all.replace("\"private\"", "\"public\"");
    native.sql(&read_public).await;
    assert!(!asked("private", &member, &hidden, &held).await);

    let narrowed = [("/secret/**", "private"), ("/README.md", "private")];
    native.set_rules(&narrowed).await;
    assert!(!asked("public", &member, &shown, &old).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn damaged_records_and_large_catch_ups_are_never_sent_directly() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let native = &bridge.native;
    let from = ("reader", "private");
    let names = (0..400).map(|index| format!("/flat/file-{index}"));
    let names = names.collect::<Vec<_>>();
    let files = names.iter().map(|name| (name.as_str(), name.as_bytes()));
    let files = files.collect::<Vec<_>>();
    native.push_files("private", &owner, &files).await;
    bridge.clone_ok("private", Some(&owner), "reader").await;
    let direct = bridge.without_repositories().await;
    let change = async |contents: &[u8]| {
        let files: &[(&str, &[u8])] = &[("/flat/file-1", contents)];
        native.push_files("private", &owner, files).await;
    };

    change(b"one\n").await;
    bridge.fetched(&direct, from, "refs/heads/main").await;
    for round in 0..6 {
        change(format!("unread {round}\n").as_bytes()).await;
    }
    let listings = futures_util::future::join_all((0..4).map(|_| async {
        let url = direct.url("private");
        bridge.git("", Some(&owner), &["ls-remote", &url]).await
    }));
    let copied_too_much = listings.await;
    assert!(
        copied_too_much
            .iter()
            .all(|listed| !listed.status.success())
    );
    let tip = bridge.fetched(&bridge, from, "refs/heads/main").await;
    bridge.assert_matches_a_rebuild(from, &tip, "rebuilt").await;

    change(b"together\n").await;
    let listed =
        futures_util::future::join_all((0..4).map(|_| direct.remote_main("private", &owner)));
    let listed = listed.await.into_iter().collect::<BTreeSet<_>>();
    assert_eq!(listed.len(), 1, "{listed:?}");
    let tip = listed.first().unwrap();
    let recorded = |text: &str| {
        format!("UPDATE scope_vcs_git_anchors SET commit_object = {text} WHERE git_oid = '{tip}'")
    };
    native.sql(&recorded("commit_object || 'x'")).await;
    let damaged = bridge.fetch_from(&bridge, from, "refs/heads/main").await;
    assert!(!damaged.status.success(), "{}", text(&damaged));
    assert!(text(&damaged).contains("Scope"), "{}", text(&damaged));
    native.sql(&recorded("left(commit_object, -1)")).await;
    assert_eq!(bridge.fetched(&direct, from, "refs/heads/main").await, *tip);

    change(b"honest\n").await;
    let forged = "UPDATE scope_vcs_delta_log SET ops_json =
        replace(ops_json::text, '/flat/file-1', '/flat/forged')::jsonb
        WHERE repo_seq = (SELECT MAX(repo_seq) FROM scope_vcs_delta_log)";
    native.sql(forged).await;
    let url = direct.url("private");
    let refused = bridge.git("", Some(&owner), &["ls-remote", &url]).await;
    assert!(!refused.status.success(), "{}", text(&refused));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_that_never_arrives_does_not_hold_up_another_listing() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let native = &bridge.native;
    native.seed_main().await;
    for view in ["private", "public"] {
        bridge.clone_ok(view, Some(&owner), view).await;
    }
    let request = native.start_request_id(&owner, "draft", "private").await;
    let large = slabs::large(300 * 1024, 5);
    native
        .revise_files(("private", &owner), &request, &[("/secret/large", &large)])
        .await;
    native
        .push_files("private", &owner, &[("/README.md", b"next\n")])
        .await;

    let mut state = bridge.state().clone();
    let paused = Arc::new(PausedReads {
        stored: state.object_backend.clone(),
        reached: Semaphore::new(0),
        released: Semaphore::new(0),
    });
    state.object_backend = paused.clone();
    state.slab_reads = Arc::new(SlabReads::new(false));
    state.data_dir = Arc::new("/dev/null".into());
    let stuck = ViewRepo::serve(Native::of(state)).await;
    let waiting = (0..4).map(|_| stuck.listed(Some(&owner), "private"));
    let answered = async {
        paused.reached.acquire().await.unwrap().forget();
        let public = stuck.remote_main("public", &owner).await;
        paused.released.add_permits(1);
        public
    };
    let (waited, public) = tokio::join!(futures_util::future::join_all(waiting), answered);
    let from = ("public", "public");
    assert_eq!(
        bridge.fetched(&stuck, from, "refs/heads/main").await,
        public
    );
    bridge
        .assert_matches_a_rebuild(from, &public, "rebuilt")
        .await;
    let rebuilt = bridge.rebuilt(Some(&owner), "private").await;
    assert!(waited.iter().all(|listed| *listed == rebuilt), "{waited:?}");
}
