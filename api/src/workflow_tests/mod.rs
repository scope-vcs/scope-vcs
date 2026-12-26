use scope_domain::views::{ViewId, ZoneId};
mod http_surface;
use crate::{
    app::router,
    auth::{clerk::*, *},
    config::*,
    git::command::*,
    state::*,
};
use axum::{
    body::{Body, to_bytes},
    http::{
        HeaderMap, Request, StatusCode,
        header::{AUTHORIZATION, CONTENT_TYPE, WWW_AUTHENTICATE},
    },
    response::Response,
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode, jwk::JwkSet};
use scope_domain::policy::{Policy, ScopePath};
use scope_domain::{
    account::UserAccount,
    repo_config::RepoConfig,
    repository::collaboration::{RepositoryInvite, RepositoryMember, RepositoryMemberPermissions},
    repository::{RepoLifecycleState, RepoRecord, Repository, VcsBackend},
};
use std::{
    collections::BTreeMap,
    fs,
    ops::Deref,
    path::{Path as FsPath, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tower::ServiceExt;

mod account_deletion;
mod auth;
mod auth_fixtures;
mod cli_auth;
mod clone_access;
mod cross_repo_isolation;
mod custom_views;
mod custom_views_main_push;
mod custom_views_requests;
mod dependencies;
mod device_login;
mod fake_github;
mod git_client;
mod github_checks;
mod github_connection;
mod history;
mod homes;
mod http;
mod http_caching;
mod mcp;
mod native_vcs;
mod repo_cleanup;
mod repo_event_replay;
mod repo_events;
mod repo_invites;
mod repo_lifecycle;
mod repo_visibility;
mod request_attachments;
mod request_auto_merge;
mod request_discussions;
mod request_main_conflicts;
mod request_stacks_publication;
mod requests;
mod themes;
mod wire_budget;

use auth_fixtures::*;
use git_client::*;
use http::{Call, TestClient};

const TEST_REPO_OWNER: &str = "owner";
const TEST_REPO_NAME: &str = "repo";
const TEST_REPO_ID: &str = "owner/repo";

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn zone(id: &str) -> ZoneId {
    ZoneId::parse(id).unwrap()
}

fn view(id: &str) -> ViewId {
    ViewId::parse(id).unwrap()
}

fn test_owner_id() -> String {
    scope_postgres::db::scope_user_id_for_auth_identity("clerk", TEST_CLERK_USER_ID)
}

fn test_user(id: impl Into<String>, handle: &str, email: &str) -> UserAccount {
    UserAccount {
        id: id.into(),
        handle: handle.to_string(),
        email: email.to_string(),
        email_verified: true,
    }
}

fn test_state_with_repo() -> AppState {
    state_with_repo(test_repo(&test_owner_id()))
}

fn state_with_repo(repo: Repository) -> AppState {
    let owner = test_user(test_owner_id(), TEST_REPO_OWNER, TEST_OWNER_EMAIL);
    let state = AppState::test_state();
    state
        .metadata
        .admin()
        .seed_catalog_for_tests(scope_postgres::db::CatalogFixture {
            users: BTreeMap::from([(owner.id.clone(), owner)]),
            repositories: BTreeMap::from([(repo.record.id.clone(), repo)]),
            ..Default::default()
        })
        .unwrap();
    state
}

async fn replace_test_repo(state: &AppState, repo: Repository) {
    state
        .metadata
        .repositories()
        .replace_repository_for_tests(repo)
        .await
        .unwrap();
}

async fn test_state_with_readme() -> AppState {
    let state = test_state_with_repo();
    repo_with_readme(&state).await;
    state
}

async fn repo_with_readme(state: &AppState) -> Repository {
    seed_main(state, "initial", &[("/README.md", "hello")]).await;
    find_repo(state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap()
}

async fn set_test_default_zone(state: &AppState, zone: &str) {
    set_test_config(state, repo_config(ZoneId::parse(zone).unwrap())).await;
}

async fn set_test_config(state: &AppState, config: RepoConfig) {
    config.validate().unwrap();
    mutate_test_repo(state, move |repo| {
        repo.policy = Policy::new(config.files.default.clone());
        repo.repo_config = config;
        repo.bump_content_version();
    })
    .await;
}

async fn configured_state(config: RepoConfig) -> AppState {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    set_test_config(&state, config).await;
    state
}

async fn native_main_oid(state: &AppState) -> String {
    let store = state.metadata.native_vcs();
    let main = store.main_state(TEST_REPO_ID).await.unwrap().unwrap();
    main.main_oid
}

async fn set_test_file_zones(state: &AppState, rules: &[(&str, &str)]) {
    let rules = rules
        .iter()
        .map(
            |(path, zone)| scope_domain::repo_config::RepoConfigFileRule {
                path: path.to_string(),
                zone: ZoneId::parse(zone).unwrap(),
            },
        )
        .collect::<Vec<_>>();
    mutate_test_repo(state, move |repo| {
        repo.repo_config.files.rules = rules.into();
        repo.repo_config.validate().unwrap();
        repo.bump_content_version();
    })
    .await;
}

async fn seed_main(state: &AppState, message: &str, files: &crate::vcs::seed::SeedFiles<'_>) {
    let repo = find_repo(state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap();
    let commit = crate::vcs::seed::SeedCommit {
        id: message,
        message,
        occurred_at_unix: 1,
    };
    crate::vcs::seed::commit_main(state, &repo, commit, files)
        .await
        .unwrap();
}

fn test_state_with_jwks() -> AppState {
    let state = AppState::test_state();
    cache_test_jwks(&state);
    state
}

async fn response_json(response: Response) -> serde_json::Value {
    let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    serde_json::from_slice(&body).unwrap()
}

async fn expect_json(response: Response, expected: StatusCode) -> serde_json::Value {
    let status = response.status();
    let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    assert_eq!(
        status,
        expected,
        "unexpected status; body: {}",
        String::from_utf8_lossy(&body)
    );
    serde_json::from_slice(&body).unwrap()
}

fn assert_text_content(value: &serde_json::Value, expected: &str) {
    assert_eq!(value["kind"], "text");
    assert_eq!(value["text"], expected);
}

fn authorization_headers(value: impl AsRef<str>) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, value.as_ref().parse().unwrap());
    headers
}

struct TestServer(tokio::task::JoinHandle<()>);

impl Drop for TestServer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn spawn_test_server(state: &AppState) -> (String, TestServer) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let state = state.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, router(state)).await.unwrap();
    });
    (origin, TestServer(server))
}

async fn find_repo(
    state: &AppState,
    owner: &str,
    name: &str,
) -> Result<Repository, crate::error::ApiError> {
    state
        .metadata
        .repositories()
        .repository(owner, name)
        .await?
        .ok_or_else(|| crate::error::ApiError::not_found(format!("repo {owner}/{name} not found")))
}

fn test_repo(owner_id: &str) -> Repository {
    Repository {
        record: RepoRecord {
            id: TEST_REPO_ID.to_string(),
            incarnation_id: "repoi_workflow_test".to_string(),
            owner_handle: TEST_REPO_OWNER.to_string(),
            name: TEST_REPO_NAME.to_string(),
            owner_user_id: owner_id.to_string(),
            description: None,
            website_url: None,
            lifecycle_state: RepoLifecycleState::Ready,
            vcs_backend: VcsBackend::Native,
            change_version: 1,
            content_version: 1,
        },
        repo_config: RepoConfig::with_default_zone(ZoneId::parse("public").unwrap()),
        policy: Policy::new(ZoneId::parse("public").unwrap()),
        collaboration: Default::default(),
    }
}

fn test_repository_member(
    repo_id: impl Into<String>,
    user_id: impl Into<String>,
    permissions: RepositoryMemberPermissions,
) -> RepositoryMember {
    RepositoryMember {
        repo_id: repo_id.into(),
        user_id: user_id.into(),
        permissions,
        created_at_unix: 10,
        updated_at_unix: 10,
    }
}

fn member_permissions(
    can_push: bool,
    can_change_file_visibility: bool,
) -> RepositoryMemberPermissions {
    RepositoryMemberPermissions {
        can_push,
        can_change_file_visibility,
        view: ViewId::parse("private").unwrap(),
    }
}

fn test_repo_incarnation() -> scope_domain::repository::RepositoryIncarnation {
    scope_domain::repository::RepositoryIncarnation::new(TEST_REPO_ID, "repoi_workflow_test")
        .expect("test repository identity is valid")
}

fn repo_config(default_zone: ZoneId) -> RepoConfig {
    RepoConfig::with_default_zone(default_zone)
}

async fn submit_request(app: axum::Router, request_id: &str, bearer: &str) {
    let uri = format!("/v1/repos/{TEST_REPO_ID}/requests/{request_id}/submit");
    app.post(uri, bearer, "{}")
        .expect_status(StatusCode::OK)
        .await;
}

async fn insert_test_user(state: &AppState, user: UserAccount) {
    state
        .metadata
        .auth()
        .insert_user_for_tests(user)
        .await
        .unwrap();
}

async fn add_test_member(
    state: &AppState,
    (subject, handle, email): (&str, &str, &str),
    permissions: RepositoryMemberPermissions,
) -> String {
    let id = scope_postgres::db::scope_user_id_for_auth_identity("clerk", subject);
    insert_test_user(state, test_user(&id, handle, email)).await;
    mutate_test_repo(state, |repo| {
        let member = test_repository_member(TEST_REPO_ID, id, permissions);
        repo.collaboration.members.push(member);
    })
    .await;
    bearer_header_for(subject, email)
}

async fn mutate_test_repo(state: &AppState, op: impl FnOnce(&mut Repository)) {
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, op)
        .await
        .unwrap();
}
