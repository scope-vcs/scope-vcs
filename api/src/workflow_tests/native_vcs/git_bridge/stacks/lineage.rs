use super::*;
use std::process::Output;

const UNBUILDABLE: &str = "has no revision this view can build on";

fn forged(request_id: &str, base_version: &serde_json::Value) -> Vec<String> {
    vec![
        format!("Scope-Request-Base-Version: {base_version}"),
        format!("Scope-Request-Base: request:{request_id}@rev_forged"),
        "Scope-Request-Parent-Base-Version: 1".to_string(),
        format!("Scope-Request-Parent-Head: {}", "a".repeat(40)),
    ]
}

impl GitBridge {
    async fn push_with(
        &self,
        (dir, bearer, view): (&str, &str, &str),
        refspec: &str,
        headers: &[String],
    ) -> Output {
        let mut args = Vec::new();
        for header in headers {
            args.extend(["-c".to_string(), format!("http.extraHeader={header}")]);
        }
        args.extend(["push".to_string(), self.url(view), refspec.to_string()]);
        let args = args.iter().map(String::as_str).collect::<Vec<_>>();
        self.git(dir, Some(bearer), &args).await
    }

    async fn rejected(
        &self,
        pusher: (&str, &str, &str),
        refspec: &str,
        headers: &[String],
    ) -> String {
        let pushed = self.push_with(pusher, refspec, headers).await;
        assert!(!pushed.status.success(), "{}", text(&pushed));
        text(&pushed)
    }

    async fn closed_request(&self, name: &str) -> String {
        let id = self
            .native
            .start_request_id(&owner(), name, "private")
            .await;
        let files: &[(&str, &[u8])] = &[("/docs/closed.md", b"closed\n")];
        self.native
            .revise_files(("private", &owner()), &id, files)
            .await;
        self.native.submit(&owner(), &id).await;
        self.native.close(&id).await;
        id
    }

    async fn move_to_other_repo(&self, request_id: &str) {
        let state = &self.native.state;
        let mut other = test_repo(&test_owner_id());
        other.record.id = "repo_other".to_string();
        other.record.name = "other".to_string();
        other.record.incarnation_id = "repoi_other".to_string();
        replace_test_repo(state, other).await;
        state
            .metadata
            .admin()
            .execute_for_tests(&format!(
                "UPDATE scope_requests SET repo_id = 'repo_other' WHERE id = '{request_id}'"
            ))
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn forged_parent_selections_outside_the_pushers_reach_read_as_unbuildable() {
    let bridge = GitBridge::start(native().await).await;
    bridge.native.seed_main().await;
    let (_, child_id, _) = bridge.stacked_branches().await;
    let hidden = bridge.closed_request("hidden-private").await;
    let foreign = bridge.closed_request("foreign-closed").await;
    bridge.move_to_other_repo(&foreign).await;
    let version = bridge.request_change(&child_id).await["base_version"].clone();
    let owner = owner();
    let child = ("work", owner.as_str(), "private");
    let refspec = "+HEAD:refs/requests/git-child";

    let readable = bridge
        .rejected(child, refspec, &forged(&hidden, &version))
        .await;
    assert!(readable.contains("is closed"), "{readable}");
    let output = bridge
        .rejected(child, refspec, &forged(&foreign, &version))
        .await;
    assert!(output.contains(UNBUILDABLE), "{output}");
    assert!(!output.contains("closed"), "{output}");

    let member_id = bridge
        .native
        .start_request_id(&member(), "member-public", "public")
        .await;
    bridge.clone_ok("public", Some(&member()), "member").await;
    bridge
        .commit("member", &[("README.md", "member edit\n")], "Member edit")
        .await;
    let bearer = member();
    let public = ("member", bearer.as_str(), "public");
    let refspec = "HEAD:refs/requests/member-public";
    let uri = requests::request_uri(&member_id, "");
    let request = bridge.native.json_ok("GET", &uri, &bearer, None).await;
    let version = request["request"]["change"]["base_version"].clone();
    for parent in [&hidden, &foreign] {
        let output = bridge
            .rejected(public, refspec, &forged(parent, &version))
            .await;
        assert!(output.contains(UNBUILDABLE), "{output}");
        assert!(!output.contains("closed"), "{output}");
    }
    assert_eq!(
        bridge.request_change(&child_id).await["base"]["kind"],
        "request"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parent_extensions_keep_and_parent_amends_rewrite_the_child_pin() {
    let bridge = GitBridge::start(native().await).await;
    bridge.native.seed_main().await;
    let (_, child_id, _) = bridge.stacked_branches().await;
    let owner = owner();
    let push = || bridge.push_ok("work", &owner, "private", "+HEAD:refs/requests/git-parent");
    let status = || async { bridge.request_change(&child_id).await["stack_status"].clone() };
    bridge
        .ok("work", None, &["checkout", "--quiet", "parent"])
        .await;
    bridge
        .commit("work", &[("docs/parent.md", "parent v2\n")], "Parent v2")
        .await;
    push().await;
    assert_eq!(status().await, "parent_extended");

    fs::write(bridge.dir("work").join("docs/parent.md"), "parent v3\n").unwrap();
    bridge
        .ok(
            "work",
            None,
            &["commit", "--quiet", "--all", "--amend", "-m", "Parent v3"],
        )
        .await;
    push().await;
    assert_eq!(status().await, "parent_rewritten");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reparenting_onto_a_parent_behind_the_childs_main_is_rejected() {
    let bridge = GitBridge::start(native().await).await;
    bridge.native.seed_main().await;
    let owner = owner();
    let old_id = bridge
        .native
        .start_request_id(&owner, "git-old", "private")
        .await;
    bridge.clone_ok("private", Some(&owner), "work").await;
    bridge
        .ok("work", None, &["checkout", "--quiet", "-b", "old"])
        .await;
    bridge
        .commit("work", &[("docs/old.md", "old\n")], "Old")
        .await;
    bridge
        .push_ok("work", &owner, "private", "HEAD:refs/requests/git-old")
        .await;
    bridge.native.submit(&owner, &old_id).await;

    let main = b"main moved\n";
    let ops = [upsert("/docs/main.md", main)];
    bridge
        .native
        .push("private", &owner, &ops, vec![upload(main)])
        .await;
    bridge
        .ok("work", Some(&owner), &["fetch", "--quiet", "origin"])
        .await;
    let fresh_id = bridge
        .native
        .start_request_id(&owner, "git-fresh", "private")
        .await;
    bridge
        .ok(
            "work",
            None,
            &["checkout", "--quiet", "-b", "fresh", "origin/main"],
        )
        .await;
    bridge
        .commit("work", &[("docs/fresh.md", "fresh\n")], "Fresh")
        .await;
    bridge
        .push_ok("work", &owner, "private", "HEAD:refs/requests/git-fresh")
        .await;

    bridge.fetch_requests("work", Some(&owner), "private").await;
    let old_tip = bridge.rev("work", "scope/git-old").await;
    let main_tip = bridge.rev("work", "origin/main").await;
    bridge
        .ok(
            "work",
            None,
            &["rebase", "--quiet", "--onto", &old_tip, &main_tip, "fresh"],
        )
        .await;
    let old = bridge.request_change(&old_id).await;
    let revision = bridge.native.changes(&owner, &old_id, "").await;
    let before = bridge.request_change(&fresh_id).await;
    let headers = [
        format!("Scope-Request-Base-Version: {}", before["base_version"]),
        format!(
            "Scope-Request-Base: request:{old_id}@{}",
            revision["comparison"]["revision_id"].as_str().unwrap()
        ),
        format!("Scope-Request-Parent-Base-Version: {}", old["base_version"]),
        format!(
            "Scope-Request-Parent-Head: {}",
            old["head_oid"].as_str().unwrap()
        ),
    ];
    let pusher = ("work", owner.as_str(), "private");
    let output = bridge
        .rejected(pusher, "+HEAD:refs/requests/git-fresh", &headers)
        .await;
    assert!(
        output.contains("preserve accepted main ancestry"),
        "{output}"
    );
    let after = bridge.request_change(&fresh_id).await;
    assert_eq!(after["base"], before["base"]);
    assert_eq!(after["head_oid"], before["head_oid"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restacking_a_child_onto_an_updated_parent_succeeds_after_main_advances() {
    let bridge = GitBridge::start(native().await).await;
    bridge.native.seed_main().await;
    let (parent_id, child_id, parent_v1) = bridge.stacked_branches().await;
    let owner = owner();
    let main_edit = b"main moved\n";
    bridge
        .native
        .push(
            "private",
            &owner,
            &[upsert("/docs/other.md", main_edit)],
            vec![upload(main_edit)],
        )
        .await;

    bridge
        .ok("work", None, &["checkout", "--quiet", "parent"])
        .await;
    bridge
        .commit("work", &[("docs/parent.md", "parent v2\n")], "Parent v2")
        .await;
    bridge
        .push_ok("work", &owner, "private", "+HEAD:refs/requests/git-parent")
        .await;

    bridge.fetch_requests("work", Some(&owner), "private").await;
    let parent_v2 = bridge.rev("work", "scope/git-parent").await;
    bridge
        .ok(
            "work",
            None,
            &[
                "rebase", "--quiet", "--onto", &parent_v2, &parent_v1, "child",
            ],
        )
        .await;
    bridge
        .push_ok("work", &owner, "private", "+HEAD:refs/requests/git-child")
        .await;
    let child = bridge.request_change(&child_id).await;
    let parent = bridge.request_change(&parent_id).await;
    assert_eq!(child["base"]["head_oid"], parent["head_oid"]);
}
