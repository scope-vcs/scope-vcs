use super::super::fake_github::{github_api, github_json};
use super::super::native_vcs::{
    member,
    requests::{KEY, repo_uri},
};
use super::carrier_pull_requests::{opted_in_request, pull_request_pass};
use super::*;
use crate::use_cases::github::pull_requests::run_due_github_pull_requests;
use scope_domain::{
    github::connection::MAIN_WITHHELD_MESSAGE,
    requests::{GITHUB_MAIN_DIVERGED_MESSAGE, GITHUB_MERGE_PENDING_MESSAGE},
};

const LATER: u64 = 24 * 60 * 60;

struct ScopeMain {
    native: Native,
    state: AppState,
    fake: Arc<FakeGitHub>,
}

async fn scope_main() -> ScopeMain {
    let (native, fake) = connected_native(&[]).await;
    ScopeMain {
        state: native.state.clone(),
        native,
        fake,
    }
}

impl ScopeMain {
    async fn push(&self, content: &str) -> String {
        let files = [("/README.md", content.as_bytes())];
        self.native.push_files("private", &owner(), &files).await;
        native_main_oid(&self.state).await
    }

    fn github_readme(&self) -> Option<String> {
        github_file(&self.fake, "refs/heads/main", "README.md")
    }
}

pub(super) fn set_publication(state: &AppState, enabled: bool) -> Call {
    let body = serde_json::json!({ "enabled": enabled });
    github_api(
        state,
        "PUT",
        "/main-publication",
        &bearer_header(),
        Some(body),
    )
}

async fn publication(state: &AppState) -> serde_json::Value {
    github_json(state, "GET", "").await["connection"]["main_publication"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_authorized_main_push_reaches_github_main_only_while_publishing_is_on() {
    let main = scope_main().await;
    let (state, fake) = (&main.state, &main.fake);
    assert_eq!(
        publication(state).await,
        serde_json::json!({ "enabled": false, "latest": null })
    );

    main.push("before publishing\n").await;
    assert_eq!(push_pass(state, unix_now()).await, 0);
    assert_eq!(fake.branch_head("main"), None);

    let enabled = set_publication(state, true).ok().await;
    assert_eq!(enabled["connection"]["main_publication"]["enabled"], true);
    let published = main.push("published\n").await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(main.github_readme().as_deref(), Some("published\n"));
    let latest = publication(state).await["latest"].clone();
    assert_eq!(latest["state"], "succeeded");
    assert_eq!(latest["commit_oid"], published);
    assert_eq!(latest["error"], serde_json::Value::Null);
    let private_key = github_file(fake, "refs/heads/main", "secret/key.txt");
    assert_eq!(private_key.unwrap().as_bytes(), KEY);
    let first_github_main = fake.branch_head("main").unwrap();

    let app = &main.native.app;
    let config = app.get(repo_uri("config"), &owner()).ok().await;
    let mut files = config["config"]["files"].clone();
    files["rules"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"path": "/future/**", "zone": "private"}));
    let proposed = app
        .post(
            repo_uri("visibility-requests"),
            &owner(),
            serde_json::json!({
                "config_hash": config["config_hash"], "files": files, "reason": "Restrict future plans",
            }),
        )
        .ok()
        .await;
    assert_eq!(proposed["changes"], serde_json::json!([]));
    let id = proposed["id"].as_str().unwrap();
    app.post(
        repo_uri(&format!("visibility-requests/{id}/decision")),
        &owner(),
        serde_json::json!({"approve": true}),
    )
    .ok()
    .await;
    assert_eq!(push_pass(state, unix_now()).await, 0);
    assert_eq!(publication(state).await["latest"], latest);

    set_publication(state, false).ok().await;
    main.push("after publishing\n").await;
    assert_eq!(push_pass(state, unix_now()).await, 0);
    assert_eq!(main.github_readme().as_deref(), Some("published\n"));

    set_publication(state, true).ok().await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(main.github_readme().as_deref(), Some("after publishing\n"));
    let github_main = fake.branch_head("main").unwrap();
    let ancestry = [
        "merge-base",
        "--is-ancestor",
        &first_github_main,
        &github_main,
    ];
    run_git(Some(&fake.repository_path()), &ancestry, "fast-forward").unwrap();
    let mut previous = github_main;
    for round in 0..3 {
        let path = format!("/docs/{round}.md");
        let contents = format!("round {round}\n");
        main.native
            .push_files("public", &member(), &[(&path, contents.as_bytes())])
            .await;
        assert_eq!(push_pass(state, unix_now()).await, 1);
        let head = fake.branch_head("main").unwrap();
        assert_ne!(head, previous);
        let ancestry = ["merge-base", "--is-ancestor", &previous, &head];
        run_git(Some(&fake.repository_path()), &ancestry, "fast-forward").unwrap();
        assert_eq!(
            github_file(fake, &head, path.trim_start_matches('/')).as_deref(),
            Some(contents.as_str())
        );
        assert_eq!(
            github_file(fake, &head, "secret/key.txt")
                .unwrap()
                .as_bytes(),
            KEY
        );
        previous = head;
    }
    let repositories = state.metadata.repositories();
    let record = repositories.repository_record(TEST_REPO_ID).await;
    let record = record.unwrap().unwrap();
    let exported = crate::vcs::github_export::export_main(state, &record, GITHUB_REPOSITORY_ID);
    assert_eq!(exported.await.unwrap().main_oid(), Some(&previous));
    uninstall_github(state, fake).await;
    assert_eq!(publication(state).await["enabled"], false);
    main.push("while disconnected\n").await;
    assert_eq!(push_pass(state, unix_now()).await, 0);
    assert_eq!(main.github_readme().as_deref(), Some("after publishing\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn github_main_with_commits_scope_lacks_is_never_forced_and_gives_up_at_once() {
    let main = scope_main().await;
    let (state, fake) = (&main.state, &main.fake);
    let elsewhere = temp_git_repo("github-main-publication-elsewhere");
    fs::write(elsewhere.join("README.md"), "only on GitHub\n").unwrap();
    run_git(Some(&elsewhere), &["add", "-A"], "stage GitHub-only change").unwrap();
    commit_all(&elsewhere, "only on GitHub");
    run_git(
        Some(&elsewhere),
        &[
            "push",
            fake.repository_path().to_str().unwrap(),
            "HEAD:refs/heads/main",
        ],
        "seed GitHub main",
    )
    .unwrap();
    let github_only = git_head_oid(&elsewhere);

    set_publication(state, true).ok().await;
    let scope_head = main.push("only on Scope\n").await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(fake.branch_head("main"), Some(github_only.clone()));
    let latest = publication(state).await["latest"].clone();
    assert_eq!(latest["state"], "failed");
    assert_eq!(latest["commit_oid"], scope_head);
    assert_eq!(latest["error"], GITHUB_MAIN_DIVERGED_MESSAGE);
    assert_eq!(push_pass(state, unix_now() + LATER).await, 0);
    assert_eq!(fake.branch_head("main"), Some(github_only));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn main_is_not_published_to_a_github_repository_that_became_public_unconfirmed() {
    let main = scope_main().await;
    let (state, fake) = (&main.state, &main.fake);
    set_publication(state, true).ok().await;
    for (_, repository) in fake.installation_repositories.lock().unwrap().iter_mut() {
        repository["private"] = serde_json::json!(false);
    }
    main.push("would be public\n").await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    assert_eq!(fake.branch_head("main"), None);
    let latest = publication(state).await["latest"].clone();
    assert_eq!(latest["state"], "failed");
    assert_eq!(latest["error"], MAIN_WITHHELD_MESSAGE);
    assert_eq!(publication(state).await["enabled"], false);

    let refused = set_publication(state, true)
        .expect(StatusCode::CONFLICT)
        .await;
    assert_eq!(refused["message"], MAIN_WITHHELD_MESSAGE);
}

async fn merged_carrier() -> OwnerRequest {
    let request = opted_in_request().await;
    let (state, fake) = (&request.state, &request.fake);
    set_publication(state, true).ok().await;
    push_pass(state, unix_now()).await;
    assert_eq!(pull_request_pass(state).await, 1);
    request
        .deliver(&[(1, REQUIRED_CHECK, Some("success"))])
        .await;
    merge(state, &request.request_id).ok().await;
    assert_eq!(fake.pulls.pull(1)["state"], "open");
    request
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merged_carrier_waits_for_github_to_recognize_its_exact_head() {
    let request = merged_carrier().await;
    let (state, fake) = (&request.state, &request.fake);
    let tested = request.tested().await;
    assert!(
        state
            .metadata
            .requests()
            .requeue_github_pull_request(GITHUB_REPOSITORY_ID, &request.request_id, unix_now())
            .await
            .unwrap()
    );
    assert_eq!(pull_request_pass(state).await, 1);
    assert_eq!(fake.pulls.pull(1)["state"], "open");
    assert_eq!(
        request.checks().await["github_pull_request"]["error"],
        GITHUB_MERGE_PENDING_MESSAGE
    );
    assert_eq!(fake.branch_head(&request.branch()), Some(tested.clone()));

    run_git(
        Some(&fake.repository_path()),
        &["config", "uploadpack.allowFilter", "true"],
        "support commit-only fetches",
    )
    .unwrap();
    let previous = fake.branch_head("main").unwrap();
    let carrier_ancestry = ["merge-base", "--is-ancestor", &previous, &tested];
    run_git(
        Some(&fake.repository_path()),
        &carrier_ancestry,
        "carrier descends from published main",
    )
    .unwrap();
    push_pass(state, unix_now()).await;
    let published = fake.branch_head("main").unwrap();
    assert_eq!(fake.branch_head("main^1"), Some(previous));
    assert_eq!(fake.branch_head("main^2"), Some(tested.clone()));
    assert_eq!(pull_request_pass(state).await, 1);
    assert_eq!(fake.pulls.pull(1)["state"], "open");
    assert_eq!(fake.branch_head(&request.branch()), Some(tested));
    let waiting = request.checks().await["github_pull_request"].clone();
    assert_eq!(waiting["state"], "open");
    assert_eq!(waiting["error"], GITHUB_MERGE_PENDING_MESSAGE);

    {
        let mut pulls = fake.pulls.pulls.lock().unwrap();
        pulls[0]["state"] = "closed".into();
        pulls[0]["merged"] = true.into();
        pulls[0]["merge_commit_sha"] = published.clone().into();
    }
    let later = unix_now() + LATER;
    assert_eq!(run_due_github_pull_requests(state, later).await.unwrap(), 1);
    assert_eq!(
        request.checks().await["github_pull_request"]["state"],
        "merged"
    );
    push_pass(state, later).await;
    assert_eq!(fake.branch_head(&request.branch()), None);

    let bytes = b"after cleanup";
    request
        .native
        .push_files("private", &owner(), &[("/later", bytes)])
        .await;
    push_pass(state, unix_now()).await;
    assert_eq!(fake.branch_head("main^"), Some(published));
    assert_eq!(fake.branch_head("main^2"), None);
    assert_eq!(
        github_file(fake, "main", "later").as_deref(),
        Some("after cleanup")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_coalesced_publication_preserves_the_merge_and_the_later_tree() {
    let request = merged_carrier().await;
    let (state, fake) = (&request.state, &request.fake);
    let tested = request.tested().await;
    let bytes = b"newer";
    request
        .native
        .push_files("private", &owner(), &[(REQUEST_FILE, bytes)])
        .await;
    push_pass(state, unix_now()).await;
    assert_eq!(fake.branch_head("main^^2"), Some(tested));
    assert_eq!(
        github_file(fake, "main^", "request.txt").as_deref(),
        Some("request work\n")
    );
    assert_eq!(
        github_file(fake, "main", "request.txt").as_deref(),
        Some("newer")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_carrier_object_does_not_block_main_publication() {
    let request = merged_carrier().await;
    let (state, fake) = (&request.state, &request.fake);
    let repo = fake.repository_path();
    let branch = format!("refs/heads/{}", request.branch());
    run_git(
        Some(&repo),
        &["update-ref", "-d", &branch],
        "remove the carrier",
    )
    .unwrap();
    run_git(
        Some(&repo),
        &["prune", "--expire=now"],
        "remove the unreachable head",
    )
    .unwrap();
    push_pass(state, unix_now()).await;
    assert_eq!(
        github_file(fake, "main", "request.txt").as_deref(),
        Some("request work\n")
    );
    assert_eq!(fake.branch_head("main^2"), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn squashed_publication_includes_each_reviewed_head_since_the_last_anchor() {
    let first = opted_in_request().await;
    let (state, fake) = (&first.state, &first.fake);
    let second = OwnerRequest::start(
        first.native.clone(),
        fake.clone(),
        ("private", owner()),
        "other",
    )
    .await;
    second.revise_files(&[("/other.txt", b"other")]).await;
    second.native.submit(&owner(), &second.request_id).await;
    set_publication(state, true).ok().await;
    push_pass(state, unix_now()).await;
    assert_eq!(pull_request_pass(state).await, 2);
    let previous = fake.branch_head("main").unwrap();
    for request in [&first, &second] {
        request
            .deliver(&[(1, REQUIRED_CHECK, Some("success"))])
            .await;
        merge(state, &request.request_id).ok().await;
    }
    first.native.prune_public().await;
    push_pass(state, unix_now()).await;
    assert_eq!(fake.branch_head("main^1"), Some(previous));
    assert_eq!(fake.branch_head("main^2"), Some(first.tested().await));
    assert_eq!(fake.branch_head("main^3"), Some(second.tested().await));
    assert_eq!(
        github_file(fake, "main", "request.txt").as_deref(),
        Some("request work\n")
    );
    assert_eq!(
        github_file(fake, "main", "other.txt").as_deref(),
        Some("other")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_check_list_names_what_ran_on_the_commit_github_main_is_on() {
    let main = scope_main().await;
    let (state, fake) = (&main.state, &main.fake);
    let listed = async || {
        let reads = fake.check_run_reads.swap(0, Ordering::SeqCst);
        assert_eq!(reads, 0);
        let list = github_json(state, "GET", "/checks").await;
        let checks = list["checks"].as_array().unwrap().iter();
        let names = checks.map(|check| check["name"].as_str().unwrap().to_string());
        let names = names.collect::<Vec<_>>();
        (names, fake.check_run_reads.swap(0, Ordering::SeqCst))
    };
    set_publication(state, true).ok().await;
    for (id, name) in [(1, "older"), (2, "newest")] {
        main.push(name).await;
        assert_eq!(push_pass(state, unix_now()).await, 1);
        let head = fake.branch_head("main").unwrap();
        fake.report_check_runs(&head, vec![check_run(id, name, &head, Some("success"))]);
    }
    let repository = fake.repository_path();
    let point_main = |args: &[&str]| run_git(Some(&repository), args, "move GitHub main").unwrap();

    assert_eq!(listed().await, (vec!["newest".to_string()], 1));
    point_main(&["update-ref", "refs/heads/main", "main^"]);
    assert_eq!(listed().await, (vec!["older".to_string()], 2));
    point_main(&["update-ref", "-d", "refs/heads/main"]);
    assert!(listed().await.0.is_empty());
}
