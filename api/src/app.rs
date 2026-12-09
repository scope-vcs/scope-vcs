use crate::{
    git,
    http::{self, request_limits},
    state::AppState,
};
use axum::{
    Router,
    http::{
        Method,
        header::{
            ACCEPT_RANGES, AUTHORIZATION, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE,
            CONTENT_TYPE, ETAG, IF_NONE_MATCH, RANGE,
        },
    },
    middleware,
    routing::{delete, get, patch, post, put},
};
use scope_api_contract::routes;
use std::time::Duration;
use tower_http::{
    cors::{Any, CorsLayer},
    limit::RequestBodyLimitLayer,
};

fn unauthenticated_cli_login_routes() -> Router<AppState> {
    let start = request_limits::login_start_limit();
    let poll = request_limits::login_poll_limit();
    let exchange = request_limits::login_exchange_limit();
    Router::new()
        .route(
            routes::CLI_DEVICE_LOGIN,
            start(post(http::device_login::start_cli_device_login)),
        )
        .route(
            routes::CLI_BROWSER_LOGIN,
            start(post(http::cli_auth::start_cli_browser_login)),
        )
        .route(
            routes::CLI_DEVICE_LOGIN_POLL,
            poll(post(http::device_login::poll_cli_device_login)),
        )
        .route(
            routes::CLI_BROWSER_LOGIN_EXCHANGE,
            exchange(post(http::cli_auth::exchange_cli_browser_login)),
        )
        .route(
            routes::CLI_EXCHANGE_GRANTS_EXCHANGE,
            exchange(post(http::cli_auth::exchange_cli_grant)),
        )
}

fn self_limited_routes(native_vcs_enabled: bool) -> Router<AppState> {
    let router = Router::new()
        .route(routes::REPO_EVENTS, get(http::repo_events::repo_events))
        .route(routes::GIT_INFO_REFS, get(git::git_info_refs))
        .route(routes::GIT_RECEIVE_PACK, post(git::git_receive_pack))
        .route(routes::GIT_UPLOAD_PACK, post(git::git_upload_pack_rpc))
        .route(
            routes::MEDIA_UPLOAD_PART,
            put(http::request_media::put_upload_part),
        )
        .route(
            routes::REPO_REQUEST_ATTACHMENT_ORIGINAL,
            get(http::request_media::get_original).head(http::request_media::get_original),
        )
        .route(
            routes::REPO_REQUEST_ATTACHMENT_DERIVATIVE,
            get(http::request_media::get_derivative).head(http::request_media::get_derivative),
        );
    if native_vcs_enabled {
        router.merge(crate::vcs::routes())
    } else {
        router
    }
}

pub fn worker_router(state: AppState) -> Router {
    Router::new()
        .route(routes::HEALTH, get(http::account::healthz))
        .route(routes::READINESS, get(http::account::readyz))
        .with_state(state)
        .layer(scope_service_runtime::request_tracing())
}

pub fn router(state: AppState) -> Router {
    let router = Router::new()
        .route(routes::HEALTH, get(http::account::healthz))
        .route(routes::READINESS, get(http::account::readyz))
        .route(routes::CLI_DOWNLOAD, get(http::cli_downloads::download))
        .route(routes::MCP, post(http::mcp::serve))
        .route(
            routes::MCP_PROTECTED_RESOURCE_METADATA,
            get(http::mcp::protected_resource_metadata),
        )
        .route(
            routes::CLI_DEVICE_LOGIN_COMPLETE,
            post(http::device_login::complete_cli_device_login),
        )
        .route(
            routes::CLI_BROWSER_LOGIN_COMPLETE,
            post(http::cli_auth::complete_cli_browser_login),
        )
        .route(
            routes::CLI_EXCHANGE_GRANTS,
            post(http::cli_auth::create_cli_exchange_grant),
        )
        .route(routes::CLI_SESSIONS, get(http::cli_auth::list_cli_sessions))
        .route(
            routes::CLI_SESSION_BY_ID,
            delete(http::cli_auth::revoke_cli_session),
        )
        .route(
            routes::CLI_SESSION,
            get(http::device_login::get_current_cli_session)
                .delete(http::device_login::revoke_current_cli_session),
        )
        .route(
            routes::CLI_SESSION_ROTATION,
            post(http::device_login::rotate_current_cli_session),
        )
        .route(routes::ACCOUNT, delete(http::account::delete_account))
        .route(
            routes::ACCOUNT_SESSION,
            get(http::account::get_account_session),
        )
        .route(routes::REPOS, post(http::repos::create_repo))
        .route(
            routes::OWNER_REPOSITORIES,
            get(http::repos::get_owner_repositories),
        )
        .route(
            routes::REPO,
            get(http::repos::get_repo).delete(http::repos::delete_repo),
        )
        .route(routes::REPO_CONFIG, get(http::repos::get_repo_config))
        .route(
            routes::REPO_DEPENDENCY_FILE,
            get(http::dependencies::get_repository_dependency_file),
        )
        .route(
            routes::REPO_DEPENDENCY_CLOSURE,
            get(http::dependencies::get_repository_dependency_closure),
        )
        .route(
            routes::REPO_DEPENDENCY_REACHABILITY,
            get(http::dependencies::get_repository_dependency_reachability),
        )
        .route(
            routes::REPO_DEPENDENCY_WHAT_IF,
            post(http::dependencies::simulate_visibility_what_if),
        )
        .route(
            routes::REPO_DEPENDENCY_PROJECTIONS,
            get(http::dependencies::get_repository_dependency_projections),
        )
        .route(
            routes::REPO_VIEW_DEPENDENCY_FILE,
            get(http::dependencies::get_repository_view_dependency_file),
        )
        .route(
            routes::REPO_REQUEST_DEPENDENCIES,
            get(http::dependencies::get_request_dependency_diff),
        )
        .route(
            routes::REPO_METADATA,
            axum::routing::patch(http::repo_metadata::update_repo_metadata),
        )
        .route(
            routes::REPO_GITHUB,
            get(http::github::get_github_connection)
                .post(http::github::connect_github_repository)
                .delete(http::github::disconnect_github_repository),
        )
        .route(
            routes::REPO_GITHUB_AUTHORIZE,
            post(http::github::start_github_authorization),
        )
        .route(
            routes::REPO_GITHUB_REQUIRED_CHECKS,
            axum::routing::put(http::github::set_github_required_checks),
        )
        .route(
            routes::REPO_GITHUB_REVIEW_BOTS,
            axum::routing::put(http::github::set_github_review_bots),
        )
        .route(
            routes::REPO_GITHUB_REVIEW_BOT_PULL_REQUESTS,
            axum::routing::put(http::github::set_github_review_bot_pull_requests),
        )
        .route(
            routes::REPO_GITHUB_REVIEW_REQUEST_COMMENT,
            axum::routing::put(http::github::set_github_review_request_comment),
        )
        .route(
            routes::REPO_GITHUB_PUBLIC_CONFIRMATION,
            post(http::github::confirm_public_github_repository),
        )
        .route(
            routes::REPO_GITHUB_CONNECTION_TEST,
            post(http::github::checks::test_github_connection),
        )
        .route(
            routes::REPO_GITHUB_CHECKS,
            get(http::github::checks::get_github_checks),
        )
        .route(
            routes::REPO_GITHUB_MAIN_PUBLICATION,
            axum::routing::put(http::github::set_github_main_publication),
        )
        .route(
            routes::REPO_GITHUB_WORKFLOW_RUNS,
            get(http::github::get_github_workflow_runs),
        )
        .route(
            routes::REPO_GITHUB_WORKFLOW_NAMES,
            get(http::github::get_github_workflow_names),
        )
        .route(
            routes::REPO_GITHUB_WORKFLOW_RUN,
            get(http::github::runs::get_github_workflow_run),
        )
        .route(
            routes::REPO_GITHUB_WORKFLOW_JOB_LOG,
            get(http::github::runs::get_github_workflow_job_log),
        )
        .route(
            routes::REPO_GITHUB_RUN_IMPORT,
            post(http::github::start_github_run_import)
                .put(http::github::set_github_run_import_count),
        )
        .route(
            routes::REPO_GITHUB_ISSUE_IMPORT,
            post(http::github::start_github_issue_import),
        )
        .route(
            routes::GITHUB_SETUP,
            post(http::github::complete_github_setup),
        )
        .route(
            routes::GITHUB_WEBHOOKS,
            post(http::github::receive_github_webhook),
        )
        .route(
            routes::REPO_PUSH_INTENTS,
            post(http::repos::create_push_intent),
        )
        .route(routes::REPO_FILES, get(http::repos::get_files))
        .route(routes::REPO_LANGUAGES, get(http::repos::get_languages))
        .route(
            routes::REPO_FILE_CONTENT,
            get(http::repos::get_file_content),
        )
        .route(
            routes::REPO_REQUESTS,
            get(http::requests::list_requests).post(http::requests::start_request),
        )
        .route(
            routes::REPO_REQUEST_QUEUE,
            get(http::request_queue::request_queue),
        )
        .route(
            routes::REPO_REQUEST_BACKLOG,
            get(http::request_backlog::request_backlog),
        )
        .route(
            routes::REPO_REQUEST_ASKS,
            post(http::requests::open_request_ask),
        )
        .route(
            routes::REPO_REQUEST_ATTENTION,
            axum::routing::put(http::request_queue::apply_attention),
        )
        .route(
            routes::REPO_REQUEST,
            get(http::requests::get_request)
                .patch(http::requests::edit_request_identity)
                .delete(http::requests::close_request),
        )
        .route(
            routes::REPO_REQUEST_WORK,
            post(http::requests::start_request_work).delete(http::requests::release_request_work),
        )
        .route(
            routes::REPO_REQUEST_CHANGE,
            post(http::requests::attach_request_change),
        )
        .route(routes::REPO_REQUEST_LINKS, post(http::request_links::edit))
        .route(
            routes::REPO_REQUEST_CHILDREN,
            get(http::request_children::get),
        )
        .route(routes::REPO_REQUEST_STATE, get(http::request_state::get))
        .route(
            routes::REPO_REQUEST_SUBMIT,
            post(http::requests::submit_request),
        )
        .route(
            routes::REPO_REQUEST_MERGE,
            post(http::requests::merge_request),
        )
        .route(
            routes::REPO_REQUEST_REOPEN,
            post(http::requests::reopen_request),
        )
        .route(
            routes::REPO_REQUEST_CHECKS,
            get(http::request_checks::get_request_checks),
        )
        .route(
            routes::REPO_REQUEST_AUTO_MERGE,
            get(http::request_auto_merge::get)
                .post(http::request_auto_merge::authorize)
                .delete(http::request_auto_merge::cancel),
        )
        .route(
            routes::REPO_REQUEST_CHECKS_APPROVE,
            post(http::request_checks::approve_request_checks),
        )
        .route(
            routes::REPO_REQUEST_RATINGS,
            get(http::request_ratings::list_request_ratings)
                .post(http::request_ratings::create_request_rating),
        )
        .route(
            routes::REPO_REQUEST_INVITEES,
            axum::routing::put(http::requests::add_request_invitee)
                .delete(http::requests::remove_request_invitee),
        )
        .route(
            routes::REPO_REQUEST_INVITEES_ME,
            delete(http::requests::leave_request),
        )
        .route(
            routes::REPO_REQUEST_REVISIONS,
            get(http::request_review::list_request_revisions),
        )
        .route(
            routes::REPO_REQUEST_REVISION_CONTEXT,
            post(http::request_revision_context::publish),
        )
        .route(
            routes::REPO_REQUEST_REVISION_FILE_DIFF,
            get(http::request_review::comparison::get_request_revision_file_diff),
        )
        .route(
            routes::REPO_REQUEST_REVISION_COMMIT_FILE_DIFF,
            get(http::request_review::get_request_revision_commit_file_diff),
        )
        .route(
            routes::REPO_REQUEST_ATTACHMENTS,
            get(http::request_attachments::list),
        )
        .route(
            routes::REPO_REQUEST_ATTACHMENT_LIMITS,
            get(http::request_attachments::limits),
        )
        .route(
            routes::REPO_REQUEST_ATTACHMENT_PREPARE,
            post(http::request_attachments::prepare),
        )
        .route(
            routes::REPO_REQUEST_ATTACHMENT,
            get(http::request_attachments::get),
        )
        .route(
            routes::REPO_REQUEST_ATTACHMENT_FINISH,
            post(http::request_attachments::finish),
        )
        .route(
            routes::REPO_REQUEST_ATTACHMENT_RETRY,
            post(http::request_attachments::retry),
        )
        .route(
            routes::REPO_REQUEST_ATTACHMENT_MEDIA_GRANT,
            post(http::request_attachments::media_grant),
        )
        .route(
            routes::REPO_REQUEST_DISCUSSIONS,
            get(http::request_discussions::list_discussions)
                .post(http::request_discussions::create_discussion),
        )
        .route(
            routes::REPO_REQUEST_DISCUSSION_CHANGES,
            get(http::request_discussions::changed_discussions),
        )
        .route(
            routes::REPO_REQUEST_DISCUSSION_REPLIES,
            get(http::request_discussions::list_replies)
                .post(http::request_discussions::create_reply),
        )
        .route(
            routes::REPO_REQUEST_DISCUSSION_RESOLVE,
            post(http::request_discussions::resolve_discussion),
        )
        .route(
            routes::REPO_REQUEST_DISCUSSION_REOPEN,
            post(http::request_discussions::reopen_discussion),
        )
        .route(
            routes::REPO_REQUEST_DISCUSSION_REOPEN_AND_REPLY,
            post(http::request_discussions::reopen_and_reply),
        )
        .route(
            routes::REPO_REQUEST_DISCUSSION_READ,
            axum::routing::put(http::request_discussions::mark_read),
        )
        .route(
            routes::REPO_REQUEST_ACTIVITY,
            get(http::request_discussions::activity),
        )
        .route(routes::REPO_HISTORY, get(http::history::get_history_page))
        .route(
            routes::REPO_HISTORY_ENTRY,
            get(http::history::get_history_entry),
        )
        .route(
            routes::REPO_HISTORY_ENTRY_FILE_DIFF,
            get(http::history::get_history_entry_file_diff),
        )
        .route(
            routes::REPO_MEMBERS,
            get(http::repo_collaboration::list_repository_collaboration),
        )
        .route(
            routes::REPO_INVITES,
            post(http::repo_collaboration::create_repository_invite),
        )
        .route(
            routes::REPO_INVITE,
            delete(http::repo_collaboration::delete_repository_invite),
        )
        .route(
            routes::REPO_INVITE_LINKS,
            post(http::repo_collaboration::create_repository_invite_link),
        )
        .route(
            routes::REPO_INVITE_EMAILS,
            post(http::repo_collaboration::create_repository_invite_email),
        )
        .route(
            routes::REPO_MEMBER,
            patch(http::repo_collaboration::update_repository_member)
                .delete(http::repo_collaboration::delete_repository_member),
        )
        .route(
            routes::REPOSITORY_INVITE,
            get(http::repo_collaboration::get_repository_invite),
        )
        .route(
            routes::REPOSITORY_INVITE_ACCEPT,
            post(http::repo_collaboration::accept_repository_invite),
        )
        .route(
            routes::REPO_PROJECTION_PREVIEW,
            get(http::repos::get_projection_preview),
        );

    #[cfg(feature = "local-dev")]
    let router = router
        .route(
            routes::DEV_BENCH_CLI_SESSION,
            post(crate::dev::create_bench_cli_session),
        )
        .route(
            routes::DEV_CLI_SESSION,
            post(crate::dev::create_dev_cli_session),
        );

    router
        .merge(unauthenticated_cli_login_routes())
        .layer(middleware::from_fn(request_limits::enforce_default_timeout))
        .layer(RequestBodyLimitLayer::new(
            request_limits::DEFAULT_REQUEST_BODY_BYTES,
        ))
        .merge(self_limited_routes(state.native_vcs_enabled))
        .with_state(state)
        .layer(middleware::from_fn(http::cli_compatibility::enforce))
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods([
                    Method::GET,
                    Method::HEAD,
                    Method::POST,
                    Method::PATCH,
                    Method::PUT,
                    Method::DELETE,
                ])
                .allow_headers([AUTHORIZATION, CONTENT_TYPE, IF_NONE_MATCH, RANGE])
                .max_age(Duration::from_secs(2 * 60 * 60))
                .expose_headers([
                    ACCEPT_RANGES,
                    CONTENT_DISPOSITION,
                    CONTENT_LENGTH,
                    CONTENT_RANGE,
                    CONTENT_TYPE,
                    ETAG,
                ]),
        )
        .layer(scope_service_runtime::request_tracing())
}
