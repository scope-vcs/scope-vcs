use super::*;
use crate::db::{
    MetadataStore, RequestDiscussionsPageQuery, entities,
    requests::tests::{postgres_store, public_start_input, public_upload_input},
};
use scope_domain::{
    github::account::GitHubAccountType,
    requests::{
        RequestActorRole, RequestAttention, RequestAttentionReason, RequestAttentionState,
        RequestDiscussionAuthor, github_review_comment_client_id,
    },
};
use sea_orm::{ActiveModelTrait, EntityTrait, IntoActiveModel};

const REVIEWER: u64 = 900;
const RESOLVER: u64 = 901;

fn account(id: u64, login: &str) -> GitHubAccount {
    GitHubAccount::new(
        id,
        login,
        GitHubAccountType::Bot,
        Some(format!("https://avatars.example/{id}")),
    )
    .unwrap()
}

fn comment(id: u64, reply_to: Option<u64>) -> GitHubImportedComment {
    GitHubImportedComment {
        client_id: github_review_comment_client_id(id),
        reply_to_client_id: reply_to.map(github_review_comment_client_id),
        github_account_id: REVIEWER,
        source_url: format!("https://github.com/octo/repo/pull/1#discussion_r{id}"),
        body_markdown: format!("Comment {id}"),
        anchor: None,
        created_at_unix: id,
    }
}

fn review(
    github_link_id: &str,
    comments: Vec<GitHubImportedComment>,
    now_unix: u64,
) -> ImportGitHubReviewCommand {
    ImportGitHubReviewCommand {
        request_id: "req_1".to_string(),
        github_link_id: github_link_id.to_string(),
        accounts: vec![account(REVIEWER, "greptile-apps[bot]")],
        comments,
        now_unix,
    }
}

async fn open_full_view_request(store: &MetadataStore) -> Request {
    let mut start = public_start_input();
    start.author_user_id = "user_owner".into();
    start.author_role = RequestActorRole::Owner;
    start.view = Views::builtin().full().clone();
    store.requests().start_request(start).await.unwrap();
    let mut upload = public_upload_input();
    upload.actor_user_id = "user_owner".into();
    store
        .requests()
        .record_working_request_upload(upload)
        .await
        .unwrap();
    let mut request = store
        .requests()
        .request_by_id("req_1")
        .await
        .unwrap()
        .unwrap();
    request = scope_domain::requests::Request::restore(scope_domain::requests::StoredRequest {
        lifecycle: scope_domain::requests::RequestLifecycle {
            submitted_at_unix: Some(3),
            ..request.lifecycle().clone()
        },
        ..request.stored()
    })
    .unwrap();
    save_request_row(store.db.as_ref(), &request).await.unwrap();
    connect_github(store).await;
    request
}

async fn connect_github(store: &MetadataStore) {
    store
        .repositories()
        .connect_github_repository(
            scope_domain::github::connection::ConnectGitHubRepository {
                repository_id: "owner/repo".to_string(),
                installation_id: 7,
                github_repository_id: 42,
                github_full_name: "octo/repo".to_string(),
                github_private: true,
                acknowledge_public: false,
                run_import_count: 0,
                user_id: "user_owner".to_string(),
                now_unix: 4,
            },
            async || Ok::<_, PostgresError>(true),
        )
        .await
        .unwrap();
}

async fn live_link(store: &MetadataStore) -> String {
    store
        .db
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Postgres,
            "SELECT link_id FROM scope_github_connections WHERE repo_id = 'owner/repo'",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "link_id")
        .unwrap()
}

async fn discussions(store: &MetadataStore) -> crate::db::RequestDiscussionReadBatch {
    store
        .requests()
        .request_discussions_page(RequestDiscussionsPageQuery {
            request_id: "req_1",
            viewer_user_id: None,
            snapshot_version: u64::MAX >> 1,
            cursor: None,
            discussion_id: None,
            anchor_revision_id: None,
            anchor_commit_oid: None,
            include_revision_anchor: false,
            include_carried_line_anchors: false,
            limit: 50,
        })
        .await
        .unwrap()
}

async fn waiting(store: &MetadataStore, user_id: &str, through: u64) {
    entities::request_attention_state::Model::from_domain(&RequestAttention {
        request_id: "req_1".to_string(),
        user_id: user_id.to_string(),
        state: RequestAttentionState::Waiting,
        reason: RequestAttentionReason::Waiting,
        through_activity_version: through,
        snoozed_until_unix: None,
        updated_at_unix: 3,
        revision: 1,
    })
    .unwrap()
    .into_active_model()
    .insert(store.db.as_ref())
    .await
    .unwrap();
}

async fn attention(store: &MetadataStore, user_id: &str) -> RequestAttention {
    entities::request_attention_state::Entity::find_by_id(("req_1".to_string(), user_id.into()))
        .one(store.db.as_ref())
        .await
        .unwrap()
        .unwrap()
        .try_into_domain()
        .unwrap()
}

#[tokio::test]
async fn a_review_imports_once_with_replies_and_one_author_attention_effect() {
    let store = postgres_store();
    let request = open_full_view_request(&store).await;
    let link = live_link(&store).await;
    waiting(&store, "user_owner", request.activity_version).await;
    waiting(&store, "user_public", request.activity_version).await;
    let comments = vec![comment(11, None), comment(12, None), comment(13, Some(11))];

    let first = store
        .requests()
        .import_github_review(review(&link, comments.clone(), 10))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.request.activity_version, request.activity_version + 3);
    assert_eq!(first.discussions.len(), 2);
    let author = attention(&store, "user_owner").await;
    assert_eq!(author.state, RequestAttentionState::Active);
    assert_eq!(
        author.through_activity_version,
        first.request.activity_version
    );
    assert_eq!(author.revision, 2);
    assert_eq!(
        attention(&store, "user_public").await.state,
        RequestAttentionState::Waiting
    );

    let again = store
        .requests()
        .import_github_review(review(&link, comments, 20))
        .await
        .unwrap()
        .unwrap();
    assert!(again.discussions.is_empty());
    assert_eq!(
        again.request.activity_version,
        first.request.activity_version
    );
    assert_eq!(attention(&store, "user_owner").await.revision, 2);

    let batch = discussions(&store).await;
    assert_eq!(batch.discussions.len(), 2);
    let root = batch
        .discussions
        .iter()
        .find(|model| model.discussion.client_discussion_id == "github:review-comment:11")
        .unwrap();
    assert_eq!(root.reply_count, 1);
    assert_eq!(
        root.latest_replies[0].reply.author,
        RequestDiscussionAuthor::GitHub {
            github_account_id: REVIEWER,
            source_url: "https://github.com/octo/repo/pull/1#discussion_r13".to_string(),
        }
    );
    assert_eq!(
        batch.actors.github_accounts[&REVIEWER].login,
        "greptile-apps[bot]"
    );
    assert!(batch.actors.users.is_empty());
}

fn thread_job(node_id: &str, github_account_id: u64) -> QueueGitHubReviewImport {
    QueueGitHubReviewImport {
        request_id: "req_1".to_string(),
        repo_id: "owner/repo".to_string(),
        github_repository_id: 42,
        pull_number: 7,
        subject: GitHubReviewImportSubject::Thread {
            root_comment_id: 31,
            node_id: node_id.to_string(),
            resolved: true,
            github_account_id,
        },
    }
}

async fn claim_thread(store: &MetadataStore, node_id: &str, github_account_id: u64) -> String {
    store
        .requests()
        .queue_github_review_import(
            &thread_job(node_id, github_account_id),
            &[account(github_account_id, "octocat")],
            10,
        )
        .await
        .unwrap();
    store
        .requests()
        .claim_due_github_review_imports(1_000, 2_000, 10)
        .await
        .unwrap()
        .pop()
        .unwrap()
        .claim_token
}

fn reply_job() -> QueueGitHubReviewImport {
    QueueGitHubReviewImport {
        request_id: "req_1".to_string(),
        repo_id: "owner/repo".to_string(),
        github_repository_id: 42,
        pull_number: 7,
        subject: GitHubReviewImportSubject::Reply { comment_id: 9 },
    }
}

#[tokio::test]
async fn an_import_that_loses_the_race_with_a_disconnect_commits_nothing() {
    let store = postgres_store();
    open_full_view_request(&store).await;
    let requests = store.requests();
    requests
        .queue_github_review_import(&reply_job(), &[], 10)
        .await
        .unwrap();
    let claimed = requests
        .claim_due_github_review_imports(10, 100, 10)
        .await
        .unwrap()
        .pop()
        .unwrap();
    let stale_link = claimed.github_link_id.clone();
    assert_eq!(stale_link, live_link(&store).await);

    let disconnect = store.db.begin().await.unwrap();
    acquire_aggregate_lock(&disconnect, "github-connection", "owner/repo")
        .await
        .unwrap();
    disconnect
        .execute_unprepared("DELETE FROM scope_github_connections WHERE repo_id = 'owner/repo'")
        .await
        .unwrap();
    let disconnect_pid = crate::db::locks::backend_pid(&disconnect).await;
    let importing_store = store.clone();
    let importing_link = stale_link.clone();
    let importing = tokio::spawn(async move {
        importing_store
            .requests()
            .import_github_review(review(&importing_link, vec![comment(51, None)], 20))
            .await
    });
    crate::db::locks::wait_for_transaction_waiter(&store, disconnect_pid).await;
    disconnect.commit().await.unwrap();
    assert_eq!(importing.await.unwrap().unwrap(), None);

    connect_github(&store).await;
    assert_ne!(live_link(&store).await, stale_link);
    assert_eq!(
        requests
            .import_github_review(review(&stale_link, vec![comment(52, None)], 21))
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        requests
            .transition_github_discussion(TransitionGitHubDiscussionCommand {
                request_id: "req_1".to_string(),
                github_link_id: stale_link,
                root_comment_id: 51,
                claim_token: "stale-claim".to_string(),
                resolver: account(RESOLVER, "octocat"),
                status: RequestDiscussionStatus::Resolved,
                now_unix: 22,
            })
            .await
            .unwrap(),
        GitHubThreadTransition::Ignored
    );
    assert!(discussions(&store).await.discussions.is_empty());
}

#[tokio::test]
async fn an_older_thread_worker_cannot_apply_after_a_newer_delivery() {
    let store = postgres_store();
    open_full_view_request(&store).await;
    let link = live_link(&store).await;
    let mut import = review(&link, vec![comment(31, None)], 10);
    import.accounts.push(account(RESOLVER, "octocat"));
    store.requests().import_github_review(import).await.unwrap();
    let older = claim_thread(&store, "PRRT_31", RESOLVER).await;
    let newer = claim_thread(&store, "PRRT_31", RESOLVER).await;
    assert_ne!(older, newer);
    let transition = |claim_token: &str, status| TransitionGitHubDiscussionCommand {
        request_id: "req_1".to_string(),
        github_link_id: link.clone(),
        root_comment_id: 31,
        claim_token: claim_token.to_string(),
        resolver: account(RESOLVER, "octocat"),
        status,
        now_unix: 40,
    };
    let requests = store.requests();

    assert!(matches!(
        requests
            .transition_github_discussion(transition(&newer, RequestDiscussionStatus::Resolved))
            .await
            .unwrap(),
        GitHubThreadTransition::Applied(_)
    ));
    requests
        .finish_github_review_import(
            &GitHubReviewImportJob {
                request_id: "req_1".to_string(),
                repo_id: "owner/repo".to_string(),
                github_repository_id: 42,
                pull_number: 7,
                github_link_id: link.clone(),
                subject: thread_job("PRRT_31", RESOLVER).subject,
                claim_token: newer.clone(),
                attempts: 1,
            },
            GitHubReviewImportFinish::Done,
        )
        .await
        .unwrap();
    assert_eq!(
        requests
            .transition_github_discussion(transition(&older, RequestDiscussionStatus::Open))
            .await
            .unwrap(),
        GitHubThreadTransition::Superseded
    );
    assert_eq!(
        discussions(&store).await.discussions[0].discussion.status,
        RequestDiscussionStatus::Resolved
    );
}
