use super::*;
use scope_domain::requests::SubmitRequestInput;
use scope_domain::requests::{
    GitFetchAsk, Request, RequestActorRole, RequestEventKind, RequestState, StartRequestInput,
};
use scope_domain::views::ViewId;
use scope_postgres::db::AddRequestInviteeCommand;

const PUBLIC_SUBJECT: &str = "user_public";
const PUBLIC_EMAIL: &str = "public@example.com";
const CONTRIBUTOR_SUBJECT: &str = "user_contributor";
const CONTRIBUTOR_EMAIL: &str = "contributor@example.com";
const MEMBER_SUBJECT: &str = "user_member";
const MEMBER_EMAIL: &str = "member@example.com";
const UNRELATED_SUBJECT: &str = "user_unrelated";
const UNRELATED_EMAIL: &str = "unrelated@example.com";
const REQUEST_ID: &str = "req_1";
const REQUEST_NAME: &str = "request-branch";
const REQUEST_REF: &str = "refs/heads/request-branch";
const PRIVATE_REQUEST_ID: &str = "req_private";
const PRIVATE_REQUEST_REF: &str = "refs/heads/private-request";

mod cache;
mod checks;
mod code_reads;
mod diff_stats;
pub(super) mod github_checks;
mod github_connection_and_runs;
mod github_main_publication;
mod http;
mod landed;
mod landing;
mod line_anchors;
mod merge;
mod policy;
mod pool;
mod privacy;
mod refs;
mod review;
mod rewrites;
mod root_history;

use http::public_get_json;
async fn assert_restored_request_head(state: &AppState, expected: &str) -> PathBuf {
    let staging = crate::use_cases::git_receive::request_ref::prepare_request_staging_repo(
        state,
        &test_repo_incarnation(),
        TEST_REPO_OWNER,
        TEST_REPO_NAME,
        crate::use_cases::git_receive::request_ref::RequestPusher {
            actor_user_id: &public_user_id(),
            address_view: &scope_domain::views::ViewId::parse("public").unwrap(),
        },
        crate::use_cases::git_receive::request_ref::RequestStagingKind::RequestRefsOnly,
        crate::use_cases::git_receive::RequestRefSeeding::Pushed(&[REQUEST_REF.to_string()]),
    )
    .await
    .unwrap()
    .path;
    let head = git_stdout_text(&staging, &["rev-parse", REQUEST_REF], "read request ref")
        .unwrap()
        .trim()
        .to_string();
    assert_eq!(head, expected);
    staging
}

async fn test_state_with_request() -> AppState {
    let state = git_test_state_with_repo();
    cache_test_jwks(&state);
    state
        .metadata
        .auth()
        .insert_user_for_tests(test_user(public_user_id(), "public", PUBLIC_EMAIL))
        .await
        .unwrap();
    state
        .metadata
        .repositories()
        .replace_repository_for_tests(git_repo_with_readme(&state))
        .await
        .unwrap();
    start_public_request(&state).await;
    state
}

async fn test_state_with_mergeable_request(label: &str) -> (AppState, TempGitRepo) {
    let (state, source, _head) = super::push_intent_completion::published_git_fixture(label).await;
    state
        .metadata
        .auth()
        .insert_user_for_tests(test_user(public_user_id(), "public", PUBLIC_EMAIL))
        .await
        .unwrap();
    start_public_request(&state).await;
    (state, source)
}

async fn test_state_with_mergeable_owner_public_request() -> AppState {
    let (state, _source, _head) =
        super::push_intent_completion::published_git_fixture("owner-public-request-merge-state")
            .await;
    start_request_for_author(&state, test_owner_id(), RequestActorRole::Owner).await;
    state
}

async fn start_public_request(state: &AppState) {
    start_request_for_author(state, public_user_id(), RequestActorRole::Public).await;
}

async fn start_request_for_author(
    state: &AppState,
    author_user_id: String,
    author_role: RequestActorRole,
) {
    let repo = find_repo(state, TEST_REPO_OWNER, TEST_REPO_NAME)
        .await
        .unwrap();
    let projection = project_graph(
        &repo.graph,
        &repo.visibility_change_sets,
        repo.repo_config.views(),
        &ViewId::parse("public").unwrap(),
    );
    let projection_repo = projection_bare_repo_for_state(
        state,
        &repo.incarnation(),
        repo.repo_config.views(),
        &projection,
        repo.git_head.as_ref(),
    )
    .await
    .unwrap();
    let main_ancestor_oid = git_stdout_text(
        &projection_repo,
        &["rev-parse", &format!("refs/heads/{DEFAULT_GIT_BRANCH}")],
        "read request base",
    )
    .unwrap()
    .trim()
    .to_string();

    state
        .metadata
        .requests()
        .start_request(StartRequestInput {
            base: scope_domain::requests::RequestBase::Main {
                review_base_oid: main_ancestor_oid.clone(),
            },
            id: REQUEST_ID.to_string(),
            repo_id: TEST_REPO_ID.to_string(),
            name: REQUEST_NAME.to_string(),
            author_user_id,
            title: Some("Request branch".to_string()),
            author_role,
            author_view: scope_domain::views::ViewId::parse("private").unwrap(),
            view: ViewId::parse("public").unwrap(),
            main_ancestor_oid,
            event_id: "event_request_branch_started".to_string(),
            now_unix: 2,
        })
        .await
        .unwrap();
}

async fn insert_private_request_for_public_user(state: &AppState) {
    state
        .metadata
        .requests()
        .insert_request_for_tests(
            Request::restore(scope_domain::requests::StoredRequest {
                id: PRIVATE_REQUEST_ID.to_string(),
                repo_id: TEST_REPO_ID.to_string(),
                author_user_id: Some(public_user_id()),
                author_role: RequestActorRole::Member,
                view: ViewId::parse("private").unwrap(),
                change: Some(scope_domain::requests::RequestChange {
                    branch_name: "private-request".to_string(),
                    base: scope_domain::requests::RequestBase::Main {
                        review_base_oid: "a".repeat(40),
                    },
                    base_version: 1,
                    stack_status: scope_domain::requests::RequestStackStatus::Main,
                    stack_depth: 1,
                    main_ancestor_oid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
                    head_oid: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string(),
                    pushed_at_unix: None,
                }),
                title: "Former member request".to_string(),
                description_markdown: String::new(),
                ask: None,
                activity_version: 0,
                lifecycle: scope_domain::requests::RequestLifecycle::default(),
                created_at_unix: 2,
                updated_at_unix: 2,
            })
            .unwrap(),
        )
        .await
        .unwrap();
}

async fn insert_member_user(state: &AppState) {
    state
        .metadata
        .auth()
        .insert_user_for_tests(test_user(member_user_id(), "member", MEMBER_EMAIL))
        .await
        .unwrap();
    state
        .metadata
        .repositories()
        .mutate_repository_for_tests(TEST_REPO_ID, |repo| {
            repo.collaboration.members.push(test_repository_member(
                TEST_REPO_ID,
                member_user_id(),
                RepositoryMemberPermissions::read_only(
                    scope_domain::views::ViewId::parse("private").unwrap(),
                ),
            ));
        })
        .await
        .unwrap();
}

async fn insert_public_contributor(state: &AppState) {
    state
        .metadata
        .auth()
        .insert_user_for_tests(test_user(
            contributor_user_id(),
            "contributor",
            CONTRIBUTOR_EMAIL,
        ))
        .await
        .unwrap();
}

async fn assert_request_branch_unchanged(state: &AppState) {
    let request = stored_request(state, REQUEST_ID).await;
    assert_eq!(request.state(), RequestState::Draft);
    assert_eq!(
        request.change().unwrap().head_oid,
        request.change().unwrap().main_ancestor_oid
    );
    assert!(request.change().unwrap().pushed_at_unix.is_none());
    assert_eq!(request_event_count(state).await, 1);
}

async fn stored_request(state: &AppState, id: &str) -> Request {
    state
        .metadata
        .requests()
        .request_for_tests(id)
        .await
        .unwrap()
        .unwrap()
}

async fn reviewed_head_body(state: &AppState, request_id: &str) -> String {
    serde_json::json!({ "expected_head_oid": stored_request(state, request_id).await.change().unwrap().head_oid })
        .to_string()
}

async fn request_event_count(state: &AppState) -> usize {
    state
        .metadata
        .requests()
        .request_events_for_tests()
        .await
        .unwrap()
        .len()
}

async fn request_checkout(
    state: &AppState,
    label: &str,
) -> (TempGitRepo, String, TestServer, String) {
    let (source, request_remote, server) =
        request_push_checkout(state, label, PUBLIC_SUBJECT, PUBLIC_EMAIL).await;
    push_change(
        &source,
        &request_remote,
        REQUEST_REF,
        "request.txt",
        "request branch content\n",
        "request change",
    )
    .unwrap();
    let first_request_head = git_head_oid(&source);
    (source, request_remote, server, first_request_head)
}

async fn request_push_checkout(
    state: &AppState,
    label: &str,
    subject: &str,
    email: &str,
) -> (TempGitRepo, String, TestServer) {
    let (origin, server) = spawn_test_server(state).await;
    let source = TempGitRepo(unique_test_path(label));
    let public_remote = format!("{origin}/git/public/{TEST_REPO_ID}");
    run_git(
        None,
        &["clone", &public_remote, source.to_str().unwrap()],
        "clone public repo for request ref",
    )
    .unwrap();
    configure_bearer_header(&source, &public_remote, &bearer_header_for(subject, email));
    (source, public_remote, server)
}

fn push_change(
    repo: &FsPath,
    remote: &str,
    target_ref: &str,
    path: &str,
    content: &str,
    message: &str,
) -> Result<(), std::process::Output> {
    fs::write(repo.join(path), content).unwrap();
    run_git(Some(repo), &["add", "-A"], "stage request change").unwrap();
    commit_all(repo, message);
    let output = run_git_output(
        Some(repo),
        &["push", remote, &format!("HEAD:{target_ref}")],
        "push request change",
    )
    .unwrap();
    if output.status.success() {
        Ok(())
    } else {
        Err(output)
    }
}

fn public_user_id() -> String {
    scope_postgres::db::scope_user_id_for_auth_identity("clerk", PUBLIC_SUBJECT)
}

fn contributor_user_id() -> String {
    scope_postgres::db::scope_user_id_for_auth_identity("clerk", CONTRIBUTOR_SUBJECT)
}

fn member_user_id() -> String {
    scope_postgres::db::scope_user_id_for_auth_identity("clerk", MEMBER_SUBJECT)
}

async fn fetch_folder(
    state: &AppState,
    headers: &HeaderMap,
    view: &ViewId,
) -> crate::git::cache::GitRepoHandle {
    let ask = GitFetchAsk::Listing {
        named_refs: [REQUEST_REF.to_string()].into(),
    };
    fetch_folder_for(state, headers, view, &ask).await
}

async fn fetch_folder_for(
    state: &AppState,
    headers: &HeaderMap,
    view: &ViewId,
    ask: &GitFetchAsk,
) -> crate::git::cache::GitRepoHandle {
    git_upload_pack_repo_for_request(state, headers, TEST_REPO_OWNER, TEST_REPO_NAME, view, ask)
        .await
        .unwrap()
}

fn ref_head(repo: &FsPath, reference: &str) -> String {
    git_stdout_text(repo, &["rev-parse", reference], "read test ref")
        .unwrap()
        .trim()
        .to_string()
}
