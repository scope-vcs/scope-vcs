use super::*;
use crate::vcs::{BlobPacks, SlabReads, TipIndex};
use scope_domain::git_commit::{CommitText, pushed_message};
use sha1::{Digest, Sha1};

impl ViewRepo {
    async fn listed(&self, bearer: Option<&str>, view: &str) -> String {
        let url = self.url(view);
        self.ok("", bearer, &["ls-remote", &url]).await
    }

    async fn rebuilt(&self, bearer: Option<&str>, view: &str) -> String {
        let mut state = self.state().clone();
        state.request_tips = Arc::new(TipIndex::default());
        ViewRepo::serve(Native::of(state))
            .await
            .listed(bearer, view)
            .await
    }

    async fn assert_listing_matches_a_rebuild(&self, bearer: Option<&str>, view: &str) -> String {
        let listed = self.listed(bearer, view).await;
        assert_eq!(listed, self.rebuilt(bearer, view).await);
        listed
    }
}

fn without_contents(state: &AppState) -> AppState {
    let mut state = state.clone();
    state.object_backend = Arc::new(scope_storage::MemoryBackend::default());
    state.slab_reads = Arc::new(SlabReads::new(false));
    state.blob_packs = Arc::new(BlobPacks::new(u64::MAX));
    state
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remembered_request_commits_match_a_full_rebuild_and_need_no_file_contents() {
    let bridge = ViewRepo::serve(native().await).await;
    let (owner, member) = (owner(), member());
    bridge.native.seed_main().await;
    let native = &bridge.native;
    let asset = slabs::large(300 * 1024, 5);
    native
        .push_files("private", &owner, &[("/asset", &asset)])
        .await;
    let parent = native.start_request_id(&owner, "parent", "private").await;
    native
        .revise_files(("private", &owner), &parent, &[("/parent", b"one\n")])
        .await;
    let child = bridge.start_stacked_on(&parent, "child").await;
    native
        .revise_files(("private", &owner), &child, &[("/child", b"child\n")])
        .await;
    let other = native.start_request_id(&member, "other", "public").await;
    native
        .revise_files(("public", &member), &other, &[("/other", b"draft\n")])
        .await;

    let first = bridge
        .assert_listing_matches_a_rebuild(Some(&owner), "private")
        .await;
    assert_eq!(first.matches("refs/requests/").count(), 2, "{first}");
    let oid = |listed: &str, name: &str| {
        let line = listed.lines().find(|line| line.ends_with(name)).unwrap();
        line.split_whitespace().next().unwrap().to_string()
    };
    bridge.clone_ok("private", Some(&owner), "reader").await;
    bridge
        .fetch_requests("reader", Some(&owner), "private")
        .await;
    assert_eq!(
        bridge
            .ok("reader", None, &["rev-parse", "scope/child^"])
            .await,
        oid(&first, "refs/requests/parent")
    );
    assert!(!first.contains("refs/requests/other"), "{first}");
    let drafts = bridge
        .assert_listing_matches_a_rebuild(Some(&member), "public")
        .await;
    assert!(drafts.contains("refs/requests/other"), "{drafts}");
    let outside = bridge.listed(None, "public").await;
    assert!(!outside.contains("refs/requests/"), "{outside}");

    let bare = ViewRepo::serve(Native::of(without_contents(bridge.state()))).await;
    assert_eq!(bare.listed(Some(&owner), "private").await, first);

    native
        .revise_files(("private", &owner), &parent, &[("/parent", b"two\n")])
        .await;
    let revised = bridge
        .assert_listing_matches_a_rebuild(Some(&owner), "private")
        .await;
    assert_ne!(revised, first);
    native
        .push_files("private", &owner, &[("/later", b"main moved\n")])
        .await;
    bridge
        .assert_listing_matches_a_rebuild(Some(&owner), "private")
        .await;
    native
        .sql("UPDATE scope_users SET handle = 'renamed' WHERE handle = 'owner'")
        .await;
    let renamed = bridge
        .assert_listing_matches_a_rebuild(Some(&owner), "private")
        .await;
    assert_ne!(renamed, revised);
    native
        .set_rules(&[("/secret/**", "private"), ("/asset", "private")])
        .await;
    bridge
        .assert_listing_matches_a_rebuild(Some(&owner), "private")
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fetches_and_pushes_leave_unwanted_requests_unread() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    bridge.native.seed_main().await;
    let native = &bridge.native;
    let wanted = native.start_request_id(&owner, "wanted", "private").await;
    native
        .revise_files(("private", &owner), &wanted, &[("/wanted", b"wanted\n")])
        .await;
    let unread = native.start_request_id(&owner, "unread", "private").await;
    let large = slabs::large(300 * 1024, 7);
    native
        .revise_files(("private", &owner), &unread, &[("/unread", &large)])
        .await;
    bridge.listed(Some(&owner), "private").await;

    let bare = ViewRepo::serve(Native::of(without_contents(bridge.state()))).await;
    bare.clone_ok("private", Some(&owner), "work").await;
    let url = bare.url("private");
    let refspec = "refs/requests/wanted:refs/remotes/scope/wanted";
    bare.ok("work", Some(&owner), &["fetch", "--quiet", &url, refspec])
        .await;
    assert_eq!(
        bare.ok("work", None, &["show", "scope/wanted:wanted"])
            .await,
        "wanted"
    );
    bare.ok("work", None, &["checkout", "--quiet", "scope/wanted"])
        .await;
    bare.commit("work", &[("wanted", "again\n")], "Again").await;
    bare.push_ok("work", &owner, "private", "HEAD:refs/requests/wanted")
        .await;
    let unread_ref = "refs/requests/unread:refs/remotes/scope/unread";
    let failed = bare
        .git("work", Some(&owner), &["fetch", &url, unread_ref])
        .await;
    assert!(!failed.status.success(), "{}", text(&failed));
    bridge
        .ok(
            "",
            None,
            &[
                "clone",
                "--quiet",
                "--no-hardlinks",
                bare.dir("work").to_str().unwrap(),
                "copy",
            ],
        )
        .await;
    bridge
        .ok(
            "copy",
            Some(&owner),
            &["fetch", "--quiet", &bridge.url("private"), unread_ref],
        )
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn requests_sharing_contents_load_them_once_and_survive_a_failed_load() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    bridge.native.seed_main().await;
    let native = &bridge.native;
    let shared = slabs::large(300 * 1024, 3);
    for name in ["first", "second"] {
        let id = native.start_request_id(&owner, name, "private").await;
        native
            .revise_files(("private", &owner), &id, &[("/shared", &shared)])
            .await;
    }
    let small = native.start_request_id(&owner, "small", "private").await;
    native
        .revise_files(("private", &owner), &small, &[("/small", b"small\n")])
        .await;

    let bare = ViewRepo::serve(Native::of(without_contents(bridge.state()))).await;
    let partial = bare.listed(Some(&owner), "private").await;
    assert!(partial.contains("refs/heads/main"), "{partial}");
    assert!(partial.contains("refs/requests/small"), "{partial}");
    assert!(!partial.contains("refs/requests/first"), "{partial}");
    assert!(!partial.contains("refs/requests/second"), "{partial}");

    bridge.clone_ok("private", Some(&owner), "all").await;
    bridge.fetch_requests("all", Some(&owner), "private").await;
    for name in ["scope/first:shared", "scope/second:shared"] {
        let size = bridge.ok("all", None, &["cat-file", "-s", name]).await;
        assert_eq!(size, shared.len().to_string());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_listed_revision_stays_fetchable_after_a_newer_push_only_for_its_readers() {
    let bridge = ViewRepo::serve(native().await).await;
    let (owner, member) = (owner(), member());
    bridge.native.seed_main().await;
    let native = &bridge.native;
    let request = native.start_request_id(&owner, "busy", "private").await;
    native
        .revise_files(("private", &owner), &request, &[("/busy", b"one\n")])
        .await;
    let listed = bridge.listed(Some(&owner), "private").await;
    let first = listed
        .lines()
        .find(|line| line.ends_with("refs/requests/busy"))
        .and_then(|line| line.split_whitespace().next())
        .unwrap()
        .to_string();
    native
        .revise_files(("private", &owner), &request, &[("/busy", b"two\n")])
        .await;
    assert!(
        !bridge
            .listed(Some(&owner), "private")
            .await
            .contains(&first)
    );

    bridge.clone_ok("private", Some(&owner), "reader").await;
    let private = bridge.url("private");
    bridge
        .ok(
            "reader",
            Some(&owner),
            &["fetch", "--quiet", &private, &first],
        )
        .await;
    let shown = bridge
        .ok("reader", None, &["show", "FETCH_HEAD:busy"])
        .await;
    assert_eq!(shown, "one");

    bridge.clone_ok("public", Some(&member), "outside").await;
    let public = bridge.url("public");
    let refused = bridge
        .git("outside", Some(&member), &["fetch", &public, &first])
        .await;
    assert!(!refused.status.success(), "{}", text(&refused));
    native.submit(&owner, &request).await;
    native.close(&request).await;
    bridge.clone_ok("private", Some(&owner), "late").await;
    let closed = bridge
        .git("late", Some(&owner), &["fetch", &private, &first])
        .await;
    assert!(!closed.status.success(), "{}", text(&closed));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fetching_requests_works_beside_a_branch_from_before_a_visibility_change() {
    let bridge = ViewRepo::serve(native_with(RepoLifecycleState::AwaitingFirstPush).await).await;
    let (native, owner) = (&bridge.native, owner());
    let init = ["init", "--quiet", "-b", "main", "seed"];
    bridge.ok("", None, &init).await;
    let files = [("README.md", "one\n"), ("guide.md", "one\n")];
    bridge.commit("seed", &files, "First").await;
    let main = "HEAD:refs/heads/main";
    bridge.push_ok("seed", &owner, "private", main).await;
    bridge.clone_ok("private", Some(&owner), "reader").await;

    for (round, hidden) in ["/README.md", "/guide.md"].into_iter().enumerate() {
        let notes = format!("round {round}\n");
        let notes = [("/notes.md", notes.as_bytes())];
        native.push_files("private", &owner, &notes).await;
        let work = format!("work-{round}");
        bridge.clone_ok("private", Some(&owner), &work).await;
        if round > 0 {
            bridge.ok("reader", Some(&owner), &["fetch"]).await;
        }
        set_test_file_zones(&native.state, &[(hidden, "private")]).await;
        if round == 0 {
            let deep = ["fetch", "--depth=1000000", "origin"];
            bridge.ok("reader", Some(&owner), &deep).await;
        }
        for name in ["first", "second"] {
            let name = format!("{name}-{round}");
            native.start_request_id(&owner, &name, "private").await;
            let checkout = ["checkout", "--quiet", "-B", &name, "origin/main"];
            bridge.ok(&work, None, &checkout).await;
            let files = [(name.as_str(), "request\n")];
            bridge.commit(&work, &files, &name).await;
            let request = format!("HEAD:refs/requests/{name}");
            bridge.push_ok(&work, &owner, "private", &request).await;
            bridge
                .fetch_requests("reader", Some(&owner), "private")
                .await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pushed_requests_are_listed_without_rebuilding_them() {
    let bridge = ViewRepo::serve(native().await).await;
    let bearer = owner();
    bridge.native.seed_main().await;
    let native = &bridge.native;
    let parent = native.start_request_id(&bearer, "parent", "private").await;
    bridge.clone_ok("private", Some(&bearer), "work").await;
    let push = |refspec: &'static str| bridge.push_ok("work", &bearer, "private", refspec);
    let large = "a line that is long enough to be stored outside the database\n".repeat(6000);

    bridge
        .commit("work", &[("large.txt", &large)], "Parent")
        .await;
    push("HEAD:refs/requests/parent").await;
    let child = bridge.start_stacked_on(&parent, "child").await;
    bridge
        .fetch_requests("work", Some(&bearer), "private")
        .await;
    bridge
        .ok(
            "work",
            None,
            &["checkout", "--quiet", "-b", "child", "scope/parent"],
        )
        .await;
    let changed = large.replace("long", "short");
    bridge
        .commit("work", &[("child.txt", &changed)], "Child\n\nWith a body")
        .await;
    bridge
        .ok("work", None, &["mv", "large.txt", "moved.txt"])
        .await;
    bridge
        .ok("work", None, &["update-index", "--chmod=+x", "child.txt"])
        .await;
    bridge
        .ok("work", None, &["commit", "--quiet", "-m", "Move and chmod"])
        .await;
    push("HEAD:refs/requests/child").await;

    let bare = ViewRepo::serve(Native::of(without_contents(bridge.state()))).await;
    let listed = bare.listed(Some(&bearer), "private").await;
    assert_eq!(listed, bridge.rebuilt(Some(&bearer), "private").await);
    assert_eq!(listed.matches("refs/requests/").count(), 2, "{listed}");
    assert_eq!(bridge.changed(&child).await.len(), 3);

    for (id, pushed, base) in [
        (&parent, "main", "origin/main"),
        (&child, "child", "scope/parent"),
    ] {
        let read = async |args: &[&str]| bridge.ok("work", None, args).await;
        let uri = requests::request_uri(id, "");
        let detail = native.json_ok("GET", &uri, &bearer, None).await;
        let message = read(&["show", "--no-patch", "--format=%B", pushed]).await;
        let commit = CommitText::new(
            detail["author"]["handle"].as_str().unwrap(),
            detail["request"]["change"]["pushed_at_unix"]
                .as_i64()
                .unwrap(),
            pushed_message(&message),
        );
        let base = read(&["merge-base", base, pushed]).await;
        let tree = read(&["rev-parse", &format!("{pushed}^{{tree}}")]).await;
        let object = commit.object(&base, &tree);
        let object = format!("commit {}\0{object}", object.len());
        let rebuilt = hex::encode(Sha1::digest(object));
        assert!(listed.contains(&rebuilt), "{rebuilt} is not in {listed}");
    }
}
