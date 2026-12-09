use super::*;
use std::process::Output;

const CHILD_REF: &str = "refs/requests/landing-child";

struct ContributorClone {
    repo: TempGitRepo,
    remote: String,
    _server: TestServer,
}

impl ContributorClone {
    async fn open(state: &AppState) -> Self {
        let (origin, server) = spawn_test_server(state).await;
        let remote = format!("{origin}/git/public/{TEST_REPO_OWNER}/{TEST_REPO_NAME}");
        let repo = TempGitRepo(unique_test_path("public-restack"));
        let clone = Self {
            repo,
            remote,
            _server: server,
        };
        let destination = clone.repo.to_str().unwrap().to_string();
        let remote = clone.remote.clone();
        clone.ok(&["clone", "--quiet", &remote, &destination]).await;
        let fetched = clone
            .ok(&[
                "fetch",
                "--quiet",
                &remote,
                "+refs/requests/*:refs/remotes/scope/*",
            ])
            .await;
        assert!(fetched.is_empty(), "{fetched}");
        clone
    }

    async fn git(&self, args: &[&str]) -> Output {
        let mut command = vec![
            "-c".to_string(),
            "user.name=Scope Test".to_string(),
            "-c".to_string(),
            "user.email=scope-test@example.test".to_string(),
            "-c".to_string(),
            format!(
                "http.{}.extraHeader=Authorization: {}",
                self.remote,
                contributor()
            ),
        ];
        command.extend(args.iter().map(|arg| arg.to_string()));
        let directory = self.repo.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let args = command.iter().map(String::as_str).collect::<Vec<_>>();
            let directory = directory.exists().then_some(directory.as_path());
            run_git_output(directory, &args, "drive the contributor checkout").unwrap()
        })
        .await
        .unwrap()
    }

    async fn ok(&self, args: &[&str]) -> String {
        let output = self.git(args).await;
        assert!(
            output.status.success(),
            "git {args:?}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    async fn push_child(&self, headers: &[String]) -> Output {
        let mut args = Vec::new();
        for header in headers {
            args.push("-c".to_string());
            args.push(format!("http.{}.extraHeader={header}", self.remote));
        }
        args.extend([
            "push".to_string(),
            self.remote.clone(),
            format!("+HEAD:{CHILD_REF}"),
        ]);
        self.git(&args.iter().map(String::as_str).collect::<Vec<_>>())
            .await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn extended_public_parent_requires_explicit_main_restack_and_keeps_prior_comparison() {
    let fixture = PublicStack::create().await;
    let (state, fake) = (fixture.state(), &fixture.parent.fake);
    let original = fixture.revision().await;
    let comparison = fixture.comparison(None).await;
    fixture.approve_child().await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    let old_checks = fixture
        .evaluation(&fixture.child_id, &fixture.child_head)
        .await;
    fixture.green(&old_checks.tested_oid, 10).await;
    let enabled = fixture
        .auto_merge(Some(serde_json::json!({
            "expected_revision_id": original.id,
            "expected_head_oid": fixture.child_head,
        })))
        .await;
    assert_eq!(enabled["intent"]["status"], "Active");
    let parent_extension = fixture
        .parent
        .revise_files(&[
            ("/parent.txt", b"parent layer\n"),
            ("/parent-extension.txt", b"parent extension\n"),
        ])
        .await;
    expect_json(approve(&fixture.parent).await, StatusCode::OK).await;
    assert_eq!(push_pass(state, unix_now()).await, 1);
    let parent = fixture
        .evaluation(&fixture.parent.request_id, &parent_extension)
        .await;
    fixture.green(&parent.tested_oid, 1).await;
    expect_json(fixture.parent.merge().await, StatusCode::OK).await;
    let view_main = fixture.view_main().await;
    let child = stored_request(state, &fixture.child_id).await;
    assert_eq!(
        child.change().unwrap().stack_status,
        RequestStackStatus::NeedsMainUpdate
    );
    assert_eq!(child.change().unwrap().head_oid, fixture.child_head);
    assert_eq!(
        child.change().unwrap().base.review_base_oid(),
        fixture.parent_head
    );
    assert_eq!(fixture.revision().await, original);
    assert_eq!(fixture.comparison(None).await, comparison);
    let stopped = fixture.auto_merge(None).await;
    assert_eq!(stopped["intent"]["id"], enabled["intent"]["id"]);
    assert_eq!(stopped["intent"]["status"], "Stopped");
    assert_eq!(stopped["intent"]["reason"], "NeedsMainUpdate");
    crate::use_cases::request_checks::reconcile_request_checks_once(state, &mut Default::default())
        .await
        .unwrap();
    let renewed = fixture
        .evaluation(&fixture.child_id, &fixture.child_head)
        .await;
    assert_ne!(renewed.tested_oid, old_checks.tested_oid);
    push_pass(state, unix_now()).await;
    let child_branch = format!("scope/requests/{}", fixture.child_id);
    assert_eq!(fake.branch_head(&child_branch), Some(old_checks.tested_oid));
    assert_eq!(
        merge(state, &fixture.child_id).await.status(),
        StatusCode::CONFLICT
    );

    let clone = ContributorClone::open(state).await;
    clone
        .ok(&["checkout", "--quiet", "-B", "child", "scope/landing-child"])
        .await;
    let git_main = clone.ok(&["rev-parse", "origin/main"]).await;
    fs::write(clone.repo.join("child.txt"), "uncontained child update\n").unwrap();
    clone
        .ok(&["commit", "--quiet", "-am", "plain update"])
        .await;
    let rejected = clone.push_child(&[]).await;
    assert!(
        !rejected.status.success(),
        "a plain non-containing head must not clear NeedsMainUpdate"
    );
    let refusal = String::from_utf8_lossy(&rejected.stderr).to_string();
    assert!(
        refusal.contains("request must contain current view main before recovering"),
        "{refusal}"
    );
    assert_eq!(stored_request(state, &fixture.child_id).await, child);
    assert_eq!(fixture.revision().await, original);

    clone
        .ok(&["reset", "--quiet", "--hard", "scope/landing-child"])
        .await;
    clone
        .ok(&[
            "rebase",
            "--quiet",
            "--onto",
            "origin/main",
            "scope/landing-child^",
        ])
        .await;
    let headers = [
        format!("Scope-Request-Base: main:{git_main}"),
        format!(
            "Scope-Request-Base-Version: {}",
            child.change().unwrap().base_version
        ),
    ];
    let restack = clone.push_child(&headers).await;
    assert!(
        restack.status.success(),
        "{}",
        String::from_utf8_lossy(&restack.stderr)
    );
    fixture.parent.settle().await;
    let restacked = stored_request(state, &fixture.child_id).await;
    assert_eq!(
        restacked.change().unwrap().stack_status,
        RequestStackStatus::Main
    );
    assert_eq!(
        restacked.change().unwrap().base.review_base_oid(),
        view_main
    );
    assert_ne!(fixture.revision().await.id, original.id);
    assert_eq!(fixture.comparison(Some(&original.id)).await, comparison);
    assert_eq!(
        checks(state, &fixture.child_id, &reader()).await["state"],
        "awaiting-approval"
    );
    fixture.approve_child().await;
    let child_checks = fixture
        .evaluation(&fixture.child_id, &restacked.change().unwrap().head_oid)
        .await;
    assert!(push_pass(state, unix_now()).await >= 1);
    assert_eq!(
        fake.branch_head(&child_branch),
        Some(child_checks.tested_oid.clone())
    );
    fixture.green(&child_checks.tested_oid, 2).await;
    expect_json(merge(state, &fixture.child_id).await, StatusCode::OK).await;
    let native = &fixture.parent.native;
    assert_eq!(
        native.main_file("/parent-extension.txt").await.as_deref(),
        Some(b"parent extension\n".as_slice())
    );
    assert_eq!(
        native.main_file("/child.txt").await.as_deref(),
        Some(b"child layer\n".as_slice())
    );
}
