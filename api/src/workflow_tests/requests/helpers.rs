use super::*;
use scope_domain::requests::{
    RecordWorkingRequestUploadInput, RequestActorRole, StartRequestInput,
};
use scope_domain::views::ViewId;

pub(crate) async fn create_owner_request(state: &AppState, request_id: &str, head_oid: &str) {
    create_owner_request_at(state, request_id, head_oid, 2).await;
}

pub(super) async fn create_owner_request_at(
    state: &AppState,
    request_id: &str,
    head_oid: &str,
    created_at_unix: u64,
) {
    create_request(
        state,
        request_id,
        test_owner_id(),
        view("private"),
        head_oid,
        created_at_unix,
    )
    .await;
}

pub(crate) async fn create_public_request(
    state: &AppState,
    request_id: &str,
    author_user_id: String,
    head_oid: &str,
) {
    create_request(
        state,
        request_id,
        author_user_id,
        view("public"),
        head_oid,
        2,
    )
    .await;
}

pub(crate) async fn start_private_request(
    state: &AppState,
    name: &str,
    base: Option<serde_json::Value>,
) -> String {
    start_private_request_resolving(state, name, base, &[]).await
}

pub(crate) async fn start_private_request_resolving(
    state: &AppState,
    name: &str,
    base: Option<serde_json::Value>,
    resolves: &[&str],
) -> String {
    let body = serde_json::json!({
        "name": name, "title": name, "view": "private", "base": base, "resolves": resolves
    });
    state
        .post("/v1/repos/owner/repo/requests", &bearer_header(), body)
        .ok()
        .await["request"]["id"]
        .as_str()
        .unwrap()
        .to_string()
}

pub(crate) async fn open_asked_request(state: &AppState) {
    state
        .metadata
        .requests()
        .open_request_from_ask(scope_postgres::db::OpenRequestFromAskCommand {
            input: scope_domain::requests::OpenRequestFromAskInput {
                id: "req_asked".to_string(),
                repo_id: TEST_REPO_ID.to_string(),
                title: "Login times out after 30 seconds".to_string(),
                ask: scope_domain::requests::RequestAsk {
                    number: 0,
                    origin: scope_domain::requests::RequestAskOrigin::GitHubIssue {
                        github_account_id: 7,
                        github_issue_number: 142,
                        source_url: "https://github.com/owner/repo/issues/142".to_string(),
                    },
                    text_markdown: "Sign-in gives up before the server answers.".to_string(),
                    asked_at_unix: 1,
                },
                view: view("public"),
                event_id: "event_req_asked_started".to_string(),
                now_unix: 2,
            },
            asker: scope_domain::github::account::GitHubAccount::new(
                7,
                "tomasz-k",
                scope_domain::github::account::GitHubAccountType::User,
                None,
            )
            .unwrap(),
        })
        .await
        .unwrap();
}

pub(crate) async fn start_test_request(
    state: &AppState,
    request_id: &str,
    author_user_id: &str,
    view: ViewId,
    (base_oid, now_unix): (&str, u64),
) {
    let (author_role, title) = if author_user_id == test_owner_id() {
        (RequestActorRole::Owner, "Owner request")
    } else {
        (RequestActorRole::Public, "Public request")
    };
    let input = StartRequestInput {
        base: scope_domain::requests::RequestBase::Main {
            review_base_oid: base_oid.to_string(),
        },
        id: request_id.to_string(),
        repo_id: TEST_REPO_ID.to_string(),
        name: request_id.replace('_', "-"),
        author_user_id: author_user_id.to_string(),
        title: Some(title.to_string()),
        description_markdown: None,
        author_role,
        author_view: ViewId::parse("private").unwrap(),
        view,
        main_ancestor_oid: base_oid.to_string(),
        event_id: format!("event_{request_id}_started"),
        now_unix,
    };
    state
        .metadata
        .requests()
        .start_request(input)
        .await
        .unwrap();
}

async fn create_request(
    state: &AppState,
    request_id: &str,
    author_user_id: String,
    view: ViewId,
    head_oid: &str,
    created_at_unix: u64,
) {
    let base = (REQUEST_HEAD, created_at_unix);
    start_test_request(state, request_id, &author_user_id, view, base).await;
    state
        .metadata
        .requests()
        .record_working_request_upload(RecordWorkingRequestUploadInput {
            request_id: request_id.to_string(),
            actor_user_id: author_user_id,
            expected_old_head_oid: None,
            new_head_oid: head_oid.to_string(),
            now_unix: created_at_unix + 1,
        })
        .await
        .unwrap();
}

pub(crate) async fn open_fixture(
    state: &AppState,
    request_id: &str,
    submitted_at_unix: u64,
    title: &str,
    description: &str,
) {
    state
        .metadata
        .requests()
        .mutate_request_for_tests(request_id, |request| {
            request.title = title.to_string();
            request.description_markdown = description.to_string();
            request.lifecycle = scope_domain::requests::RequestLifecycle {
                submitted_at_unix: Some(submitted_at_unix),
                ..request.lifecycle.clone()
            };
            request.updated_at_unix = submitted_at_unix;
        })
        .await
        .unwrap();
}

pub(crate) async fn closed_fixture(
    state: &AppState,
    request_id: &str,
    submitted_at_unix: u64,
    closed_at_unix: u64,
    title: &str,
    description: &str,
) {
    state
        .metadata
        .requests()
        .mutate_request_for_tests(request_id, |request| {
            request.title = title.to_string();
            request.description_markdown = description.to_string();
            request.lifecycle = scope_domain::requests::RequestLifecycle {
                submitted_at_unix: Some(submitted_at_unix),
                closed_at_unix: Some(closed_at_unix),
                closed_by_user_id: Some(test_owner_id()),
                ..request.lifecycle.clone()
            };
            request.updated_at_unix = closed_at_unix;
        })
        .await
        .unwrap();
}
