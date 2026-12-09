use scope_domain::views::{ViewId, ZoneId};
mod http_surface;
use crate::{
    app::router,
    auth::{clerk::*, tokens::*},
    config::*,
    git::{command::*, import::*, projection_repo::*, staging::*, storage::*, upload::*, *},
    http::responses::*,
    push_intents::*,
    runtime_budgets::{BudgetedObjectStore, RuntimeBudgetConfig, RuntimeBudgets},
    state::*,
    use_cases::{
        content_cleanup::*,
        git_receive::{self as git_receive_use_case, ReceivePackAccess},
    },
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
use futures_util::FutureExt;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode, jwk::JwkSet};
use scope_domain::policy::{LabelRule, Policy, ScopePath};
use scope_domain::projection::{FileChange, LogicalCommit, SourceGraph, project_graph};
use scope_domain::{
    account::UserAccount,
    projection::LogicalCommitOrigin,
    repo_config::RepoConfig,
    repository::collaboration::{RepositoryInvite, RepositoryMember, RepositoryMemberPermissions},
    repository::credentials::GitPushToken,
    repository::{RepoLifecycleState, RepoRecord, Repository, VcsBackend},
    reviewed_updates::content::ReviewedContentChange,
};
use scope_git::DEFAULT_GIT_BRANCH;
use scope_storage::{ObjectStore, put_source_blob};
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
mod cli_downloads;
mod clone_access;
mod cross_repo_isolation;
mod custom_views;
mod custom_views_main_push;
mod custom_views_requests;
mod dependencies;
mod device_login;
mod fake_github;
mod git_binary;
mod git_fixtures;
mod git_http;
mod git_http_gzip;
mod git_import_validation;
mod git_projection_identity;
mod git_receive;
mod git_receive_config;
mod git_request_refs;
mod git_transport_access;
mod github_connection;
mod github_issue_imports;
mod github_run_imports;
mod history;
mod http;
mod landing_file;
mod main_pool;
mod mcp;
mod merge_commits;
mod native_vcs;
mod pool_pack;
mod push_intent_completion;
mod repo_cleanup;
mod repo_collaboration_access;
mod repo_events;
mod repo_invites;
mod repo_lifecycle;
mod repo_metadata;
mod repo_route_reads;
mod repo_visibility;
mod request_attachments;
mod request_attention;
mod request_auto_merge;
mod request_discussions;
mod request_stacks_publication;
mod requests;
mod runtime_budgets;

use auth_fixtures::*;
use git_fixtures::{receive_pack_access, *};
use http::{api_request, get};

const TEST_REPO_OWNER: &str = "owner";
const TEST_REPO_NAME: &str = "repo";
const TEST_REPO_ID: &str = "owner/repo";

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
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
    let mut state = state_with_repo(test_repo(&test_owner_id()));
    state.native_vcs_enabled = true;
    state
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
    let zone = ZoneId::parse(zone).unwrap();
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, move |repo| {
            repo.repo_config = repo_config(zone.clone());
            repo.policy = Policy::new(zone);
            repo.bump_content_version();
        })
        .await
        .unwrap();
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
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, move |repo| {
            repo.repo_config.files.rules = rules;
            repo.repo_config.validate().unwrap();
            repo.bump_content_version();
        })
        .await
        .unwrap();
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
    repo_with_backend(owner_id, VcsBackend::Native)
}

fn repo_with_backend(owner_id: &str, vcs_backend: VcsBackend) -> Repository {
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
            vcs_backend,
            change_version: 1,
            content_version: 1,
        },
        repo_config: RepoConfig::with_default_zone(ZoneId::parse("public").unwrap()),
        first_push_token: None,
        git_push_token: None,
        policy: Policy::new(ZoneId::parse("public").unwrap()),
        graph: SourceGraph {
            repo_id: TEST_REPO_ID.to_string(),
            commits: Vec::new(),
        },
        visibility_change_sets: Vec::new(),
        live_files: BTreeMap::new(),
        git_head: None,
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

fn immediate<T>(future: impl std::future::Future<Output = T>) -> T {
    future
        .now_or_never()
        .expect("in-memory object storage completes without waiting")
}

fn source_blob(state: &AppState, content: &str) -> scope_domain::content::SourceBlob {
    immediate(put_source_blob(
        state.object_store.as_ref(),
        content.as_bytes(),
    ))
    .unwrap()
}

async fn blob_content(
    state: &AppState,
    blob: &scope_domain::content::SourceBlob,
    repo: &Repository,
) -> String {
    let git_source = repo
        .git_head
        .as_ref()
        .map(|head| (repo.incarnation(), head));
    String::from_utf8(
        crate::git::content::source_content_bytes(state, blob, git_source)
            .await
            .unwrap(),
    )
    .unwrap()
}

fn repo_config(default_zone: ZoneId) -> RepoConfig {
    RepoConfig::with_default_zone(default_zone)
}

struct DeleteFailsObjectStore;

#[async_trait::async_trait]
impl ObjectStore for DeleteFailsObjectStore {
    async fn put(
        &self,
        _key: &str,
        _bytes: Vec<u8>,
    ) -> Result<(), scope_storage::ObjectStoreError> {
        Ok(())
    }

    async fn read_to(
        &self,
        _key: &str,
        _max_bytes: u64,
        _output: &mut (dyn tokio::io::AsyncWrite + Send + Unpin),
    ) -> Result<u64, scope_storage::ObjectStoreError> {
        Err(scope_storage::ObjectStoreError::not_found(
            "object not found",
        ))
    }

    async fn delete(&self, _key: &str) -> Result<(), scope_storage::ObjectStoreError> {
        Err(scope_storage::ObjectStoreError::service_unavailable(
            "delete failed",
        ))
    }
}

fn logical_commit(id: &str, message: &str, changes: Vec<FileChange>) -> LogicalCommit {
    LogicalCommit {
        occurred_at_unix: None,
        id: id.into(),
        origin: LogicalCommitOrigin::CanonicalPush {
            source_head_oid: id.to_string(),
        },
        author_id: test_owner_id(),
        message: message.into(),
        changes,
    }
}

fn history_change(
    path: &str,
    label: ZoneId,
    old: Option<scope_domain::content::SourceBlob>,
    new: Option<scope_domain::content::SourceBlob>,
) -> FileChange {
    FileChange {
        path: ScopePath::parse(path).unwrap(),
        label,
        old_content: old,
        new_content: new,
    }
}

async fn submit_request(app: axum::Router, request_id: &str, bearer: &str) {
    let submitted = api_request(
        app,
        "POST",
        &format!("/v1/repos/{TEST_REPO_ID}/requests/{request_id}/submit"),
        Some(bearer),
        Some("{}"),
    )
    .await;
    assert_eq!(submitted.status(), StatusCode::OK);
}
