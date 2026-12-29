use super::super::fake_github::{
    PULL_RATE_LIMIT_RESET,
    issues::{FakeAuthor, comment_body, github_user},
    rate_limited,
};
use super::*;
use crate::use_cases::github::issue_imports::import_due_github_issues;
use axum::{Json, response::IntoResponse};
use scope_api_contract::routes::repo_request_action;
use scope_domain::requests::github_issue_comment_client_id;
use serde_json::{Value, json};

async fn connected() -> (AppState, Arc<FakeGitHub>) {
    let mut state = test_state_with_readme().await;
    cache_test_jwks(&state);
    let fake = connect_github(&mut state, &[]).await;
    (state, fake)
}

async fn start_import(state: &AppState) {
    let body = json!({ "view": "private" }).to_string();
    let uri = format!("/v1/repos/{TEST_REPO_ID}/github/issue-import");
    state
        .post(uri, &bearer_header(), Some(body.as_str()))
        .ok()
        .await;
}

async fn import_pass(state: &AppState, now_unix: u64) -> usize {
    import_due_github_issues(state, now_unix).await.unwrap()
}

async fn progress(state: &AppState) -> (String, u64, u64) {
    let uri = format!("/v1/repos/{TEST_REPO_ID}/github");
    let import = state.get(uri, &bearer_header()).ok().await["issue_import"].clone();
    let count = |name: &str| import[name].as_u64().unwrap();
    (
        import["state"].as_str().unwrap().to_string(),
        count("imported_count"),
        count("skipped_count"),
    )
}

async fn request_of(state: &AppState, issue_number: u64) -> Option<ScopeRequest> {
    let requests = state.metadata.requests();
    requests
        .request_by_github_issue_number(TEST_REPO_ID, issue_number)
        .await
        .unwrap()
}

async fn discussions(state: &AppState, issue_number: u64) -> Vec<Value> {
    let request = request_of(state, issue_number).await.unwrap();
    let route = repo_request_action(TEST_REPO_OWNER, TEST_REPO_NAME, &request.id, "timeline");
    let timeline = state.get(route, &bearer_header()).ok().await;
    timeline["discussions"].as_array().unwrap().clone()
}

fn differing_authors() -> Vec<FakeAuthor> {
    let picture = "https://avatars.githubusercontent.com/in/9?v=4";
    let bot = |id: u64, rest_login: &str, graphql_login: &str| FakeAuthor {
        rest: json!({ "id": id, "login": rest_login, "type": "Bot", "avatar_url": picture }),
        graphql: json!({
            "__typename": "Bot", "login": graphql_login, "databaseId": id, "avatarUrl": picture,
        }),
    };
    vec![
        github_user(6, "octocat"),
        bot(9, "stale[bot]", "stale"),
        bot(10, "Copilot", "copilot-swe-agent"),
        FakeAuthor {
            rest: github_user(10137, "ghost").rest,
            graphql: Value::Null,
        },
        FakeAuthor {
            rest: json!({ "id": 8, "login": "moved", "type": "Mannequin", "avatar_url": null }),
            graphql: json!({
                "__typename": "Mannequin", "avatarUrl": picture,
                "login": "0799e2c7-0b30-490c-98ff-4b4ae629f16a",
            }),
        },
    ]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn issues_read_together_keep_every_comment_and_the_names_github_shows() {
    let (state, fake) = connected().await;
    let mut names = Vec::new();
    for author in differing_authors() {
        names.push((
            author.rest["login"].clone(),
            author.rest["avatar_url"].clone(),
        ));
        fake.issues.open("One comment", vec![author]);
    }
    let many = (0..3).map(|_| github_user(6, "octocat"));
    fake.issues.open("A comment is left out", many.collect());
    *fake.issues.hidden_from_graphql.lock().unwrap() = Some((6, 1));
    fake.issues.open("Nobody answered", Vec::new());

    start_import(&state).await;
    assert_eq!(import_pass(&state, unix_now()).await, 1);

    assert_eq!(progress(&state).await, ("succeeded".to_string(), 7, 0));
    for (issue, (login, avatar_url)) in (1..).zip(&names) {
        let discussions = discussions(&state, issue).await;
        assert_eq!(discussions.len(), 1);
        let account = &discussions[0]["author"]["account"];
        assert_eq!(&account["login"], login);
        assert_eq!(&account["avatar_url"], avatar_url);
    }
    let bodies = discussions(&state, 6).await;
    let bodies = bodies
        .iter()
        .map(|it| it["body_markdown"].as_str().unwrap());
    assert_eq!(
        bodies.collect::<Vec<_>>(),
        [2, 1, 0].map(|index| comment_body(6, index))
    );
    assert!(discussions(&state, 7).await.is_empty());
    assert_eq!(*fake.issues.graphql_reads.lock().unwrap(), [6]);
    assert_eq!(*fake.issues.single_reads.lock().unwrap(), [3, 4, 5, 6]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rate_limited_answer_pauses_the_import_and_a_partial_one_loses_nothing() {
    let (state, fake) = connected().await;
    for _ in 0..3 {
        fake.issues
            .open("Commented", vec![github_user(6, "octocat")]);
    }
    let limited =
        json!({ "errors": [{ "type": "RATE_LIMITED", "message": "API rate limit exceeded" }] });
    let mut limited = Json(limited).into_response();
    let headers = rate_limited(StatusCode::OK, PULL_RATE_LIMIT_RESET);
    limited.headers_mut().extend(headers.headers().clone());
    let partial = json!({
        "data": { "repository": { "i1": { "comments": { "nodes": [] } }, "i2": null, "i3": null } },
        "errors": [{ "message": "Something went wrong while executing your query." }],
    });
    fake.issues
        .graphql_answers
        .lock()
        .unwrap()
        .extend([limited, Json(partial).into_response()]);

    start_import(&state).await;
    assert_eq!(import_pass(&state, unix_now()).await, 1);
    assert_eq!(progress(&state).await, ("queued".to_string(), 0, 0));
    assert_eq!(import_pass(&state, PULL_RATE_LIMIT_RESET - 1).await, 0);
    assert!(fake.issues.single_reads.lock().unwrap().is_empty());

    fake.client_clock_unix
        .store(PULL_RATE_LIMIT_RESET, Ordering::SeqCst);
    assert_eq!(import_pass(&state, PULL_RATE_LIMIT_RESET).await, 1);
    assert_eq!(progress(&state).await, ("succeeded".to_string(), 3, 0));
    for issue in 1..=3 {
        assert_eq!(discussions(&state, issue).await.len(), 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_issue_that_cannot_be_saved_keeps_its_neighbours_and_a_retry_adds_nothing() {
    let (state, fake) = connected().await;
    for title in ["First", "Bad \0 title", "Third"] {
        fake.issues.open(
            title,
            vec![github_user(6, "octocat"), github_user(7, title)],
        );
    }
    start_import(&state).await;
    for now_unix in [unix_now(), PULL_RATE_LIMIT_RESET] {
        assert_eq!(import_pass(&state, now_unix).await, 1);
        assert_eq!(progress(&state).await, ("queued".to_string(), 2, 0));
        assert!(request_of(&state, 2).await.is_none());
        let mut numbers = Vec::new();
        for issue in [1, 3] {
            let request = request_of(&state, issue).await.unwrap();
            numbers.push(request.ask.unwrap().number);
            let discussions = discussions(&state, issue).await;
            let ids = [1, 0].map(|index| github_issue_comment_client_id(issue * 1_000 + index));
            assert_eq!(discussions.len(), ids.len());
            for (discussion, id) in discussions.iter().zip(ids) {
                assert_eq!(discussion["client_discussion_id"], id);
            }
        }
        assert_eq!(numbers[1], numbers[0] + 1);
    }
}
