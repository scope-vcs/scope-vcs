use super::*;
use crate::runtime_budgets::RuntimeBudgets;

const WORKFLOW: &[u8] = b"on: [push]\njobs:\n  test:\n    runs-on: ubuntu-latest\n";

#[tokio::test]
async fn a_person_gets_one_checks_list_at_a_time() {
    let (mut native, _fake) = connected_native(&[]).await;
    native.state.runtime_budgets = Arc::new(RuntimeBudgets::without_waiting());
    native.app = router(native.state.clone());
    let files = [("/.github/workflows/ci.yml", WORKFLOW)];
    native.push_files("private", &owner(), &files).await;
    let uri = format!("/v1/repos/{TEST_REPO_OWNER}/{TEST_REPO_NAME}/github/checks");
    let list = || native.app.get(&uri, &owner());

    let unread = list().send().await;
    assert_eq!(unread.status(), StatusCode::OK);
    assert_eq!(list().status().await, StatusCode::TOO_MANY_REQUESTS);
    let budgets = &native.state.runtime_budgets;
    assert!(budgets.admit_check_list("someone else").await.is_ok());

    let read = axum::body::to_bytes(unread.into_body(), usize::MAX).await;
    let read: serde_json::Value = serde_json::from_slice(&read.unwrap()).unwrap();
    assert_eq!(read["checks"][0]["name"], "test");
    assert_eq!(read.get("incomplete"), None);
    assert_eq!(list().ok().await, read);
}

#[tokio::test]
async fn a_checks_list_says_when_workflow_files_were_left_out() {
    let (native, _fake) = connected_native(&[]).await;
    let largest = [WORKFLOW, "#".repeat(500 * 1024).as_bytes()].concat();
    let files = (0..9)
        .map(|index| (format!("/.github/workflows/{index}.yml"), &largest[..]))
        .collect::<Vec<_>>();
    let files = files.iter().map(|(path, file)| (path.as_str(), *file));
    native
        .push_files("private", &owner(), &files.collect::<Vec<_>>())
        .await;
    let uri = format!("/v1/repos/{TEST_REPO_OWNER}/{TEST_REPO_NAME}/github/checks");
    let list = native.app.get(&uri, &owner()).ok().await;
    assert_eq!(list["incomplete"], true);
    assert_eq!(list["workflows"].as_array().unwrap().len(), 8);
}
