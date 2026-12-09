use super::{
    requests::{KEY, README, request_uri},
    *,
};
use crate::{
    git::command::run_git_output,
    use_cases::request_checks::{checks_view, reconcile_request_checks_once},
    vcs::github_export,
    workflow_tests::{
        fake_github::{
            FakeGitHub, GITHUB_FULL_NAME, GITHUB_REPOSITORY_ID, INSTALLATION_ID, check_run,
            deliver_event, github_api, github_json, github_repository,
        },
        git_request_refs::github_checks::{REQUIRED_CHECK, checks, connect_github, push_pass},
    },
};
use scope_domain::{
    github::connection::PRIVATE_REQUESTS_WITHHELD_MESSAGE,
    requests::{PRIVATE_CODE_CONFLICT_MESSAGE, Request, RequestCheckEvaluation},
};
use serde_json::json;
use std::sync::Arc;

const WORKFLOW: &[u8] = b"name: ci\non: [push, pull_request]\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: true\n";

struct Connected {
    native: Native,
    fake: Arc<FakeGitHub>,
}

async fn connected(required: &[&str], publishes_main: bool) -> Connected {
    let mut native = native().await;
    let fake = connect_github(&mut native.state, required).await;
    native.app = router(native.state.clone());
    native.seed_main().await;
    let connected = Connected { native, fake };
    if publishes_main {
        connected.enable_main_publication().await;
        assert_eq!(connected.pass().await, 1);
    }
    connected
}

impl Connected {
    fn state(&self) -> &AppState {
        &self.native.state
    }

    fn git(&self, args: &[&str]) -> Option<String> {
        let output =
            run_git_output(Some(&self.fake.repository_path()), args, "read fake GitHub").unwrap();
        output
            .status
            .success()
            .then(|| String::from_utf8(output.stdout).unwrap())
    }

    fn file(&self, commit: &str, path: &str) -> Option<String> {
        self.git(&["show", &format!("{commit}:{path}")])
    }

    fn descends(&self, ancestor: &str, commit: &str) -> bool {
        self.git(&["merge-base", "--is-ancestor", ancestor, commit])
            .is_some()
    }

    async fn request(&self, request_id: &str) -> Request {
        let requests = self.state().metadata.requests();
        requests.request_by_id(request_id).await.unwrap().unwrap()
    }

    async fn evaluation(&self, request_id: &str) -> RequestCheckEvaluation {
        let request = self.request(request_id).await;
        let repo = self.record().await;
        checks_view(self.state(), &repo, &request)
            .await
            .unwrap()
            .evaluation
            .unwrap()
    }

    async fn record(&self) -> scope_domain::repository::RepoRecord {
        let repositories = self.state().metadata.repositories();
        repositories
            .repository_record(TEST_REPO_ID)
            .await
            .unwrap()
            .unwrap()
    }

    async fn settle(&self) {
        self.state().check_refreshes.settled().await;
    }

    async fn pass(&self) -> usize {
        self.settle().await;
        push_pass(self.state(), unix_now()).await
    }

    async fn enable_main_publication(&self) {
        let body = Some(json!({ "enabled": true }));
        let enabled = github_api(self.state(), "PUT", "/main-publication", &owner(), body).await;
        assert_eq!(enabled.status(), StatusCode::OK);
    }

    async fn push_file(&self, (view, bearer): (&str, &str), path: &str, contents: &[u8]) {
        let ops = [upsert(path, contents)];
        self.native
            .push(view, bearer, &ops, vec![upload(contents)])
            .await;
    }

    async fn report(&self, tested_oid: &str, conclusion: &str) {
        let run = check_run(1, REQUIRED_CHECK, tested_oid, Some(conclusion));
        self.fake.report_check_runs(tested_oid, vec![run]);
        let subject = json!({ "id": 1, "head_sha": tested_oid });
        deliver_event(
            self.state(),
            "check_run",
            "completed",
            GITHUB_REPOSITORY_ID,
            subject,
        )
        .await;
    }

    async fn checks(&self, request_id: &str) -> serde_json::Value {
        checks(self.state(), request_id, &owner()).await
    }

    async fn approve(&self, request_id: &str, head_oid: &str) {
        let uri = routes::repo_request_checks_approve(TEST_REPO_OWNER, TEST_REPO_NAME, request_id);
        let body = json!({ "expected_head_oid": head_oid });
        self.native
            .json_ok("POST", &uri, &owner(), Some(body))
            .await;
    }
}

fn is_git_oid(oid: &str) -> bool {
    oid.len() == 40 && oid.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_main_publishes_exported_commits_that_fast_forward_github_main() {
    let github = connected(&[], false).await;
    assert_eq!(github.pass().await, 0);
    assert_eq!(github.fake.branch_head("main"), None);
    github.enable_main_publication().await;
    assert_eq!(github.pass().await, 1);
    let first = github.fake.branch_head("main").unwrap();
    assert!(is_git_oid(&first));
    let readme = String::from_utf8(README.to_vec()).unwrap();
    assert_eq!(github.file(&first, "README.md"), Some(readme));
    let key = String::from_utf8(KEY.to_vec()).unwrap();
    assert_eq!(github.file(&first, "secret/key.txt"), Some(key));

    let mut previous = first;
    for round in 0..3 {
        let path = format!("/docs/{round}.md");
        let contents = format!("round {round}\n").into_bytes();
        github
            .push_file(("public", &member()), &path, &contents)
            .await;
        assert_eq!(github.pass().await, 1);
        let head = github.fake.branch_head("main").unwrap();
        assert_ne!(head, previous);
        assert!(github.descends(&previous, &head));
        let published = github.file(&head, path.trim_start_matches('/'));
        assert_eq!(published, Some(format!("round {round}\n")));
        previous = head;
    }
    let record = github.record().await;
    let exported = github_export::export_main(github.state(), &record, GITHUB_REPOSITORY_ID)
        .await
        .unwrap();
    assert_eq!(exported.main_oid(), Some(&previous));

    let request_id = github
        .native
        .start_request_id(&owner(), "landed", "private")
        .await;
    let landed = github
        .native
        .revise_files(
            ("private", &owner()),
            &request_id,
            &[("/docs/landed.md", b"landed\n")],
        )
        .await;
    assert_eq!(github.pass().await, 1);
    let branch = format!("scope/requests/{request_id}");
    assert!(github.fake.branch_head(&branch).is_some());
    let (status, merged) = github.native.submit_and_merge(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(github.pass().await, 2);
    assert_eq!(github.fake.branch_head(&branch), None);
    let head = github.fake.branch_head("main").unwrap();
    assert!(github.descends(&previous, &head));
    assert_eq!(
        github.file(&head, "docs/landed.md"),
        Some("landed\n".to_string())
    );
    assert_ne!(head, landed.head_oid);
    let latest =
        github_json(github.state(), "GET", "").await["connection"]["main_publication"]["latest"]
            .clone();
    assert_eq!(latest["state"], "succeeded");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_main_publication_squashes_history_pruned_since_its_last_publication() {
    let github = connected(&[], true).await;
    let first = github.fake.branch_head("main").unwrap();
    let rounds: [(&str, &[u8]); 2] = [("/a.md", b"a\n"), ("/b.md", b"b\n")];
    for (path, contents) in rounds {
        github
            .push_file(("public", &member()), path, contents)
            .await;
    }
    assert!(github.native.prune_public().await.floor_seq > 0);
    assert!(github.pass().await >= 1);
    let squashed = github.fake.branch_head("main").unwrap();
    let parent = github.git(&["rev-parse", &format!("{squashed}^")]);
    assert_eq!(parent.map(|oid| oid.trim().to_string()), Some(first));
    assert_eq!(github.file(&squashed, "a.md"), Some("a\n".to_string()));
    assert_eq!(github.file(&squashed, "b.md"), Some("b\n".to_string()));
    github
        .push_file(("public", &member()), "/c.md", b"c\n")
        .await;
    assert_eq!(github.pass().await, 1);
    let next = github.fake.branch_head("main").unwrap();
    let parent = github.git(&["rev-parse", &format!("{next}^")]);
    assert_eq!(parent.map(|oid| oid.trim().to_string()), Some(squashed));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_full_view_requests_test_their_exported_commit_on_github_and_clean_up_after_merge() {
    let github = connected(&[REQUIRED_CHECK], true).await;
    let published = github.fake.branch_head("main").unwrap();
    let request_id = github
        .native
        .start_request_id(&owner(), "carried", "private")
        .await;
    let revised = github
        .native
        .revise_files(
            ("private", &owner()),
            &request_id,
            &[("/docs/ci.md", b"ci\n")],
        )
        .await;
    github.native.submit(&owner(), &request_id).await;
    let evaluation = github.evaluation(&request_id).await;
    assert!(evaluation.asks_github(), "{evaluation:?}");
    assert_eq!(evaluation.head_oid, revised.head_oid);
    assert_ne!(evaluation.tested_oid, revised.head_oid);
    assert!(is_git_oid(&evaluation.tested_oid));
    assert!(evaluation.check_commit_base.is_none());
    assert_eq!(evaluation.changes_github_workflows, Some(false));

    github
        .push_file(("public", &member()), "/unrelated.md", b"unrelated\n")
        .await;
    assert_eq!(github.pass().await, 2);
    let branch = format!("scope/requests/{request_id}");
    assert_eq!(
        github.fake.branch_head(&branch),
        Some(evaluation.tested_oid.clone())
    );
    assert!(github.descends(&published, &evaluation.tested_oid));
    assert_eq!(
        github.file(&evaluation.tested_oid, "docs/ci.md"),
        Some("ci\n".to_string())
    );
    assert_eq!(github.evaluation(&request_id).await.id, evaluation.id);
    assert_eq!(github.checks(&request_id).await["outcome"], "pending");

    github.report(&evaluation.tested_oid, "success").await;
    assert_eq!(github.checks(&request_id).await["outcome"], "clear");
    let (status, merged) = github.native.merge_request(&request_id).await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    assert_eq!(github.pass().await, 2);
    let main = github.fake.branch_head("main").unwrap();
    assert_eq!(github.file(&main, "docs/ci.md"), Some("ci\n".to_string()));
    assert_eq!(github.fake.branch_head(&branch), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_public_requests_test_a_check_commit_on_full_main_and_renew_it() {
    let github = connected(&[REQUIRED_CHECK], true).await;
    let request_id = github
        .native
        .start_request_id(&member(), "contribution", "public")
        .await;
    let revised = github
        .native
        .revise_files(
            ("public", &member()),
            &request_id,
            &[("/README.md", b"one\n2\nthree\n")],
        )
        .await;
    github.native.submit(&member(), &request_id).await;
    let awaiting = github.evaluation(&request_id).await;
    assert!(awaiting.awaits_approval(), "{awaiting:?}");
    let base = awaiting.check_commit_base.clone().unwrap();
    let store = github.state().metadata.native_vcs();
    let main = store.main_state(TEST_REPO_ID).await.unwrap().unwrap();
    assert_eq!(base.canonical_main_oid, main.main_oid);
    github.approve(&request_id, &revised.head_oid).await;
    assert_eq!(github.pass().await, 1);
    let branch = format!("scope/requests/{request_id}");
    let tested = github.fake.branch_head(&branch).unwrap();
    assert_eq!(tested, awaiting.tested_oid);
    let key = String::from_utf8(KEY.to_vec()).unwrap();
    assert_eq!(github.file(&tested, "secret/key.txt"), Some(key));
    assert_eq!(
        github.file(&tested, "README.md"),
        Some("one\n2\nthree\n".to_string())
    );

    github
        .push_file(("private", &owner()), "/secret/two.txt", b"private two\n")
        .await;
    let renewed = github.evaluation(&request_id).await;
    assert_ne!(renewed.tested_oid, tested);
    let moved = store.main_state(TEST_REPO_ID).await.unwrap().unwrap();
    let renewed_base = renewed.check_commit_base.clone().unwrap();
    assert_eq!(renewed_base.canonical_main_oid, moved.main_oid);
    assert_eq!(github.pass().await, 2);
    assert_eq!(github.fake.branch_head(&branch), Some(renewed.tested_oid));

    github
        .push_file(("private", &owner()), "/README.md", b"one\nTWO\nthree\n")
        .await;
    let conflict = github.evaluation(&request_id).await;
    assert_eq!(
        conflict.message.as_deref(),
        Some(PRIVATE_CODE_CONFLICT_MESSAGE)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_check_commits_are_withheld_from_public_github_repositories() {
    let github = connected(&[REQUIRED_CHECK], false).await;
    let mut public = github_repository(GITHUB_REPOSITORY_ID, GITHUB_FULL_NAME);
    public["private"] = json!(false);
    *github.fake.installation_repositories.lock().unwrap() = vec![(INSTALLATION_ID, public)];
    let request_id = github
        .native
        .start_request_id(&member(), "withheld", "public")
        .await;
    let revised = github
        .native
        .revise_files(
            ("public", &member()),
            &request_id,
            &[("/docs/public.md", b"public\n")],
        )
        .await;
    github.native.submit(&member(), &request_id).await;
    github.approve(&request_id, &revised.head_oid).await;
    assert_eq!(github.pass().await, 1);
    let branch = format!("scope/requests/{request_id}");
    assert_eq!(github.fake.branch_head(&branch), None);
    let held = github.checks(&request_id).await;
    assert_eq!(held["github_push"]["state"], "failed");
    assert_eq!(held["message"], PRIVATE_REQUESTS_WITHHELD_MESSAGE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_requests_read_workflow_changes_and_the_check_catalog_from_native_main() {
    let github = connected(&[REQUIRED_CHECK], false).await;
    github
        .push_file(("private", &owner()), "/.github/workflows/ci.yml", WORKFLOW)
        .await;
    let listed = github_json(github.state(), "GET", "/checks").await;
    let names = listed["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|check| check["name"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert!(names.contains(&"test".to_string()), "{listed}");
    assert_eq!(
        listed["workflows"][0]["path"], ".github/workflows/ci.yml",
        "{listed}"
    );

    for (name, path, changes) in [
        ("workflow", "/.github/workflows/ci.yml", true),
        ("docs", "/docs/plain.md", false),
    ] {
        let request_id = github
            .native
            .start_request_id(&owner(), name, "private")
            .await;
        github
            .native
            .revise_files(("private", &owner()), &request_id, &[(path, b"changed\n")])
            .await;
        let evaluation = github.evaluation(&request_id).await;
        assert_eq!(evaluation.changes_github_workflows, Some(changes), "{path}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_check_recovery_evaluates_requests_that_lost_their_evaluation() {
    let github = connected(&[REQUIRED_CHECK], false).await;
    let request_id = github
        .native
        .start_request_id(&owner(), "recovered", "private")
        .await;
    github
        .native
        .revise_files(
            ("private", &owner()),
            &request_id,
            &[("/docs/recovered.md", b"recovered\n")],
        )
        .await;
    github.settle().await;
    let requests = github.state().metadata.requests();
    let recovering =
        |requests: Vec<Request>| requests.iter().any(|request| request.id == request_id);
    assert!(!recovering(
        requests
            .requests_needing_check_recovery(None, 100)
            .await
            .unwrap()
    ));
    let evaluation = github.evaluation(&request_id).await;
    requests
        .forget_request_check_evaluation(&request_id, &evaluation.id)
        .await
        .unwrap();
    assert!(recovering(
        requests
            .requests_needing_check_recovery(None, 100)
            .await
            .unwrap()
    ));
    let mut cursor = Default::default();
    assert!(
        reconcile_request_checks_once(github.state(), &mut cursor)
            .await
            .unwrap()
            >= 1
    );
    let request = github.request(&request_id).await;
    let recorded = requests
        .request_check_evaluation(&request_id, request.head_oid().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(recorded.tested_oid, evaluation.tested_oid);
    assert!(!recovering(
        requests
            .requests_needing_check_recovery(None, 100)
            .await
            .unwrap()
    ));
    let uri = request_uri(&request_id, "");
    github.native.json_ok("GET", &uri, &owner(), None).await;
}

mod hardening;
