use super::{
    request_tips::{request_oid, restarted},
    *,
};
use crate::vcs::git_bridge::{
    ExportedRepo, GitRead, HistoryReach, NativeGitReader, export_for_read,
};
use std::time::Duration;

const MODEL_BYTES: usize = 700 * 1024;
const MERGE: [&str; 4] = ["pull", "--quiet", "--no-rebase", "--no-edit"];
const REBASE: [&str; 3] = ["pull", "--quiet", "--rebase"];

impl ViewRepo {
    async fn train(&self, versions: std::ops::RangeInclusive<u8>, read: bool) {
        for version in versions {
            let model = slabs::large(MODEL_BYTES, version);
            let secret = format!("hidden {version}\n");
            let files = [
                ("/model", &model[..]),
                ("/secret/key.txt", secret.as_bytes()),
            ];
            self.native.push_files("private", &owner(), &files).await;
            if read {
                self.remote_main("private", &owner()).await;
                self.remote_main("public", &owner()).await;
            }
        }
    }

    async fn draft(&self, dir: &str) -> String {
        self.commit(dir, &[("draft", dir)], "Unpushed").await;
        self.ok(dir, None, &["rev-parse", "origin/main"]).await
    }

    async fn assert_kept_up(&self, dir: &str, held: &str, main: &str) {
        assert_eq!(self.read(dir, "draft").as_deref(), Some(dir));
        for published in [held, main] {
            let kept = ["merge-base", "--is-ancestor", published, "HEAD"];
            self.ok(dir, None, &kept).await;
        }
        self.ok(dir, None, &["fsck", "--full", "--strict"]).await;
    }

    async fn pulled_since(&self, held: &str) -> ExportedRepo {
        let (state, user_id) = (&self.native.state, owner());
        let source = state
            .metadata
            .repositories()
            .git_read_source(TEST_REPO_OWNER, TEST_REPO_NAME, Some(&user_id))
            .await
            .unwrap()
            .unwrap();
        let reader = NativeGitReader::new(source, Some(user_id), &view("private"));
        let held = vec![held.to_string()];
        let pull = GitRead::Fetch {
            wants: Default::default(),
            anchor_hints: held.clone(),
            fetched: held,
            negotiation: None,
            plain: None,
            reach: HistoryReach::Recent,
        };
        let exported = export_for_read(state, &reader, pull).await;
        exported.map_err(|error| error.kind).unwrap()
    }

    async fn commits(&self, dir: &str) -> usize {
        let count = ["rev-list", "--count", "origin/main"];
        self.ok(dir, None, &count).await.parse().unwrap()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clones_keep_their_history_and_work_while_a_large_file_outgrows_the_limit() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    bridge.train(0..=0, true).await;
    for dir in ["merged", "rebased", "stuck"] {
        bridge.clone_ok("private", Some(&owner), dir).await;
    }
    let first = bridge.draft("merged").await;
    bridge.draft("rebased").await;
    bridge.train(1..=5, true).await;
    bridge.clone_ok("private", Some(&owner), "during").await;
    let during = bridge.draft("during").await;
    bridge.train(6..=8, true).await;

    let state = &bridge.native.state;
    let slots = &state.runtime_budgets;
    let admitted = async |repo: &str| {
        let slot = slots.admit_long_history(repo);
        tokio::time::timeout(Duration::ZERO, slot).await.ok()?.ok()
    };
    let slow = bridge.pulled_since(&first).await;
    assert!(admitted(TEST_REPO_ID).await.is_none());
    let other = admitted("another repository").await;
    assert!(other.is_some() && admitted("a third").await.is_none());
    drop(slow);
    assert!(admitted(TEST_REPO_ID).await.is_some());
    drop(other);

    let main = bridge.remote_main("private", &owner).await;
    bridge.ok("merged", Some(&owner), &MERGE).await;
    bridge.ok("rebased", Some(&owner), &REBASE).await;
    bridge.ok("during", Some(&owner), &REBASE).await;
    for (dir, held) in [("merged", &first), ("rebased", &first), ("during", &during)] {
        bridge.assert_kept_up(dir, held, &main).await;
    }
    assert_eq!(bridge.commits("rebased").await, 9);
    let v0 = ["-c", "protocol.version=0", "clone", "--quiet"];
    let url = bridge.url("private");
    let clone = [&v0[..], &[&url, "old-git"]].concat();
    bridge.ok("", Some(&owner), &clone).await;
    bridge.ok("old-git", None, &["fsck", "--strict"]).await;

    for (view, dir) in [("private", "after"), ("public", "outside")] {
        bridge.clone_ok(view, Some(&owner), dir).await;
        assert_eq!(bridge.commits(dir).await, 5, "{dir}");
        bridge.ok(dir, None, &["fsck", "--full", "--strict"]).await;
        let every = ["cat-file", "--batch-all-objects", "--batch"];
        let objects = bridge.git(dir, None, &every).await.stdout;
        let hidden = String::from_utf8_lossy(&objects).contains("hidden");
        assert_eq!(hidden, view == "private");
    }
    let after = bridge.draft("after").await;
    bridge.train(9..=9, true).await;
    bridge.ok("after", Some(&owner), &REBASE).await;
    let main = bridge.remote_main("private", &owner).await;
    bridge.assert_kept_up("after", &after, &main).await;
    bridge.ok("after", None, &["rm", "--quiet", "model"]).await;
    bridge.commit("after", &[], "Delete the model").await;
    bridge
        .push_ok("after", &owner, "private", "HEAD:refs/heads/main")
        .await;

    bridge.train(10..=13, true).await;
    let pulled = bridge.git("stuck", Some(&owner), &["pull"]).await;
    assert!(!pulled.status.success(), "{}", text(&pulled));
    assert!(
        text(&pulled).contains("too far behind"),
        "{}",
        text(&pulled)
    );
    let clone = [&v0[..], &[&url, "refused"]].concat();
    let refused = bridge.git("", Some(&owner), &clone).await;
    assert!(text(&refused).contains("version=2"), "{}", text(&refused));
    let deep = ["fetch", "--depth=1000000", "origin"];
    bridge.ok("stuck", Some(&owner), &deep).await;
    let main = bridge.remote_main("private", &owner).await;
    let caught_up = ["rev-parse", "origin/main"];
    assert_eq!(bridge.ok("stuck", None, &caught_up).await, main);

    bridge.clone_ok("private", Some(&owner), "unread").await;
    let unread = bridge.draft("unread").await;
    bridge.train(14..=28, false).await;
    bridge.ok("unread", Some(&owner), &MERGE).await;
    let main = bridge.remote_main("private", &owner).await;
    bridge.assert_kept_up("unread", &unread, &main).await;

    let big = [30, 31, 32, 33, 34, 35].map(|seed| slabs::large(MODEL_BYTES, seed));
    let names = ["/a", "/b", "/c", "/d", "/e", "/f"];
    for (name, bytes) in names.iter().zip(&big) {
        let files = [(*name, &bytes[..])];
        bridge.native.push_files("private", &owner, &files).await;
    }
    bridge.clone_ok("private", Some(&owner), "batched").await;
    let overflow = slabs::large(4 * 1024 * 1024, 36);
    let files = [("/overflow", &overflow[..])];
    bridge.native.push_files("private", &owner, &files).await;
    let refused = bridge.clone("private", Some(&owner), "too-big").await;
    assert!(
        text(&refused).contains("too much to serve"),
        "{}",
        text(&refused)
    );
    let deletes = names
        .into_iter()
        .chain(["/overflow"])
        .map(|name| DeltaOp::Delete {
            path: ScopePath::parse(name).unwrap(),
        })
        .collect::<Vec<_>>();
    let native = &bridge.native;
    native.push("private", &owner, &deletes, Vec::new()).await;
    bridge.ok("unread", Some(&owner), &MERGE).await;
    bridge.clone_ok("private", Some(&owner), "reopened").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn request_branches_work_beside_a_main_that_outgrew_the_limit() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let native = &bridge.native;
    bridge.train(0..=0, true).await;
    native.start_request_id(&owner, "old", "private").await;
    for dir in ["work", "behind"] {
        bridge.clone_ok("private", Some(&owner), dir).await;
    }
    bridge.commit("work", &[("old", "one\n")], "One").await;
    bridge
        .push_ok("work", &owner, "private", "HEAD:refs/requests/old")
        .await;
    bridge.train(1..=8, true).await;

    bridge.commit("work", &[("old", "two\n")], "Two").await;
    let url = bridge.url("private");
    let push = ["push", "--quiet", &url, "+HEAD:refs/requests/old"];
    let refused = bridge.git("work", Some(&owner), &push).await;
    let told = text(&refused);
    assert!(told.contains("rebase onto refs/heads/main"), "{told}");
    bridge.ok("work", Some(&owner), &REBASE).await;
    bridge.ok("work", Some(&owner), &push).await;
    native.start_request_id(&owner, "new", "private").await;
    let branch = ["checkout", "--quiet", "-b", "new", "origin/main"];
    bridge.ok("work", None, &branch).await;
    bridge.commit("work", &[("new", "new\n")], "New").await;
    bridge
        .push_ok("work", &owner, "private", "HEAD:refs/requests/new")
        .await;

    let large = native.start_request_id(&owner, "large", "private").await;
    let draft = slabs::large(3 * MODEL_BYTES, 60);
    native
        .revise_files(("private", &owner), &large, &[("/draft", &draft)])
        .await;
    let crowded = native.start_request_id(&owner, "spill", "private").await;
    let draft = slabs::large(3 * MODEL_BYTES, 61);
    native
        .revise_files(("private", &owner), &crowded, &[("/draft", &draft)])
        .await;
    let listed = bridge.ok("", Some(&owner), &["ls-remote", &url]).await;
    assert!(listed.contains("refs/heads/main"), "{listed}");
    let shown = ["old", "new", "large", "spill"]
        .map(|name| listed.contains(&format!("refs/requests/{name}")));
    assert_eq!(shown, [true; 4], "{listed}");
    let refspecs = ["old", "new", "large"]
        .map(|name| format!("refs/requests/{name}:refs/remotes/scope/{name}"));
    let [first, second, third] = &refspecs;
    let fetch = ["fetch", "--quiet", &url, first, second, third];
    let refused = bridge.git("behind", Some(&owner), &fetch).await;
    assert!(text(&refused).contains("main first"), "{}", text(&refused));
    let main = ["fetch", "--quiet", "origin"];
    bridge.ok("behind", Some(&owner), &main).await;
    bridge.ok("behind", Some(&owner), &fetch).await;
    for (file, contents) in [("old:old", "two"), ("new:new", "new")] {
        let show = ["show", &format!("scope/{file}")];
        assert_eq!(bridge.ok("behind", None, &show).await, contents);
    }
}

enum Later {
    LargeVersions,
    ManyCommits,
}

async fn assert_moved_branch_shows_only_its_work(update: &[&str], later: Later) {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let native = &bridge.native;
    bridge.train(0..=0, true).await;
    let id = native.start_request_id(&owner, "moved", "private").await;
    bridge.clone_ok("private", Some(&owner), "work").await;
    let branch = ["checkout", "--quiet", "-b", "moved"];
    bridge.ok("work", None, &branch).await;
    bridge.commit("work", &[("mine", "one\n")], "Mine").await;
    let refspec = "+HEAD:refs/requests/moved";
    bridge.push_ok("work", &owner, "private", refspec).await;

    let theirs = [
        ("/theirs", b"theirs\n".as_slice()),
        ("/withdrawn", b"withdrawn\n"),
    ];
    native.push_files("private", &owner, &theirs).await;
    let fetch = ["fetch", "--quiet", "origin"];
    bridge.ok("work", Some(&owner), &fetch).await;
    let withdrawn = [DeltaOp::Delete {
        path: ScopePath::parse("/withdrawn").unwrap(),
    }];
    native.push("private", &owner, &withdrawn, Vec::new()).await;
    match later {
        Later::LargeVersions => bridge.train(1..=8, true).await,
        Later::ManyCommits => {
            for count in 0..135 {
                let count = format!("{count}\n");
                let files = [("/counter", count.as_bytes())];
                native.push_files("private", &owner, &files).await;
                bridge.remote_main("private", &owner).await;
            }
        }
    }

    bridge.ok("work", None, update).await;
    bridge.commit("work", &[("mine", "two\n")], "More").await;
    let push = ["push", "--quiet", &bridge.url("private"), refspec];
    let refused = bridge.git("work", Some(&owner), &push).await;
    let shown = requests::changed_paths(&native.changes(&owner, &id, "").await);
    assert_eq!(shown, ["mine"]);
    assert!(!refused.status.success());
    let told = text(&refused);
    assert!(told.contains("rebase onto refs/heads/main"), "{told}");

    bridge.ok("work", Some(&owner), &fetch).await;
    let rebase = ["rebase", "--quiet", "origin/main"];
    bridge.ok("work", None, &rebase).await;
    bridge.push_ok("work", &owner, "private", refspec).await;
    let shown = requests::changed_paths(&native.changes(&owner, &id, "").await);
    assert_eq!(shown, ["mine"]);
    assert_eq!(native.submit_and_merge(&id).await.0, StatusCode::OK);
    assert!(native.main_file("/withdrawn").await.is_none());
    assert!(native.main_file("/theirs").await.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_branch_rebased_onto_main_past_the_size_limit_never_takes_in_other_changes() {
    let rebase = ["rebase", "--quiet", "origin/main"];
    assert_moved_branch_shows_only_its_work(&rebase, Later::LargeVersions).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_branch_that_merged_main_past_the_size_limit_never_takes_in_other_changes() {
    let merge = ["merge", "--quiet", "--no-edit", "origin/main"];
    assert_moved_branch_shows_only_its_work(&merge, Later::LargeVersions).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_branch_rebased_onto_main_many_commits_back_never_takes_in_other_changes() {
    let rebase = ["rebase", "--quiet", "origin/main"];
    assert_moved_branch_shows_only_its_work(&rebase, Later::ManyCommits).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_large_draft_beside_a_main_under_the_limit_changes_nobody_elses_window() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let native = &bridge.native;
    bridge.train(0..=0, true).await;
    bridge.clone_ok("private", Some(&owner), "mate").await;
    bridge.train(1..=2, true).await;
    let tiny = native.start_request_id(&owner, "tiny", "private").await;
    let files = [("/tiny", b"tiny".as_slice())];
    native
        .revise_files(("private", &owner), &tiny, &files)
        .await;
    let large = native.start_request_id(&owner, "large", "private").await;
    bridge.clone_ok("private", Some(&owner), "work").await;
    let draft = slabs::large(3 * MODEL_BYTES, 60);
    std::fs::write(bridge.dir("work").join("draft"), &draft).unwrap();
    bridge.commit("work", &[], "Draft").await;
    let refspec = "+HEAD:refs/requests/large";
    bridge.push_ok("work", &owner, "private", refspec).await;
    let theirs = [("/theirs", b"theirs\n".as_slice())];
    native.push_files("private", &owner, &theirs).await;
    let fetch = ["fetch", "--quiet", "origin"];
    bridge.ok("work", Some(&owner), &fetch).await;
    let later = [("/later", b"later\n".as_slice())];
    native.push_files("private", &owner, &later).await;
    bridge.remote_main("private", &owner).await;

    let rebase = ["rebase", "--quiet", "origin/main"];
    bridge.ok("work", None, &rebase).await;
    bridge.commit("work", &[("mine", "mine\n")], "More").await;
    let push = ["push", "--quiet", &bridge.url("private"), refspec];
    bridge.git("work", Some(&owner), &push).await;
    let shown = requests::changed_paths(&native.changes(&owner, &large, "").await);
    assert!(!shown.contains(&"theirs".to_string()), "{shown:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fetching_every_request_branch_includes_a_draft_that_only_just_outgrows_the_limit() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let native = &bridge.native;
    bridge.train(0..=0, true).await;
    bridge.clone_ok("private", Some(&owner), "mate").await;
    bridge.train(1..=2, true).await;
    let draft = slabs::large(3 * MODEL_BYTES, 60);
    for (name, file) in [("tiny", b"tiny".as_slice()), ("large", &draft)] {
        let id = native.start_request_id(&owner, name, "private").await;
        let files = [("/draft", file)];
        native.revise_files(("private", &owner), &id, &files).await;
    }
    let later = [("/later", b"later\n".as_slice())];
    native.push_files("private", &owner, &later).await;
    let main = "+refs/heads/*:refs/remotes/origin/*";
    let every = "+refs/requests/*:refs/remotes/scope/*";
    let fetch = ["fetch", "--quiet", "origin", main, every];
    bridge.ok("mate", Some(&owner), &fetch).await;
    let show = ["show", "scope/tiny:draft"];
    assert_eq!(bridge.ok("mate", None, &show).await, "tiny");
    let sent = ["show", "scope/large:draft"];
    assert!(bridge.git("mate", None, &sent).await.stdout == draft);
    let main = bridge.remote_main("private", &owner).await;
    let caught_up = ["rev-parse", "origin/main"];
    assert_eq!(bridge.ok("mate", None, &caught_up).await, main);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn saved_request_commits_keep_their_parent_when_a_restart_meets_a_shortened_history() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let native = &bridge.native;
    let mine = ("private", owner.as_str());
    bridge.train(0..=0, true).await;
    let mut bases = BTreeMap::new();
    let early = native.start_request_id(&owner, "early", "private").await;
    let edit: [(&str, &[u8]); 1] = [("/early", b"one\n")];
    native.revise_files(mine, &early, &edit).await;
    let child = bridge.start_stacked_on(&early, "child").await;
    let edit: [(&str, &[u8]); 1] = [("/child", b"child\n")];
    native.revise_files(mine, &child, &edit).await;
    bases.insert("early", bridge.remote_main("private", &owner).await);
    bridge.clone_ok("private", Some(&owner), "mate").await;
    bridge.listed(Some(&owner), "private").await;

    let mut last = String::new();
    for (round, versions) in [1..=8, 9..=10, 11..=14].into_iter().enumerate() {
        bridge.train(versions, true).await;
        let name = ["mid", "late", "newest"][round];
        native.start_request_id(&owner, name, "private").await;
        bridge.clone_ok("private", Some(&owner), name).await;
        bridge.commit(name, &[(name, "mine\n")], "Mine").await;
        let refspec = format!("HEAD:refs/requests/{name}");
        bridge.push_ok(name, &owner, "private", &refspec).await;
        let main = bridge.remote_main("private", &owner).await;
        bases.insert(name, main);
        let built = bridge.listed(Some(&owner), "private").await;
        for line in last.lines().filter(|line| line.contains("refs/requests/")) {
            assert!(built.contains(line), "{line} moved in {built}");
        }

        let after = ViewRepo::serve(Native::of(restarted(bridge.state()))).await;
        assert_eq!(after.listed(Some(&owner), "private").await, built);
        assert_eq!(bridge.rebuilt(Some(&owner), "private").await, built);
        after.clone_ok("private", Some(&owner), "fresh").await;
        assert!(after.commits("fresh").await < [9, 11, 15][round]);
        let url = after.url("private");
        let every = "+refs/requests/*:refs/remotes/scope/*";
        let fetch = ["fetch", "--quiet", "--update-shallow", &url, every];
        after.ok("fresh", Some(&owner), &fetch).await;
        let own = bases.keys().copied().chain(["child"]);
        for name in own {
            let tip = after
                .ok("fresh", None, &["rev-parse", &format!("scope/{name}")])
                .await;
            assert_eq!(tip, request_oid(&built, name), "{name}");
            let parent = after
                .ok("fresh", None, &["rev-parse", &format!("scope/{name}^")])
                .await;
            let base = bases.get(name).cloned();
            assert_eq!(
                parent,
                base.unwrap_or_else(|| request_oid(&built, "early")),
                "{name}"
            );
            let changed = [
                "diff",
                "--name-only",
                &format!("scope/{name}^"),
                &format!("scope/{name}"),
            ];
            assert_eq!(after.ok("fresh", None, &changed).await, name);
        }
        last = built;
    }

    let old = request_oid(&last, "early");
    let edit: [(&str, &[u8]); 1] = [("/early", b"two\n")];
    native.revise_files(mine, &early, &edit).await;
    let after = ViewRepo::serve(Native::of(restarted(bridge.state()))).await;
    after.clone_ok("private", Some(&owner), "work").await;
    let url = after.url("private");
    after
        .ok("work", Some(&owner), &["fetch", "--quiet", &url, &old])
        .await;
    let kept = after
        .ok("work", None, &["rev-parse", "FETCH_HEAD", "FETCH_HEAD^"])
        .await;
    assert_eq!(kept, format!("{old}\n{}", bases["early"]));
    let shown = after.ok("work", None, &["show", "FETCH_HEAD:early"]).await;
    assert_eq!(shown, "one");

    let after = ViewRepo::serve(Native::of(restarted(bridge.state()))).await;
    after.clone_ok("private", Some(&owner), "push").await;
    after.commit("push", &[("newest", "two\n")], "Two").await;
    after
        .push_ok("push", &owner, "private", "+HEAD:refs/requests/newest")
        .await;
    let listed = after.listed(Some(&owner), "private").await;
    assert_eq!(listed, bridge.rebuilt(Some(&owner), "private").await);
    let caught_up = ["pull", "--quiet"];
    let behind = bridge.git("mate", Some(&owner), &caught_up).await;
    assert!(
        text(&behind).contains("too far behind"),
        "{}",
        text(&behind)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn drafts_that_only_fit_apart_are_all_listed_and_fetched_or_plainly_refused() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let native = &bridge.native;
    bridge.train(0..=2, true).await;
    let draft = async |name: &str, seed: u8| {
        let id = native.start_request_id(&owner, name, "private").await;
        let bytes = slabs::large(1300 * 1024, seed);
        let files = [("/draft", &bytes[..])];
        native.revise_files(("private", &owner), &id, &files).await;
        id
    };
    let first = draft("first", 60).await;
    draft("second", 61).await;
    let child = bridge.start_stacked_on(&first, "child").await;
    let files = [("/child", b"child".as_slice())];
    native
        .revise_files(("private", &owner), &child, &files)
        .await;

    let every = "+refs/requests/*:refs/remotes/scope/*";
    let after = ViewRepo::serve(Native::of(restarted(bridge.state()))).await;
    for server in [&bridge, &after] {
        let url = server.url("private");
        server.clone_ok("private", Some(&owner), "mate").await;
        let fetch = ["fetch", "--quiet", &url, every];
        server.ok("mate", Some(&owner), &fetch).await;
        server
            .ok("mate", None, &["fsck", "--full", "--strict"])
            .await;
        for (name, seed) in [("first", 60), ("second", 61), ("child", 60)] {
            let show = ["show", &format!("scope/{name}:draft")];
            let sent = server.git("mate", None, &show).await.stdout;
            assert!(sent == slabs::large(1300 * 1024, seed), "{name}");
        }
    }

    let budgets = &bridge.native.state.runtime_budgets;
    let busy = budgets.admit_long_history(TEST_REPO_ID).await.ok().unwrap();
    bridge.clone_ok("private", Some(&owner), "waiting").await;
    let url = bridge.url("private");
    let fetch = ["fetch", "--quiet", &url, every];
    let refused = bridge.git("waiting", Some(&owner), &fetch).await;
    assert!(text(&refused).contains("retry later"), "{}", text(&refused));
    let one = ["fetch", "--quiet", &url, "refs/requests/second"];
    bridge.ok("waiting", Some(&owner), &one).await;
    drop(busy);
    bridge.ok("waiting", Some(&owner), &fetch).await;

    for (name, seed) in [("third", 62), ("fourth", 63), ("fifth", 64)] {
        draft(name, seed).await;
    }
    let names = ["first", "second", "child", "third", "fourth", "fifth"];
    let listed = bridge.listed(Some(&owner), "private").await;
    for name in names {
        assert!(
            listed.contains(&format!("refs/requests/{name}")),
            "{listed}"
        );
    }
    bridge.clone_ok("private", Some(&owner), "late").await;
    let refused = bridge
        .git("late", Some(&owner), &["fetch", &url, every])
        .await;
    assert!(!refused.status.success(), "{}", text(&refused));
    let told = text(&refused);
    assert!(told.contains("one request at a time"), "{told}");
    for name in names {
        let one = format!("+refs/requests/{name}:refs/remotes/scope/{name}");
        bridge
            .ok("late", Some(&owner), &["fetch", "--quiet", &url, &one])
            .await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stacks_that_crowd_each_other_out_are_all_listed_by_every_reader_at_once() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let native = &bridge.native;
    bridge.train(0..=2, true).await;
    let mut names = Vec::new();
    for (stack, seed) in [("one", 60), ("two", 70)] {
        let (parent, child) = (format!("{stack}-parent"), format!("{stack}-child"));
        let below = native.start_request_id(&owner, &parent, "private").await;
        let bytes = slabs::large(700 * 1024, seed);
        let files = [(&*format!("/{parent}"), &bytes[..])];
        native
            .revise_files(("private", &owner), &below, &files)
            .await;
        let above = bridge.start_stacked_on(&below, &child).await;
        let bytes = slabs::large(900 * 1024, seed + 1);
        let files = [(&*format!("/{child}"), &bytes[..])];
        native
            .revise_files(("private", &owner), &above, &files)
            .await;
        names.extend([parent, child]);
    }
    let list = || bridge.listed(Some(&owner), "private");
    let (first, second, third) = tokio::join!(list(), list(), list());
    for listed in [&first, &second, &third] {
        for name in &names {
            assert!(
                listed.contains(&format!("refs/requests/{name}")),
                "{listed}"
            );
        }
        assert_eq!(listed, &first);
    }
    bridge.clone_ok("private", Some(&owner), "mate").await;
    bridge.fetch_requests("mate", Some(&owner), "private").await;
    for name in &names {
        let parent = format!("scope/{name}^");
        let changed = ["diff", "--name-only", &parent, &format!("scope/{name}")];
        assert_eq!(&bridge.ok("mate", None, &changed).await, name);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_draft_beside_a_main_close_to_the_limit_is_listed_fetched_and_updated() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let native = &bridge.native;
    let main = [50, 51, 52].map(|seed| slabs::large(1200 * 1024, seed));
    let files = [("/a", &main[0][..]), ("/b", &main[1]), ("/c", &main[2])];
    native.push_files("private", &owner, &files).await;
    native.start_request_id(&owner, "draft", "private").await;
    bridge.clone_ok("private", Some(&owner), "work").await;
    bridge.clone_ok("private", Some(&owner), "mate").await;
    let refspec = "+HEAD:refs/requests/draft";
    for seed in [60, 61, 62] {
        let draft = slabs::large(900 * 1024, seed);
        std::fs::write(bridge.dir("work").join("draft"), &draft).unwrap();
        bridge.commit("work", &[], "Draft").await;
        bridge.push_ok("work", &owner, "private", refspec).await;
        let after = ViewRepo::serve(Native::of(restarted(bridge.state()))).await;
        for server in [&bridge, &after] {
            let listed = server.listed(Some(&owner), "private").await;
            let url = server.url("private");
            let every = "+refs/requests/*:refs/remotes/scope/*";
            let fetch = ["fetch", "--quiet", &url, every];
            bridge.ok("mate", Some(&owner), &fetch).await;
            let fetched = bridge.ok("mate", None, &["rev-parse", "scope/draft"]).await;
            assert_eq!(fetched, request_oid(&listed, "draft"));
            let show = ["show", "scope/draft:draft"];
            assert!(bridge.git("mate", None, &show).await.stdout == draft);
        }
    }
}
