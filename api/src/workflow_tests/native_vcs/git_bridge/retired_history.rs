use super::*;
use std::collections::BTreeSet;

const PULL: [&str; 3] = ["pull", "--quiet", "--ff-only"];

async fn current_clone() -> ViewRepo {
    let bridge = ViewRepo::serve(native_with(RepoLifecycleState::AwaitingFirstPush).await).await;
    bridge
        .ok("", None, &["init", "--quiet", "-b", "main", "seed"])
        .await;
    bridge
        .commit("seed", &[("README.md", "one\n")], "First")
        .await;
    bridge
        .push_ok("seed", &owner(), "private", "HEAD:refs/heads/main")
        .await;
    write(&bridge, "one\n").await;
    bridge.clone_ok("private", Some(&owner()), "current").await;
    bridge
}

async fn write(bridge: &ViewRepo, guide: &str) {
    let files = [("/guide.md", guide.as_bytes())];
    bridge.native.push_files("private", &owner(), &files).await;
}

async fn assert_history_continues(bridge: &ViewRepo, guide: &str) {
    let before = bridge.ok("current", None, &["rev-parse", "HEAD"]).await;
    bridge.ok("current", Some(&owner()), &PULL).await;
    let after = bridge.ok("current", None, &["rev-parse", "HEAD"]).await;
    assert_eq!(after, before);
    write(bridge, guide).await;
    bridge.ok("current", Some(&owner()), &PULL).await;
    let parent = bridge.ok("current", None, &["rev-parse", "HEAD~1"]).await;
    assert_eq!(parent, before);
    assert_eq!(bridge.read("current", "guide.md").as_deref(), Some(guide));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_commit_recorded_after_a_visibility_change_never_blocks_the_next_change() {
    let bridge = current_clone().await;
    let native = &bridge.native;
    native
        .sql("CREATE TABLE late AS SELECT * FROM scope_vcs_git_anchors WHERE view_id = 'private'")
        .await;
    set_test_file_zones(&native.state, &[("/README.md", "private")]).await;
    native.open("private", &owner()).await;
    native
        .sql(
            "INSERT INTO scope_vcs_git_anchors SELECT * FROM late
             WHERE git_oid NOT IN (SELECT git_oid FROM scope_vcs_git_anchors
                                   WHERE view_id = 'private')",
        )
        .await;
    assert_history_continues(&bridge, "two\n").await;
    set_test_file_zones(&native.state, &[("/guide.md", "private")]).await;
    assert_history_continues(&bridge, "three\n").await;
}

async fn set_rules(state: &AppState, extra: bool, rules: &[(&str, &str)]) {
    let rules = rules
        .iter()
        .map(|(path, zone)| serde_json::json!({"path": path, "zone": zone}))
        .collect::<Vec<_>>();
    mutate_test_repo(state, |repo| {
        let mut config = serde_json::to_value(&repo.repo_config).unwrap();
        let zones = config["zones"].as_array_mut().unwrap();
        zones.retain(|zone| zone != "extra");
        if extra {
            zones.push("extra".into());
        }
        config["files"]["rules"] = rules.into();
        repo.repo_config = serde_json::from_value(config).unwrap();
        repo.repo_config.validate().unwrap();
        repo.bump_content_version();
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removing_a_visibility_group_keeps_history_for_up_to_date_clones() {
    let bridge = current_clone().await;
    let state = &bridge.native.state;
    set_rules(state, true, &[("/guide.md", "extra")]).await;
    assert_history_continues(&bridge, "two\n").await;
    set_rules(state, false, &[]).await;
    assert_history_continues(&bridge, "three\n").await;
    set_test_file_zones(state, &[("/guide.md", "private")]).await;
    assert_history_continues(&bridge, "four\n").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removing_a_group_whose_files_are_gone_keeps_the_repository_readable() {
    let bridge = current_clone().await;
    let native = &bridge.native;
    bridge.clone_ok("private", Some(&owner()), "behind").await;
    set_rules(&native.state, true, &[("/extra.md", "extra")]).await;
    native
        .push_files("private", &owner(), &[("/extra.md", b"extra\n")])
        .await;
    let delete = DeltaOp::Delete {
        path: ScopePath::parse("/extra.md").unwrap(),
    };
    native
        .push("private", &owner(), &[delete], Vec::new())
        .await;
    bridge.ok("current", Some(&owner()), &PULL).await;
    set_rules(&native.state, false, &[]).await;
    assert_history_continues(&bridge, "two\n").await;
    set_test_file_zones(&native.state, &[("/guide.md", "private")]).await;
    assert_history_continues(&bridge, "three\n").await;
    let fetch = bridge.git("behind", Some(&owner()), &["fetch"]).await;
    assert!(text(&fetch).contains("Clone again"), "{}", text(&fetch));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn showing_a_file_again_never_brings_back_an_older_request_start() {
    let bridge = ViewRepo::serve(native().await).await;
    let native = &bridge.native;
    let owner = owner();
    let moved = ("/moved.md", "extra");
    set_rules(&native.state, true, &[moved]).await;
    let files: [(&str, &[u8]); 2] = [("/guide.md", b"one\n"), ("/moved.md", b"one\n")];
    native.push_files("private", &owner, &files).await;
    bridge.listed(Some(&owner), "private").await;
    let request = native.start_request_id(&owner, "waiting", "private").await;
    let draft: [(&str, &[u8]); 1] = [("/draft.md", b"draft\n")];
    native
        .revise_files(("private", &owner), &request, &draft)
        .await;

    let moved = ("/moved.md", "private");
    let hidden = ("/guide.md", "private");
    let mut seen = BTreeSet::new();
    for rules in [&[moved][..], &[moved, hidden], &[moved]] {
        set_rules(&native.state, true, rules).await;
        let listed = bridge.listed(Some(&owner), "private").await;
        assert_eq!(listed, bridge.rebuilt(Some(&owner), "private").await);
        let again = bridge.listed(Some(&owner), "private").await;
        assert_eq!(again, listed);
        seen.insert(super::request_tips::request_oid(&listed, "waiting"));
    }
    assert_eq!(seen.len(), 2);
}

#[tokio::test]
async fn a_merge_after_removing_a_visibility_group_names_the_main_its_page_names() {
    let native = native().await;
    set_rules(&native.state, true, &[("/extra.md", "extra")]).await;
    let bearer = owner();
    let author = ("private", bearer.as_str());
    let files: [(&str, &[u8]); 2] = [("/README.md", b"one\n"), ("/extra.md", b"extra\n")];
    native.push_files("private", &bearer, &files).await;
    set_rules(&native.state, false, &[]).await;
    let id = native.start_request_id(&bearer, "after", "private").await;
    native
        .revise_files(author, &id, &[("/README.md", b"two\n")])
        .await;
    native.submit(&bearer, &id).await;
    let page = requests::request_uri(&id, "");
    let current_main = |answer: &serde_json::Value| {
        let main = &answer["request"]["mergeability"]["current_main_oid"];
        main.as_str().unwrap().to_string()
    };

    let before = native.json_ok("GET", &page, &bearer, None).await;
    let merged = native
        .json_ok("POST", &requests::request_uri(&id, "/merge"), &bearer, None)
        .await;
    let after = native.json_ok("GET", &page, &bearer, None).await;
    assert_eq!(current_main(&merged), current_main(&after));
    assert_ne!(current_main(&before), current_main(&after));
}
