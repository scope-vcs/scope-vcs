use super::*;
use crate::vcs::{BlobPacks, SlabReads, TipIndex};
use scope_domain::git_commit::{CommitText, pushed_message};
use sha1::{Digest, Sha1};

impl ViewRepo {
    pub(super) async fn listed(&self, bearer: Option<&str>, view: &str) -> String {
        let url = self.url(view);
        self.ok("", bearer, &["ls-remote", &url]).await
    }

    pub(super) async fn rebuilt(&self, bearer: Option<&str>, view: &str) -> String {
        let forget = format!("DELETE FROM scope_vcs_request_git_tips WHERE view_id = '{view}'");
        self.native.sql(&forget).await;
        ViewRepo::serve(Native::of(restarted(self.state())))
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

pub(super) fn restarted(state: &AppState) -> AppState {
    let mut state = state.clone();
    state.request_tips = Arc::new(TipIndex::default());
    state.main_trees = Arc::default();
    state.slab_reads = Arc::new(SlabReads::new(false));
    state.blob_packs = Arc::new(BlobPacks::new(u64::MAX));
    state
}

pub(super) fn restarted_without_contents(state: &AppState) -> AppState {
    let mut state = restarted(state);
    state.object_backend = Arc::new(scope_storage::MemoryBackend::default());
    state
}

pub(super) fn request_oid(listed: &str, name: &str) -> String {
    let git_ref = format!("refs/requests/{name}");
    let line = listed.lines().find(|line| line.ends_with(&git_ref));
    let oid = line.and_then(|line| line.split_whitespace().next());
    oid.unwrap_or_else(|| panic!("{git_ref} is missing from {listed}"))
        .to_string()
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
    bridge.clone_ok("private", Some(&owner), "reader").await;
    bridge
        .fetch_requests("reader", Some(&owner), "private")
        .await;
    assert_eq!(
        bridge
            .ok("reader", None, &["rev-parse", "scope/child^"])
            .await,
        request_oid(&first, "parent")
    );
    assert!(!first.contains("refs/requests/other"), "{first}");
    let drafts = bridge
        .assert_listing_matches_a_rebuild(Some(&member), "public")
        .await;
    assert!(drafts.contains("refs/requests/other"), "{drafts}");
    let outside = bridge.listed(None, "public").await;
    assert!(!outside.contains("refs/requests/"), "{outside}");

    let bare = ViewRepo::serve(Native::of(restarted_without_contents(bridge.state()))).await;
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

    let bare = ViewRepo::serve(Native::of(restarted_without_contents(bridge.state()))).await;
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

    let bare = ViewRepo::serve(Native::of(restarted_without_contents(bridge.state()))).await;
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
    let first = request_oid(&listed, "busy");
    native
        .revise_files(("private", &owner), &request, &[("/busy", b"two\n")])
        .await;
    assert!(
        !bridge
            .listed(Some(&owner), "private")
            .await
            .contains(&first)
    );

    let private = bridge.url("private");
    let after_restart = ViewRepo::serve(Native::of(restarted(bridge.state()))).await;
    for server in [&bridge, &after_restart] {
        server.clone_ok("private", Some(&owner), "reader").await;
        let url = server.url("private");
        server
            .ok("reader", Some(&owner), &["fetch", "--quiet", &url, &first])
            .await;
        let shown = server
            .ok("reader", None, &["show", "FETCH_HEAD:busy"])
            .await;
        assert_eq!(shown, "one");
    }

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

    let bare = ViewRepo::serve(Native::of(restarted_without_contents(bridge.state()))).await;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_commit_saved_under_an_older_visibility_policy_is_never_listed() {
    let bridge = ViewRepo::serve(native().await).await;
    let (owner, member) = (owner(), member());
    bridge.native.seed_main().await;
    let native = &bridge.native;
    let hidden: [(&str, &[u8]); 1] = [("/hidden", b"hidden\n")];
    native.push_files("private", &owner, &hidden).await;
    let draft = native.start_request_id(&member, "draft", "public").await;
    native
        .revise_files(("public", &member), &draft, &[("/draft", b"draft\n")])
        .await;
    let before = bridge.listed(Some(&member), "public").await;
    native
        .sql("CREATE TABLE late_tips AS SELECT * FROM scope_vcs_request_git_tips")
        .await;

    native
        .set_rules(&[("/secret/**", "private"), ("/hidden", "private")])
        .await;
    let saved_late_by_a_server_with_the_old_policy =
        "INSERT INTO scope_vcs_request_git_tips SELECT * FROM late_tips ON CONFLICT DO NOTHING";
    native.sql(saved_late_by_a_server_with_the_old_policy).await;
    let after_restart = ViewRepo::serve(Native::of(restarted(bridge.state()))).await;
    let after = after_restart.listed(Some(&member), "public").await;
    let old = request_oid(&before, "draft");
    assert_ne!(old, request_oid(&after, "draft"));
    after_restart
        .clone_ok("public", Some(&member), "outside")
        .await;
    let url = after_restart.url("public");
    let refused = bridge
        .git("outside", Some(&member), &["fetch", &url, &old])
        .await;
    assert!(!refused.status.success(), "{}", text(&refused));
    assert_eq!(after, bridge.rebuilt(Some(&member), "public").await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_saved_commit_that_cannot_be_built_is_replaced_after_one_failed_fetch() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    bridge.native.seed_main().await;
    let native = &bridge.native;
    let request = native.start_request_id(&owner, "stale", "private").await;
    native
        .revise_files(("private", &owner), &request, &[("/stale", b"stale\n")])
        .await;
    let right = bridge.listed(Some(&owner), "private").await;
    bridge.clone_ok("private", Some(&owner), "reader").await;
    bridge
        .fetch_requests("reader", Some(&owner), "private")
        .await;
    let git = |args: &'static [&'static str]| bridge.ok("reader", None, args);
    let main_tree = git(&["rev-parse", "origin/main^{tree}"]).await;
    let object = git(&["cat-file", "commit", "scope/stale"]).await;
    let (_, rest) = object.split_once('\n').unwrap();
    let wrong = format!("tree {main_tree}\n{rest}\n");
    tokio::fs::write(bridge.dir("wrong"), wrong).await.unwrap();
    let wrong = bridge.dir("wrong");
    let wrong = ["hash-object", "-t", "commit", wrong.to_str().unwrap()];
    let wrong = bridge.ok("reader", None, &wrong).await;
    native
        .sql(&format!(
            "UPDATE scope_vcs_request_git_tips SET tree_oid = '{main_tree}', git_oid = '{wrong}'"
        ))
        .await;

    let after_restart = ViewRepo::serve(Native::of(restarted(bridge.state()))).await;
    let listed = after_restart.listed(Some(&owner), "private").await;
    assert_eq!(request_oid(&listed, "stale"), wrong);
    let url = after_restart.url("private");
    let fetch = ["fetch", &url, "refs/requests/stale"];
    let failed = bridge.git("reader", Some(&owner), &fetch).await;
    assert!(!failed.status.success(), "{}", text(&failed));
    assert_eq!(after_restart.listed(Some(&owner), "private").await, right);
    bridge.ok("reader", Some(&owner), &fetch).await;
}

impl ViewRepo {
    async fn keep_every_saved_commit(&self) {
        self.native
            .sql(
                "CREATE TABLE IF NOT EXISTS every_saved_commit
                     AS TABLE scope_vcs_request_git_tips WITH NO DATA;
                 INSERT INTO every_saved_commit
                     SELECT * FROM scope_vcs_request_git_tips EXCEPT SELECT * FROM every_saved_commit",
            )
            .await;
    }

    async fn mislisted_after(&self, event: &str) -> Vec<String> {
        let mut wrong = Vec::new();
        for (bearer, view) in [(owner(), "private"), (member(), "public")] {
            self.keep_every_saved_commit().await;
            let _ = self.listed(Some(&bearer), view).await;
            self.keep_every_saved_commit().await;
            let put_every_commit_ever_saved_back =
                "INSERT INTO scope_vcs_request_git_tips SELECT * FROM every_saved_commit
                 ON CONFLICT DO NOTHING";
            self.native.sql(put_every_commit_ever_saved_back).await;
            let restarted = ViewRepo::serve(Native::of(restarted(self.state()))).await;
            let listed = restarted.listed(Some(&bearer), view).await;
            let dir = format!("{view}-{}", event.replace(' ', "-"));
            restarted.clone_ok(view, Some(&bearer), &dir).await;
            let url = restarted.url(view);
            let every = "+refs/requests/*:refs/remotes/scope/*";
            let fetched = restarted
                .git(&dir, Some(&bearer), &["fetch", "--quiet", &url, every])
                .await;
            if !fetched.status.success() {
                wrong.push(format!("{event}/{view}: unfetchable {}", text(&fetched)));
            }
            let rebuilt = self.rebuilt(Some(&bearer), view).await;
            if listed != rebuilt {
                wrong.push(format!("{event}/{view}: {listed}\nnot {rebuilt}"));
            }
            eprintln!(
                "{event}/{view}: {} requests, {} wrong",
                rebuilt.matches("refs/requests/").count(),
                wrong.len()
            );
        }
        wrong
    }
}

const SHOWN: &[(&str, &str)] = &[("/secret/**", "private")];
const HIDDEN: &[(&str, &str)] = &[("/secret/**", "private"), ("/moving", "private")];

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn renames_and_restacks_never_make_an_old_saved_commit_count_again() {
    let bridge = ViewRepo::serve(native().await).await;
    let (owner, member) = (owner(), member());
    let native = &bridge.native;
    native.seed_main().await;
    let mine = ("private", owner.as_str());
    let mut ids = Vec::new();
    for name in ["merged", "closed"] {
        let parent = native.start_request_id(&owner, name, "private").await;
        let file = format!("/{name}");
        native
            .revise_files(mine, &parent, &[(&file, b"one\n")])
            .await;
        let child = bridge
            .start_stacked_on(&parent, &format!("{name}-child"))
            .await;
        let file = format!("/{name}-child");
        native
            .revise_files(mine, &child, &[(&file, b"one\n")])
            .await;
        ids.push((parent, child));
    }
    let drafted = native.start_request_id(&member, "drafted", "public").await;
    let file: [(&str, &[u8]); 1] = [("/drafted", b"one\n")];
    native
        .revise_files(("public", &member), &drafted, &file)
        .await;
    let mut wrong = bridge.mislisted_after("start").await;
    let view = |name: &str| {
        format!(
            "UPDATE scope_repositories SET repo_config =
             jsonb_set(repo_config::jsonb, '{{views,0,name}}', '\"{name}\"')"
        )
    };
    let user = |from: &str, to: &str| {
        format!("UPDATE scope_users SET handle = '{to}' WHERE handle = '{from}'")
    };
    for (event, sql) in [
        ("author renamed", user("owner", "someone-else")),
        ("author renamed back", user("someone-else", "owner")),
        ("view renamed", view("Everybody")),
        ("view renamed back", view("Public")),
    ] {
        native.sql(&sql).await;
        wrong.extend(bridge.mislisted_after(event).await);
    }
    native
        .push_files("private", &owner, &[("/later", b"main\n")])
        .await;
    wrong.extend(bridge.mislisted_after("main moved").await);
    let (merged, child) = &ids[0];
    let (status, body) = native.merge_request(merged).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    wrong.extend(bridge.mislisted_after("parent merged").await);
    native
        .revise_files(mine, child, &[("/merged-child", b"two\n")])
        .await;
    wrong.extend(bridge.mislisted_after("child moved to main").await);
    let (closed, _) = &ids[1];
    native
        .revise_files(mine, closed, &[("/closed", b"two\n")])
        .await;
    wrong.extend(bridge.mislisted_after("parent revised").await);
    native.close(closed).await;
    wrong.extend(bridge.mislisted_after("parent closed").await);
    native
        .sql("UPDATE scope_requests SET author_user_id = NULL WHERE name = 'merged-child'")
        .await;
    wrong.extend(bridge.mislisted_after("author deleted").await);
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn changing_visibility_back_never_makes_an_old_saved_commit_count_again() {
    let bridge = ViewRepo::serve(native().await).await;
    let (owner, member) = (owner(), member());
    let native = &bridge.native;
    native.seed_main().await;
    let files: [(&str, &[u8]); 2] = [("/moving", b"main\n"), ("/plain", b"main\n")];
    native.push_files("private", &owner, &files).await;
    const UNUSED: &[(&str, &str)] = &[("/secret/**", "private"), ("/unused/**", "private")];
    let mut wrong = Vec::new();
    for (round, (event, rules)) in [
        ("start", SHOWN),
        ("unused rule added", UNUSED),
        ("unused rule removed", SHOWN),
        ("file hidden", HIDDEN),
        ("file shown again", SHOWN),
        ("file hidden twice", HIDDEN),
        ("file shown twice", SHOWN),
    ]
    .into_iter()
    .enumerate()
    {
        native.set_rules(rules).await;
        wrong.extend(bridge.mislisted_after(event).await);
        for (view, bearer, path) in [
            ("private", &owner, "/moving"),
            ("private", &owner, "/plain"),
            ("public", &member, "/plain"),
        ] {
            let name = format!("{view}-{}-{round}", path.trim_start_matches('/'));
            let id = native.start_request_id(bearer, &name, view).await;
            let text = format!("{name}\n");
            native
                .revise_files((view, bearer), &id, &[(path, text.as_bytes())])
                .await;
        }
        wrong.extend(
            bridge
                .mislisted_after(&format!("requests opened, {event}"))
                .await,
        );
        let later = format!("/later-{round}");
        native
            .push_files("private", &owner, &[(&later, b"main\n")])
            .await;
        wrong.extend(
            bridge
                .mislisted_after(&format!("main moved, {event}"))
                .await,
        );
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_still_on_older_visibility_rules_saves_no_request_commits() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let native = &bridge.native;
    native.seed_main().await;
    native
        .push_files("private", &owner, &[("/moving", b"main\n")])
        .await;
    let open = || native.open("private", &owner);
    let id = native.start_request_id(&owner, "open", "private").await;
    let files: [(&str, &[u8]); 1] = [("/open", b"one\n")];
    let revision = native
        .revise_files(("private", &owner), &id, &files)
        .await
        .revision_id;
    bridge.listed(Some(&owner), "private").await;
    let before = open().await;
    let (digest, incarnation) = (
        before.policy_digest.unwrap(),
        before.incarnation_id.unwrap(),
    );
    let scope = scope_postgres::db::NativeRequestTipScope {
        repo_id: TEST_REPO_ID,
        incarnation_id: &incarnation,
        view_id: "private",
        policy_digest: &digest,
    };
    let vcs = native.state.metadata.native_vcs();
    let saved = || async {
        vcs.request_git_tips(scope, vec![revision.clone()])
            .await
            .unwrap()
    };
    let late = saved().await;
    assert_eq!(late.len(), 1);
    native.set_rules(HIDDEN).await;
    bridge.listed(Some(&owner), "private").await;
    assert!(saved().await.is_empty());
    vcs.record_request_git_tips(scope, late.clone())
        .await
        .unwrap();
    assert!(
        saved().await.is_empty(),
        "a late save under the old rules was kept"
    );
    native.set_rules(SHOWN).await;
    bridge.listed(Some(&owner), "private").await;
    assert_eq!(open().await.policy_digest.unwrap(), digest);
    assert!(!saved().await.contains(&late[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pruned_history_never_leaves_an_unfetchable_saved_commit_listed() {
    let bridge = ViewRepo::serve(native().await).await;
    let member = member();
    let native = &bridge.native;
    native.seed_main().await;
    let id = native.start_request_id(&member, "old", "public").await;
    let files: [(&str, &[u8]); 1] = [("/old", b"one\n")];
    native.revise_files(("public", &member), &id, &files).await;
    let mut wrong = bridge.mislisted_after("start").await;
    for round in ["first", "second", "third"] {
        let files: [(&str, &[u8]); 1] = [("/README.md", round.as_bytes())];
        native.push_files("public", &member, &files).await;
    }
    native.prune_public().await;
    wrong.extend(bridge.mislisted_after("history pruned").await);
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unreadable_saved_commit_table_only_slows_git_down() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let native = &bridge.native;
    native.seed_main().await;
    let id = native.start_request_id(&owner, "open", "private").await;
    native
        .revise_files(("private", &owner), &id, &[("/open", b"one\n")])
        .await;
    let listed = bridge.listed(Some(&owner), "private").await;
    native
        .sql("ALTER TABLE scope_vcs_request_git_tips RENAME TO unreadable")
        .await;
    let restarted = ViewRepo::serve(Native::of(restarted(bridge.state()))).await;
    assert_eq!(restarted.listed(Some(&owner), "private").await, listed);
    restarted.clone_ok("private", Some(&owner), "work").await;
    restarted
        .fetch_requests("work", Some(&owner), "private")
        .await;
    restarted
        .ok("work", None, &["checkout", "--quiet", "scope/open"])
        .await;
    restarted.commit("work", &[("open", "two\n")], "Two").await;
    restarted
        .push_ok("work", &owner, "private", "HEAD:refs/requests/open")
        .await;
    let missing = "0123456789012345678901234567890123456789";
    let url = restarted.url("private");
    let refused = restarted
        .git("work", Some(&owner), &["fetch", &url, missing])
        .await;
    assert!(!refused.status.success(), "{}", text(&refused));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_opened_before_a_visibility_change_stays_listed_beside_newer_ones() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let native = &bridge.native;
    native.seed_main().await;
    let moving: [(&str, &[u8]); 1] = [("/moving", b"main\n")];
    native.push_files("private", &owner, &moving).await;
    let hidden = [("/secret/**", "private"), ("/moving", "private")];
    native.set_rules(&hidden).await;
    let url = bridge.url("private");
    let list = ["ls-remote", url.as_str(), "refs/requests/*"];
    bridge.ok("", Some(&owner), &list).await;
    for name in ["before", "after"] {
        let id = native.start_request_id(&owner, name, "private").await;
        let files: [(&str, &[u8]); 1] = [("/request", name.as_bytes())];
        native.revise_files(("private", &owner), &id, &files).await;
        for attempt in ["first", "second", "third"] {
            let listed = bridge.ok("", Some(&owner), &list).await;
            eprintln!("{name} {attempt} listing: {listed}");
            assert!(
                listed.contains("refs/requests/before"),
                "{name} {attempt}: {listed}"
            );
            assert_eq!(
                listed.contains("refs/requests/after"),
                name == "after",
                "{listed}"
            );
        }
        native.set_rules(&hidden[..1]).await;
        bridge.ok("", Some(&owner), &list).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn requests_from_before_a_visibility_change_are_listed_without_a_rebuild() {
    let bridge = ViewRepo::serve(native().await).await;
    let (owner, member) = (owner(), member());
    bridge.native.seed_main().await;
    let native = &bridge.native;
    let large = |seed| slabs::large(300 * 1024, seed);
    let (asset, first, second, third) = (large(5), large(6), large(7), large(8));
    let open = async |user, view, name, files: &[(&str, &[u8])]| {
        let request = native.start_request_id(user, name, view).await;
        native.revise_files((view, user), &request, files).await;
        request
    };
    native
        .push_files(
            "private",
            &owner,
            &[("/moving", b"one\n"), ("/asset", &asset)],
        )
        .await;
    open(&owner, "private", "cut-off", &[("/first", &first)]).await;
    open(&member, "public", "cut-off-too", &[("/first", &first)]).await;
    native
        .push_files("private", &owner, &[("/newer", b"one\n")])
        .await;
    let parent = open(&owner, "private", "parent", &[("/second", &second)]).await;
    let child = bridge.start_stacked_on(&parent, "child").await;
    native
        .revise_files(("private", &owner), &child, &[("/child", b"child\n")])
        .await;
    open(&member, "public", "other", &[("/third", &third)]).await;
    bridge.listed(Some(&owner), "private").await;
    native
        .set_rules(&[("/secret/**", "private"), ("/moving", "private")])
        .await;

    let listed = bridge
        .assert_listing_matches_a_rebuild(Some(&owner), "private")
        .await;
    assert_eq!(request_oid(&listed, "parent").len(), 40);
    assert_eq!(request_oid(&listed, "child").len(), 40);
    assert!(!listed.contains("cut-off"), "{listed}");
    let public = bridge
        .assert_listing_matches_a_rebuild(Some(&member), "public")
        .await;
    assert_eq!(public.matches("refs/requests/").count(), 1, "{public}");

    let mut unreadable = restarted_without_contents(bridge.state());
    unreadable.request_tips = bridge.state().request_tips.clone();
    let unreadable = ViewRepo::serve(Native::of(unreadable)).await;
    assert_eq!(unreadable.listed(Some(&owner), "private").await, listed);
    assert_eq!(unreadable.listed(Some(&member), "public").await, public);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stacked_requests_from_before_a_visibility_change_stay_fetchable_from_every_server() {
    let bridge = ViewRepo::serve(native().await).await;
    let (owner, member) = (owner(), member());
    let native = &bridge.native;
    let main: [(&str, &[u8]); 2] = [("/README.md", b"one\n"), ("/docs/a", b"a\n")];
    native.push_files("private", &owner, &main).await;
    let parent = native.start_request_id(&owner, "parent", "private").await;
    native
        .revise_files(("private", &owner), &parent, &[("/parent", b"parent\n")])
        .await;
    let child = bridge.start_stacked_on(&parent, "child").await;
    native
        .revise_files(("private", &owner), &child, &[("/child", b"child\n")])
        .await;
    let grandchild = bridge.start_stacked_on(&child, "grandchild").await;
    native
        .revise_files(("private", &owner), &grandchild, &[("/grand", b"grand\n")])
        .await;
    bridge.listed(Some(&owner), "private").await;
    let hidden = [("/secret/**", "private"), ("/docs/**", "private")];
    native.set_rules(&hidden).await;

    let listed = bridge.listed(Some(&owner), "private").await;
    let other = ViewRepo::serve(Native::of(restarted(bridge.state()))).await;
    for (round, server) in [&bridge, &other, &bridge].into_iter().enumerate() {
        for wanted in ["grandchild", "child", "parent", "*"] {
            let dir = format!("reader-{round}-{}", wanted.len());
            server.ok("", None, &["init", "--quiet", &dir]).await;
            let refspec = format!("refs/requests/{wanted}:refs/remotes/scope/{wanted}");
            let fetch = ["fetch", "--quiet", &server.url("private"), &refspec];
            server.ok(&dir, Some(&owner), &fetch).await;
            if wanted == "*" {
                for name in ["grandchild", "child", "parent"] {
                    let tip = ["rev-parse", &format!("scope/{name}")];
                    let tip = server.ok(&dir, None, &tip).await;
                    assert_eq!(tip, request_oid(&listed, name));
                }
            }
        }
        server
            .ok("", None, &["init", "--quiet", &format!("outside-{round}")])
            .await;
        for name in ["grandchild", "child", "parent"] {
            let wanted = request_oid(&listed, name);
            let fetch = ["fetch", &server.url("public"), &wanted];
            let dir = format!("outside-{round}");
            let refused = server.git(&dir, Some(&member), &fetch).await;
            assert!(!refused.status.success(), "{}", text(&refused));
        }
    }
    assert_eq!(other.listed(Some(&owner), "private").await, listed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_started_from_an_older_main_shows_and_merges_only_its_own_work() {
    let bridge = ViewRepo::serve(native().await).await;
    let (owner, native) = (owner(), &bridge.native);
    native.seed_main().await;
    bridge.clone_ok("private", Some(&owner), "work").await;
    bridge.commit("work", &[("mine", "one\n")], "Mine").await;
    let theirs = [("/theirs", b"theirs\n".as_slice())];
    native.push_files("private", &owner, &theirs).await;
    let id = native.start_request_id(&owner, "trailing", "private").await;

    let refspec = "HEAD:refs/requests/trailing";
    bridge.push_ok("work", &owner, "private", refspec).await;
    let shown = requests::changed_paths(&native.changes(&owner, &id, "").await);
    assert_eq!(shown, ["mine"]);
    assert_eq!(native.submit_and_merge(&id).await.0, StatusCode::OK);
    assert_eq!(native.main_file("/mine").await.unwrap(), b"one\n");
    assert_eq!(native.main_file("/theirs").await.unwrap(), b"theirs\n");
}
