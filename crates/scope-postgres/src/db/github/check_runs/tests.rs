use super::*;
use crate::db::requests::tests::{postgres_store, start_public_request};
use scope_domain::requests::GitHubCheckStatus;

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
        let commit = GitHubCheckCommit {
            repo_id: REPO.into(),
            github_repository_id: repository,
            commit_oid: commit_oid.clone(),
        };
        let runs: Vec<_> = runs
            .into_iter()
            .map(|(id, name)| run(id, commit_oid, name))
            .collect();
        let read = requests.start_github_check_read(&commit).await.unwrap();
        requests
            .apply_github_check_read(&commit, read, 100, &runs)
            .await
            .unwrap()
            .unwrap();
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
