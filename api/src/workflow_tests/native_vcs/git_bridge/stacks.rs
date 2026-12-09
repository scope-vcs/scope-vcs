use super::*;
use serde_json::json;

impl GitBridge {
    async fn start_stacked_on(&self, parent_id: &str, name: &str) -> String {
        let native = &self.native;
        native.submit(&owner(), parent_id).await;
        let parent = native
            .json_ok("GET", &requests::request_uri(parent_id, ""), &owner(), None)
            .await;
        let changes = native.changes(&owner(), parent_id, "").await;
        let base = json!({
            "kind": "request",
            "request_id": parent_id,
            "revision_id": changes["comparison"]["revision_id"],
            "head_oid": parent["request"]["change"]["head_oid"],
        });
        let body = json!({"name": name, "view": "private", "base": base});
        native.start_with(&owner(), body).await
    }

    async fn fetch_requests(&self, dir: &str, bearer: Option<&str>, view: &str) {
        let remote = self.url(view);
        let refspec = "+refs/requests/*:refs/remotes/scope/*";
        self.ok(dir, bearer, &["fetch", "--quiet", &remote, refspec])
            .await;
    }

    async fn request_refs(&self, bearer: Option<&str>, view: &str) -> String {
        let remote = self.url(view);
        self.ok("", bearer, &["ls-remote", &remote, "refs/requests/*"])
            .await
    }

    async fn rev(&self, dir: &str, rev: &str) -> String {
        self.ok(dir, None, &["rev-parse", rev]).await
    }

    async fn changed(&self, request_id: &str) -> Vec<String> {
        requests::changed_paths(&self.native.changes(&owner(), request_id, "").await)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn git_stacked_requests_build_on_their_parent_and_require_restacking() {
    let bridge = GitBridge::start(native().await).await;
    bridge.native.seed_main().await;
    let bearer = owner();
    let push = |refspec: &'static str| bridge.push_ok("work", &bearer, "private", refspec);
    let parent_id = bridge
        .native
        .start_request_id(&owner(), "git-parent", "private")
        .await;
    bridge.clone_ok("private", Some(&owner()), "work").await;
    bridge
        .ok("work", None, &["checkout", "--quiet", "-b", "parent"])
        .await;
    bridge
        .commit("work", &[("docs/parent.md", "parent\n")], "Parent")
        .await;
    push("HEAD:refs/requests/git-parent").await;

    let child_id = bridge.start_stacked_on(&parent_id, "git-child").await;
    bridge
        .fetch_requests("work", Some(&owner()), "private")
        .await;
    let parent_v1 = bridge.rev("work", "scope/git-parent").await;
    bridge
        .ok(
            "work",
            None,
            &["checkout", "--quiet", "-b", "child", "scope/git-parent"],
        )
        .await;
    bridge
        .commit("work", &[("docs/child.md", "child\n")], "Child")
        .await;
    push("HEAD:refs/requests/git-child").await;
    assert_eq!(bridge.changed(&child_id).await, ["docs/child.md"]);

    let grand_id = bridge.start_stacked_on(&child_id, "git-grand").await;
    bridge
        .fetch_requests("work", Some(&owner()), "private")
        .await;
    assert_eq!(bridge.rev("work", "scope/git-child^").await, parent_v1);
    bridge
        .ok(
            "work",
            None,
            &["checkout", "--quiet", "-b", "grand", "scope/git-child"],
        )
        .await;
    bridge
        .commit("work", &[("docs/grand.md", "grand\n")], "Grand")
        .await;
    push("HEAD:refs/requests/git-grand").await;
    assert_eq!(bridge.changed(&grand_id).await, ["docs/grand.md"]);
    bridge
        .fetch_requests("work", Some(&owner()), "private")
        .await;
    let child_v1 = bridge.rev("work", "scope/git-child").await;
    assert_eq!(bridge.rev("work", "scope/git-grand^").await, child_v1);

    bridge
        .ok("work", None, &["checkout", "--quiet", "parent"])
        .await;
    bridge
        .commit("work", &[("docs/parent.md", "parent v2\n")], "Parent v2")
        .await;
    push("+HEAD:refs/requests/git-parent").await;
    bridge
        .ok("work", None, &["checkout", "--quiet", "child"])
        .await;
    bridge
        .commit("work", &[("docs/child.md", "child v2\n")], "Child v2")
        .await;
    bridge
        .push_err(
            ("work", &owner(), "private"),
            "+HEAD:refs/requests/git-child",
            "run scope request restack",
        )
        .await;
    assert_eq!(bridge.changed(&child_id).await, ["docs/child.md"]);

    bridge
        .fetch_requests("work", Some(&owner()), "private")
        .await;
    let parent_v2 = bridge.rev("work", "scope/git-parent").await;
    assert_ne!(parent_v2, parent_v1);
    bridge
        .ok(
            "work",
            None,
            &[
                "rebase", "--quiet", "--onto", &parent_v2, &parent_v1, "child",
            ],
        )
        .await;
    push("+HEAD:refs/requests/git-child").await;
    assert_eq!(bridge.changed(&child_id).await, ["docs/child.md"]);
    bridge
        .fetch_requests("work", Some(&owner()), "private")
        .await;
    assert_eq!(bridge.rev("work", "scope/git-child^").await, parent_v2);
    let restacked = bridge
        .ok("work", None, &["show", "scope/git-child:docs/parent.md"])
        .await;
    assert_eq!(restacked, "parent v2");
    let child = bridge
        .ok("work", None, &["show", "scope/git-child:docs/child.md"])
        .await;
    assert_eq!(child, "child v2");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn git_request_refs_reach_only_readers_of_their_view() {
    let bridge = GitBridge::start(native().await).await;
    bridge.native.seed_main().await;
    bridge
        .native
        .start_request_id(&owner(), "owner-private", "private")
        .await;
    let member_request = bridge
        .native
        .start_request_id(&member(), "member-public", "public")
        .await;
    bridge.clone_ok("private", Some(&owner()), "owner").await;
    bridge
        .commit("owner", &[("secret/plan.md", "plan\n")], "Private plan")
        .await;
    bridge
        .push_ok(
            "owner",
            &owner(),
            "private",
            "HEAD:refs/requests/owner-private",
        )
        .await;
    bridge.clone_ok("public", Some(&member()), "member").await;
    bridge
        .commit("member", &[("README.md", "member edit\n")], "Member edit")
        .await;
    bridge
        .push_ok(
            "member",
            &member(),
            "public",
            "HEAD:refs/requests/member-public",
        )
        .await;

    let owner_private = bridge.request_refs(Some(&owner()), "private").await;
    assert!(owner_private.ends_with("refs/requests/owner-private"));
    assert!(!owner_private.contains("member-public"), "{owner_private}");
    let member_public = bridge.request_refs(Some(&member()), "public").await;
    assert!(member_public.ends_with("refs/requests/member-public"));
    assert!(!member_public.contains("owner-private"), "{member_public}");
    for reader in [None, Some(owner())] {
        let drafts = bridge.request_refs(reader.as_deref(), "public").await;
        assert!(drafts.is_empty(), "{drafts}");
    }
    let private_url = bridge.url("private");
    let private = bridge
        .git("", Some(&member()), &["ls-remote", &private_url])
        .await;
    assert!(!private.status.success(), "{}", text(&private));

    bridge.native.submit(&member(), &member_request).await;
    for reader in [None, Some(owner())] {
        let listed = bridge.request_refs(reader.as_deref(), "public").await;
        assert!(listed.ends_with("refs/requests/member-public"), "{listed}");
        assert!(!listed.contains("owner-private"), "{listed}");
    }
    bridge.clone_ok("public", None, "reader").await;
    bridge.fetch_requests("reader", None, "public").await;
    let fetched = bridge
        .ok("reader", None, &["show", "scope/member-public:README.md"])
        .await;
    assert_eq!(fetched, "member edit");
    let objects = bridge
        .ok("reader", None, &["rev-list", "--objects", "--all"])
        .await;
    assert!(!objects.contains("secret"), "{objects}");
}

impl GitBridge {
    async fn stacked_branches(&self) -> (String, String, String) {
        let bearer = owner();
        let push = |refspec: &'static str| self.push_ok("work", &bearer, "private", refspec);
        let parent_id = self
            .native
            .start_request_id(&owner(), "git-parent", "private")
            .await;
        self.clone_ok("private", Some(&owner()), "work").await;
        self.ok("work", None, &["checkout", "--quiet", "-b", "parent"])
            .await;
        self.commit("work", &[("docs/parent.md", "parent\n")], "Parent")
            .await;
        push("HEAD:refs/requests/git-parent").await;
        let child_id = self.start_stacked_on(&parent_id, "git-child").await;
        self.fetch_requests("work", Some(&owner()), "private").await;
        let parent_tip = self.rev("work", "scope/git-parent").await;
        self.ok(
            "work",
            None,
            &["checkout", "--quiet", "-b", "child", "scope/git-parent"],
        )
        .await;
        self.commit("work", &[("docs/child.md", "child\n")], "Child")
            .await;
        push("HEAD:refs/requests/git-child").await;
        (parent_id, child_id, parent_tip)
    }

    async fn reparent(&self, headers: &[String], expected: Result<(), &str>) {
        let url = self.url("private");
        let mut args = Vec::new();
        for header in headers {
            args.extend(["-c".to_string(), format!("http.extraHeader={header}")]);
        }
        args.extend(["push", &url, "+HEAD:refs/requests/git-child"].map(String::from));
        let args = args.iter().map(String::as_str).collect::<Vec<_>>();
        let pushed = self.git("work", Some(&owner()), &args).await;
        match expected {
            Ok(()) => assert!(pushed.status.success(), "{}", text(&pushed)),
            Err(reason) => {
                assert!(!pushed.status.success(), "{}", text(&pushed));
                assert!(text(&pushed).contains(reason), "{}", text(&pushed));
            }
        }
    }

    async fn request_change(&self, request_id: &str) -> serde_json::Value {
        let uri = requests::request_uri(request_id, "");
        let request = self.native.json_ok("GET", &uri, &owner(), None).await;
        request["request"]["change"].clone()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn git_restack_onto_main_reparents_a_child_of_a_closed_parent() {
    let bridge = GitBridge::start(native().await).await;
    bridge.native.seed_main().await;
    let (parent_id, child_id, parent_tip) = bridge.stacked_branches().await;
    let before = bridge.request_change(&child_id).await;
    bridge.native.close(&parent_id).await;
    assert_eq!(
        bridge.request_change(&child_id).await["stack_status"],
        "parent_closed"
    );
    let main = bridge.rev("work", "origin/main").await;
    bridge
        .ok(
            "work",
            None,
            &["rebase", "--quiet", "--onto", &main, &parent_tip, "child"],
        )
        .await;
    let version = format!("Scope-Request-Base-Version: {}", before["base_version"]);
    let stale = vec![
        version.clone(),
        format!("Scope-Request-Base: main:{parent_tip}"),
    ];
    bridge.reparent(&stale, Err("selected base moved")).await;
    bridge
        .reparent(
            &[format!("Scope-Request-Base: main:{main}")],
            Err("HTTP 400"),
        )
        .await;
    let selected = vec![version, format!("Scope-Request-Base: main:{main}")];
    bridge.reparent(&selected, Ok(())).await;

    let after = bridge.request_change(&child_id).await;
    assert_eq!(after["base"]["kind"], "main");
    assert_eq!(after["stack_depth"], 1);
    assert_eq!(after["stack_status"], "main");
    assert_eq!(after["base"]["review_base_oid"], after["main_ancestor_oid"]);
    assert_ne!(after["head_oid"], before["head_oid"]);
    assert_eq!(bridge.changed(&child_id).await, ["docs/child.md"]);
    bridge
        .fetch_requests("work", Some(&owner()), "private")
        .await;
    assert_eq!(bridge.rev("work", "scope/git-child^").await, main);
}
