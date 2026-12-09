use super::*;
use crate::github::connection::GitHubConnection;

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
        request_checks_outcome(
            "req_1",
            HEAD,
            Some(&started),
            &RequestCheckResults {
                github: GitHubCheckResults::Connected(runs),
                withheld_from_github: Vec::new(),
                canonical_main_oid: None,
            },
        )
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
    assert_eq!(
        request_checks_outcome(
            "req_1",
            HEAD,
            Some(&started),
            &RequestCheckResults {
                github: GitHubCheckResults::Disconnected,
                withheld_from_github: Vec::new(),
                canonical_main_oid: None,
            },
        ),
        RequestChecksOutcome::ConfigurationError
    );
    let awaiting =
        RequestCheckEvaluation::awaiting_approval(&context("req_1", HEAD), vec![github("test")], 1)
            .unwrap();
    assert_eq!(
        request_checks_outcome(
            "req_1",
            HEAD,
            Some(&awaiting),
            &RequestCheckResults {
                github: GitHubCheckResults::Disconnected,
                withheld_from_github: Vec::new(),
                canonical_main_oid: None,
            },
        ),
        RequestChecksOutcome::ConfigurationError
    );
}

#[test]
fn a_request_withheld_from_a_public_github_repository_cannot_pass_and_says_why() {
    let started =
        RequestCheckEvaluation::started(&context("req_1", HEAD), vec![github("ci")], 1).unwrap();
    let mut results = RequestCheckResults {
        github: GitHubCheckResults::Connected(vec![github_run(
            HEAD,
            "ci",
            1,
            Some(GitHubCheckConclusion::Success),
        )]),
        withheld_from_github: Vec::new(),
        canonical_main_oid: None,
    };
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
    use crate::github::connection::{GitHubConnectionStatus, GitHubDisconnectReason};
    let connection = GitHubConnection {
        repository_id: "owner/repo".into(),
        installation_id: 7,
        github_repository_id: 42,
        github_full_name: "octo/repo".into(),
        connected_by: None,
        connected_at_unix: 1,
        status: GitHubConnectionStatus::Connected,
        visibility: crate::github::connection::GitHubRepositoryVisibility::Private,
        review_bots: Default::default(),
        publishes_main: false,
    };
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
fn a_merged_carrier_closes_only_once_scope_main_is_published_and_github_main_lacks_its_head() {
    use crate::github::connection::{GitHubConnectionStatus, GitHubRepositoryVisibility};
    let connection = GitHubConnection {
        repository_id: "owner/repo".into(),
        installation_id: 7,
        github_repository_id: 42,
        github_full_name: "octo/repo".into(),
        connected_by: None,
        connected_at_unix: 1,
        status: GitHubConnectionStatus::Connected,
        visibility: GitHubRepositoryVisibility::Private,
        review_bots: Default::default(),
        publishes_main: true,
    };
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
    assert_eq!(
        pending(outlook(false, true, GitHubMainContainment::Lacks)),
        retarget
    );
    assert_eq!(
        pending(outlook(true, false, GitHubMainContainment::Lacks)),
        retarget
    );
    assert_eq!(
        pending(outlook(false, false, GitHubMainContainment::Contains)),
        retarget
    );
    assert_eq!(
        pending(outlook(false, false, GitHubMainContainment::Unknown)),
        retarget
    );
    assert_eq!(
        outlook(false, false, GitHubMainContainment::Lacks),
        Some(GitHubMergeOutlook::Never {
            close: GitHubPullRequestStep::Close { number: 5 },
        })
    );
}
