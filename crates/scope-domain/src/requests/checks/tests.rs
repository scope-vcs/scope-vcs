use super::*;
use crate::github::connection::{
    GitHubConnection, GitHubConnectionStatus, GitHubDisconnectReason, GitHubRepositoryVisibility,
};
use crate::views::Views;

fn context(request_id: impl Into<String>, head_oid: impl Into<String>) -> RequestCheckContext {
    RequestCheckContext::new(request_id, "revision_1", head_oid, 1, "f".repeat(40)).unwrap()
}

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OLD_HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn github(name: &str) -> RequestCheck {
    RequestCheck {
        name: name.to_string(),
    }
}

fn github_run(
    commit_oid: &str,
    name: &str,
    id: u64,
    conclusion: Option<GitHubCheckConclusion>,
) -> GitHubCheckRun {
    GitHubCheckRun {
        commit_oid: commit_oid.to_string(),
        name: name.to_string(),
        github_check_run_id: id,
        status: if conclusion.is_some() {
            GitHubCheckStatus::Completed
        } else {
            GitHubCheckStatus::InProgress
        },
        conclusion,
        details_url: Some(format!("https://github.com/owner/repo/runs/{id}")),
        check_suite_id: Some(id),
    }
}

fn results(github: GitHubCheckResults) -> RequestCheckResults {
    RequestCheckResults {
        github,
        withheld_from_github: Vec::new(),
        canonical_main_oid: None,
    }
}

fn connection(publishes_main: bool) -> GitHubConnection {
    GitHubConnection {
        repository_id: "owner/repo".into(),
        installation_id: 7,
        github_repository_id: 42,
        github_full_name: "octo/repo".into(),
        connected_by: None,
        connected_at_unix: 1,
        status: GitHubConnectionStatus::Connected,
        visibility: GitHubRepositoryVisibility::Private,
        review_bots: Default::default(),
        publishes_main,
    }
}

#[test]
fn approval_starts_waiting_checks_once() {
    let mut evaluation = RequestCheckEvaluation::awaiting_approval(
        &context("req_1", HEAD),
        vec![github("ci / test"), github("ci / lint")],
        10,
    )
    .unwrap();
    assert!(evaluation.awaits_approval());
    assert!(evaluation.approve(9).is_err());
    evaluation.approve(11).unwrap();
    assert_eq!(evaluation.state, RequestCheckEvaluationState::Started);
    assert_eq!(evaluation.updated_at_unix, 11);
    assert_eq!(evaluation.tested_oid, HEAD);
    assert!(evaluation.approve(12).is_err());
    assert!(RequestCheckEvaluation::started(&context("req_1", HEAD), vec![], 1).is_err());
    assert!(RequestCheckEvaluation::awaiting_approval(&context("req_1", HEAD), vec![], 1).is_err());
    assert!(
        RequestCheckEvaluation::started(&context("req_1", HEAD), vec![github(" ")], 1).is_err()
    );
}

#[test]
fn the_latest_github_run_on_the_tested_commit_decides_each_required_name() {
    let started = RequestCheckEvaluation::started(
        &context("req_1", HEAD),
        vec![github("test"), github("lint")],
        1,
    )
    .unwrap();
    let outcome = |runs: Vec<GitHubCheckRun>| {
        let results = results(GitHubCheckResults::Connected(runs));
        request_checks_outcome("req_1", HEAD, Some(&started), &results)
    };
    let success = Some(GitHubCheckConclusion::Success);
    let failure = Some(GitHubCheckConclusion::Failure);

    assert_eq!(
        outcome(vec![github_run(HEAD, "test", 1, success)]),
        RequestChecksOutcome::Pending
    );
    assert_eq!(
        outcome(vec![
            github_run(HEAD, "test", 1, failure),
            github_run(HEAD, "test", 2, success),
            github_run(HEAD, "lint", 3, success),
        ]),
        RequestChecksOutcome::Clear
    );
    assert_eq!(
        outcome(vec![
            github_run(HEAD, "test", 5, failure),
            github_run(HEAD, "test", 4, success),
            github_run(HEAD, "lint", 3, success),
        ]),
        RequestChecksOutcome::Failed
    );
    assert_eq!(
        outcome(vec![
            github_run(HEAD, "test", 1, success),
            github_run(HEAD, "test", 2, None),
            github_run(HEAD, "lint", 3, success),
        ]),
        RequestChecksOutcome::Pending
    );
    assert_eq!(
        outcome(vec![
            github_run(OLD_HEAD, "test", 1, success),
            github_run(OLD_HEAD, "lint", 2, success),
            github_run(HEAD, "lint", 3, success),
        ]),
        RequestChecksOutcome::Pending
    );
    let awaiting =
        RequestCheckEvaluation::awaiting_approval(&context("req_1", HEAD), vec![github("test")], 1)
            .unwrap();
    let disconnected = results(GitHubCheckResults::Disconnected);
    for evaluation in [&started, &awaiting] {
        assert_eq!(
            request_checks_outcome("req_1", HEAD, Some(evaluation), &disconnected),
            RequestChecksOutcome::ConfigurationError
        );
    }
}

#[test]
fn a_request_withheld_from_a_public_github_repository_cannot_pass_and_says_why() {
    let started =
        RequestCheckEvaluation::started(&context("req_1", HEAD), vec![github("ci")], 1).unwrap();
    let success = Some(GitHubCheckConclusion::Success);
    let mut results = results(GitHubCheckResults::Connected(vec![github_run(
        HEAD, "ci", 1, success,
    )]));
    assert_eq!(
        request_checks_outcome("req_1", HEAD, Some(&started), &results),
        RequestChecksOutcome::Clear
    );
    results.withheld_from_github = vec!["req_1".into()];
    assert_eq!(
        request_checks_outcome("req_1", HEAD, Some(&started), &results),
        RequestChecksOutcome::ConfigurationError
    );
    assert_eq!(
        request_checks_message(&started, &results, None, 0).as_deref(),
        Some(PRIVATE_REQUESTS_WITHHELD_MESSAGE)
    );
}

#[test]
fn a_push_is_revoked_by_a_disconnect_or_a_reconnect_elsewhere() {
    let connection = connection(false);
    let destination = GitHubPushDestination::of(&connection);
    assert!(destination.is_connected_through(&connection));
    for changed in [
        GitHubConnection {
            github_repository_id: 43,
            ..connection.clone()
        },
        GitHubConnection {
            installation_id: 8,
            ..connection.clone()
        },
        GitHubConnection {
            status: GitHubConnectionStatus::Disconnected {
                reason: GitHubDisconnectReason::AppUninstalled,
                at_unix: 2,
            },
            ..connection
        },
    ] {
        assert!(!destination.is_connected_through(&changed));
    }
}

#[test]
fn paths_under_or_replacing_github_workflows_are_workflow_changes() {
    assert!(changes_github_workflows([
        "/src/main.rs",
        "/.github/workflows/ci.yml"
    ]));
    assert!(changes_github_workflows([".github/workflows/nested/x.yml"]));
    assert!(changes_github_workflows(["/.github/workflows"]));
    assert!(changes_github_workflows(["/.github"]));
    assert!(!changes_github_workflows([
        "/.github/dependabot.yml",
        "/docs/.github/workflows/ci.yml",
        "/.githubx",
        "/.github/workflowsx"
    ]));
}

#[test]
fn paths_touching_build_and_install_scripts_are_detected() {
    for path in [
        "/build.rs",
        "/crates/app/build.rs",
        "/Cargo.toml",
        "/.cargo/config.toml",
        "/app/.cargo/config.toml",
        "/app/.cargo/config",
        "/web/package.json",
        "/.github/actions/setup/action.yml",
        "/Makefile",
        "/Dockerfile.prod",
        "/scripts/test.py",
        "/tools/release.sh",
    ] {
        assert!(changes_build_scripts([path]), "expected match for {path}");
    }
    assert!(!changes_build_scripts([
        "/src/lib.rs",
        "/README.md",
        "/.github/dependabot.yml",
        "/docs/build.md",
        "/web/src/package.ts",
    ]));
}

#[test]
fn deferred_check_commit_attaches_or_conflicts_only_on_approval() {
    use crate::repository::access::RepositoryAccess;
    let views = Views::builtin();
    let mut request = crate::requests::fixtures::open_request();
    request.view = views.anyone().unwrap().clone();
    let change = request.change.as_mut().unwrap();
    change.head_oid = HEAD.to_string();
    change.base = crate::requests::RequestBase::Main {
        review_base_oid: "f".repeat(40),
    };
    change.base_version = 1;
    let head = HEAD.to_string();
    let ctx = context(&request.id, &head);
    let required = vec!["ci".to_string()];
    let reviewer =
        RequestCheckReviewer::for_actor(&RepositoryAccess::full_view_reader(&views), &views)
            .unwrap();

    assert!(
        RequestCheckPlan::evaluate_github(
            &request,
            &ctx,
            &views,
            GitHubRequestChecks {
                github_repository_id: 42,
                tested: GitHubTestedCommit::DeferredCheckCommit,
                required_check_names: &required,
            },
            Some(reviewer),
            10,
        )
        .is_err()
    );

    let awaiting = RequestCheckPlan::evaluate_github(
        &request,
        &ctx,
        &views,
        GitHubRequestChecks {
            github_repository_id: 42,
            tested: GitHubTestedCommit::DeferredCheckCommit,
            required_check_names: &required,
        },
        None,
        10,
    )
    .unwrap();
    assert!(!awaiting.push_to_github);
    assert_eq!(
        awaiting.evaluation.state,
        RequestCheckEvaluationState::AwaitingApproval
    );
    assert_eq!(awaiting.evaluation.tested_oid, head);
    assert!(awaiting.evaluation.check_commit_base.is_none());

    assert!(
        RequestCheckPlan::approve(
            &request,
            &views,
            awaiting.evaluation.clone(),
            reviewer,
            None,
            20
        )
        .is_err()
    );

    let check_oid = "1".repeat(40);
    let base = CheckCommitBase::new("2".repeat(40), "3".repeat(40)).unwrap();
    let approved = RequestCheckPlan::approve(
        &request,
        &views,
        awaiting.evaluation.clone(),
        reviewer,
        Some(GitHubTestedCommit::CheckCommit {
            oid: check_oid.clone(),
            base: base.clone(),
        }),
        20,
    )
    .unwrap();
    assert!(approved.push_to_github);
    assert_eq!(
        approved.evaluation.state,
        RequestCheckEvaluationState::Started
    );
    assert_eq!(approved.evaluation.tested_oid, check_oid);
    assert_eq!(approved.evaluation.check_commit_base, Some(base));
    assert_ne!(approved.evaluation.id, awaiting.evaluation.id);

    let mut flagged = awaiting.evaluation;
    flagged.changes_github_workflows = Some(true);
    flagged.changes_build_scripts = Some(true);
    let conflict = RequestCheckPlan::approve(
        &request,
        &views,
        flagged,
        reviewer,
        Some(GitHubTestedCommit::Conflict),
        20,
    )
    .unwrap();
    assert!(!conflict.push_to_github);
    assert_eq!(
        conflict.evaluation.state,
        RequestCheckEvaluationState::ConfigurationError
    );
    assert_eq!(
        conflict.evaluation.message.as_deref(),
        Some(PRIVATE_CODE_CONFLICT_MESSAGE)
    );
    assert_eq!(conflict.evaluation.changes_github_workflows, Some(true));
    assert_eq!(conflict.evaluation.changes_build_scripts, Some(true));
}

#[test]
fn a_merged_carrier_closes_only_once_scope_main_is_published_and_github_main_lacks_its_head() {
    let connection = connection(true);
    let mut request = crate::requests::fixtures::open_request();
    request.lifecycle.merged_at_unix = Some(30);
    request.lifecycle.merged_main_oid = Some(HEAD.into());
    let carrier = GitHubPullRequest {
        request_id: request.id.clone(),
        repo_id: request.repo_id.clone(),
        destination: GitHubPushDestination::of(&connection),
        intent: GitHubPullRequestIntent::Open {
            base: "main".into(),
            head_oid: OLD_HEAD.into(),
        },
        intent_sequence: 1,
        pull_request: Some(OpenedGitHubPullRequest {
            number: 5,
            url: "https://github.com/octo/repo/pull/5".into(),
            base: "scope/requests/parent".into(),
            state: GitHubPullRequestState::Open,
            written_text: None,
        }),
        review_request: None,
        job_state: GitHubPullRequestJobState::Running,
        attempts: 0,
        last_error: None,
    };
    let outlook = |scope_push_pending, main_publication_pending, github_main| {
        carrier.github_merge_outlook(
            &request,
            Some(&connection),
            GitHubHeadRead {
                scope_push_pending,
                main_publication_pending,
                github_main,
            },
            40,
        )
    };
    let retarget = Some(GitHubPullRequestStep::Retarget {
        number: 5,
        base: "main".into(),
    });
    let pending = |outlook: Option<GitHubMergeOutlook>| match outlook {
        Some(GitHubMergeOutlook::Pending { retarget, .. }) => retarget,
        other => panic!("expected a pending merge, got {other:?}"),
    };
    for (scope_push_pending, main_publication_pending, github_main) in [
        (false, true, GitHubMainContainment::Lacks),
        (true, false, GitHubMainContainment::Lacks),
        (false, false, GitHubMainContainment::Contains),
        (false, false, GitHubMainContainment::Unknown),
    ] {
        let read = outlook(scope_push_pending, main_publication_pending, github_main);
        assert_eq!(pending(read), retarget);
    }
    assert_eq!(
        outlook(false, false, GitHubMainContainment::Lacks),
        Some(GitHubMergeOutlook::Never {
            close: GitHubPullRequestStep::Close { number: 5 },
        })
    );
}
