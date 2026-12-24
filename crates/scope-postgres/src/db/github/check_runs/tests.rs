use super::*;
use crate::db::requests::tests::{postgres_store, start_public_request};
use scope_domain::requests::{GitHubCheckConclusion, GitHubCheckStatus};

const REPO: &str = "owner/repo";

fn run(id: u64, commit_oid: &str, name: &str) -> GitHubCheckRun {
    GitHubCheckRun {
        commit_oid: commit_oid.into(),
        name: name.into(),
        github_check_run_id: id,
        status: GitHubCheckStatus::InProgress,
        conclusion: None,
        details_url: None,
        check_suite_id: None,
    }
}

fn commit(github_repository_id: u64, commit_oid: &str) -> GitHubCheckCommit {
    GitHubCheckCommit {
        repo_id: REPO.into(),
        github_repository_id,
        commit_oid: commit_oid.into(),
    }
}

async fn apply(requests: &RequestStore, commit: &GitHubCheckCommit, runs: &[GitHubCheckRun]) {
    let read = requests.start_github_check_read(commit).await.unwrap();
    requests
        .apply_github_check_read(commit, read, 100 + read, runs)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn each_requested_commit_keeps_its_newest_run_per_name() {
    let store = postgres_store();
    start_public_request(&store).await;
    let requests = store.requests();
    let [first, second, unasked] = ["a", "b", "c"].map(|digit| digit.repeat(40));
    for (repository, commit_oid, runs) in [
        (42, &first, vec![(1, "ci"), (3, "ci"), (2, "lint")]),
        (42, &second, vec![(5, "ci"), (4, "ci")]),
        (42, &unasked, vec![(6, "ci")]),
        (43, &first, vec![(7, "ci")]),
    ] {
        let runs: Vec<_> = runs
            .into_iter()
            .map(|(id, name)| run(id, commit_oid, name))
            .collect();
        apply(&requests, &commit(repository, commit_oid), &runs).await;
    }

    let asked = [second.clone(), first.clone(), second.clone()];
    let latest = latest_github_check_runs(store.db.as_ref(), REPO, 42, &asked)
        .await
        .unwrap();
    assert_eq!(
        latest,
        [
            run(3, &first, "ci"),
            run(2, &first, "lint"),
            run(5, &second, "ci"),
        ]
    );
}

#[tokio::test]
async fn a_read_replaces_only_what_changed_on_its_commit() {
    let store = postgres_store();
    let requests = store.requests();
    let [first, second] = ["a", "b"].map(|digit| digit.repeat(40));
    let first_commit = commit(42, &first);
    let stored = async |oid: &str| {
        latest_github_check_runs(store.db.as_ref(), REPO, 42, &[oid.to_string()])
            .await
            .unwrap()
    };
    let row_versions = async || {
        store
            .db
            .pg_scalar::<String>(
                "SELECT string_agg(github_check_run_id || ctid::text || updated_at_unix, ' '
                        ORDER BY github_check_run_id) FROM scope_github_check_runs",
                [],
            )
            .await
            .unwrap()
    };
    let passed = |id, name| GitHubCheckRun {
        status: GitHubCheckStatus::Completed,
        conclusion: Some(GitHubCheckConclusion::Success),
        details_url: Some("https://example.com/run".into()),
        check_suite_id: Some(9),
        ..run(id, &first, name)
    };

    let unrelated = [run(9, &second, "ci")];
    apply(&requests, &commit(42, &second), &unrelated).await;
    let started = [run(1, &first, "ci"), run(2, &first, "lint")];
    apply(&requests, &first_commit, &started).await;
    assert_eq!(stored(&first).await, started);

    let repeated_without_lint = [run(1, &first, "ci"), passed(3, "docs"), passed(1, "ci")];
    let settled = [passed(1, "ci"), passed(3, "docs")];
    apply(&requests, &first_commit, &repeated_without_lint).await;
    assert_eq!(stored(&first).await, settled);

    let before = row_versions().await;
    apply(&requests, &first_commit, &repeated_without_lint).await;
    assert_eq!(row_versions().await, before);

    let stale = requests
        .start_github_check_read(&first_commit)
        .await
        .unwrap();
    apply(&requests, &first_commit, &settled).await;
    let ignored = requests
        .apply_github_check_read(&first_commit, stale, 100, &started)
        .await
        .unwrap();
    assert_eq!(ignored, None);
    assert_eq!(stored(&first).await, settled);

    let moved_from_second = [run(9, &first, "ci")];
    apply(&requests, &first_commit, &moved_from_second).await;
    assert_eq!(stored(&first).await, moved_from_second);
    assert_eq!(stored(&second).await, []);

    apply(&requests, &commit(42, &second), &[run(4, &second, "ci")]).await;
    apply(&requests, &first_commit, &[]).await;
    assert_eq!(stored(&first).await, []);
    assert_eq!(stored(&second).await, [run(4, &second, "ci")]);
}
