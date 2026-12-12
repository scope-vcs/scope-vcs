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

macro_rules! routes {
    (
        $router:expr;
        $($path:ident => $method:ident($($handler:tt)+) $(.$also:ident($($more:tt)+))*;)*
    ) => {
        $router$(.route(routes::$path, $method(http::$($handler)+)$(.$also(http::$($more)+))*))*
    };
}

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

fn self_limited_routes() -> Router<AppState> {
    Router::new()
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
        )
        .merge(crate::vcs::routes())
}

pub fn worker_router(state: AppState) -> Router {
    Router::new()
        .route(routes::HEALTH, get(http::account::healthz))
        .route(routes::READINESS, get(http::account::readyz))
        .with_state(state)
        .layer(scope_service_runtime::request_tracing())
}

pub fn router(state: AppState) -> Router {
    let router = routes! {
        Router::new();
        HEALTH => get(account::healthz);
        READINESS => get(account::readyz);
        CLI_DOWNLOAD => get(cli_downloads::download);
        MCP => post(mcp::serve);
        MCP_PROTECTED_RESOURCE_METADATA => get(mcp::protected_resource_metadata);
        CLI_DEVICE_LOGIN_COMPLETE => post(device_login::complete_cli_device_login);
        CLI_BROWSER_LOGIN_COMPLETE => post(cli_auth::complete_cli_browser_login);
        CLI_EXCHANGE_GRANTS => post(cli_auth::create_cli_exchange_grant);
        CLI_SESSIONS => get(cli_auth::list_cli_sessions);
        CLI_SESSION_BY_ID => delete(cli_auth::revoke_cli_session);
        CLI_SESSION => get(device_login::get_current_cli_session)
            .delete(device_login::revoke_current_cli_session);
        CLI_SESSION_ROTATION => post(device_login::rotate_current_cli_session);
        ACCOUNT => delete(account::delete_account);
        ACCOUNT_SESSION => get(account::get_account_session);
        REPOS => post(repos::create_repo);
        OWNER_REPOSITORIES => get(repos::get_owner_repositories);
        REPO => get(repos::get_repo).delete(repos::delete_repo);
        REPO_CONFIG => get(repos::get_repo_config);
        REPO_DEPENDENCY_FILE => get(dependencies::get_repository_dependency_file);
        REPO_DEPENDENCY_CLOSURE => get(dependencies::get_repository_dependency_closure);
        REPO_DEPENDENCY_REACHABILITY => get(dependencies::get_repository_dependency_reachability);
        REPO_DEPENDENCY_WHAT_IF => post(dependencies::simulate_visibility_what_if);
        REPO_DEPENDENCY_PROJECTIONS => get(dependencies::get_repository_dependency_projections);
        REPO_VIEW_DEPENDENCY_FILE => get(dependencies::get_repository_view_dependency_file);
        REPO_REQUEST_DEPENDENCIES => get(dependencies::get_request_dependency_diff);
        REPO_METADATA => patch(repo_metadata::update_repo_metadata);
        REPO_GITHUB => get(github::get_github_connection)
            .post(github::connect_github_repository)
            .delete(github::disconnect_github_repository);
        REPO_GITHUB_AUTHORIZE => post(github::start_github_authorization);
        REPO_GITHUB_REQUIRED_CHECKS => put(github::set_github_required_checks);
        REPO_GITHUB_REVIEW_BOTS => put(github::set_github_review_bots);
        REPO_GITHUB_REVIEW_BOT_PULL_REQUESTS => put(github::set_github_review_bot_pull_requests);
        REPO_GITHUB_REVIEW_REQUEST_COMMENT => put(github::set_github_review_request_comment);
        REPO_GITHUB_PUBLIC_CONFIRMATION => post(github::confirm_public_github_repository);
        REPO_GITHUB_CONNECTION_TEST => post(github::checks::test_github_connection);
        REPO_GITHUB_CHECKS => get(github::checks::get_github_checks);
        REPO_GITHUB_MAIN_PUBLICATION => put(github::set_github_main_publication);
        REPO_GITHUB_WORKFLOW_RUNS => get(github::get_github_workflow_runs);
        REPO_GITHUB_WORKFLOW_NAMES => get(github::get_github_workflow_names);
        REPO_GITHUB_WORKFLOW_RUN => get(github::runs::get_github_workflow_run);
        REPO_GITHUB_WORKFLOW_JOB_LOG => get(github::runs::get_github_workflow_job_log);
        REPO_GITHUB_RUN_IMPORT => post(github::start_github_run_import)
            .put(github::set_github_run_import_count);
        REPO_GITHUB_ISSUE_IMPORT => post(github::start_github_issue_import);
        GITHUB_SETUP => post(github::complete_github_setup);
        GITHUB_WEBHOOKS => post(github::receive_github_webhook);
        REPO_PUSH_INTENTS => post(repos::create_push_intent);
        REPO_FILES => get(repos::get_files);
        REPO_LANGUAGES => get(repos::get_languages);
        REPO_FILE_CONTENT => get(repos::get_file_content);
        REPO_REQUESTS => get(requests::list_requests).post(requests::start_request);
        REPO_REQUEST_QUEUE => get(request_queue::request_queue);
        REPO_REQUEST_QUEUE_BOOTSTRAP => get(request_queue::request_queue_bootstrap);
        REPO_REQUEST_BACKLOG => get(request_backlog::request_backlog);
        REPO_REQUEST_ASKS => post(requests::open_request_ask);
        REPO_REQUEST_ATTENTION => put(request_queue::apply_attention);
        REPO_REQUEST => get(requests::get_request)
            .patch(requests::edit_request_identity)
            .delete(requests::close_request);
        REPO_REQUEST_WORK => post(requests::start_request_work)
            .delete(requests::release_request_work);
        REPO_REQUEST_CHANGE => post(requests::attach_request_change);
        REPO_REQUEST_LINKS => post(request_links::edit);
        REPO_REQUEST_CHILDREN => get(request_children::get);
        REPO_REQUEST_STATE => get(request_state::get);
        REPO_REQUEST_SUBMIT => post(requests::submit_request);
        REPO_REQUEST_MERGE => post(requests::merge_request);
        REPO_REQUEST_REOPEN => post(requests::reopen_request);
        REPO_REQUEST_CHECKS => get(request_checks::get_request_checks);
        REPO_REQUEST_AUTO_MERGE => get(request_auto_merge::get)
            .post(request_auto_merge::authorize)
            .delete(request_auto_merge::cancel);
        REPO_REQUEST_CHECKS_APPROVE => post(request_checks::approve_request_checks);
        REPO_REQUEST_RATINGS => get(request_ratings::list_request_ratings)
            .post(request_ratings::create_request_rating);
        REPO_REQUEST_INVITEES => put(requests::add_request_invitee)
            .delete(requests::remove_request_invitee);
        REPO_REQUEST_INVITEES_ME => delete(requests::leave_request);
        REPO_REQUEST_REVISIONS => get(request_review::list_request_revisions);
        REPO_REQUEST_REVISION_CONTEXT => post(requests::retired_revision_context);
        REPO_REQUEST_REVISION_FILE_DIFF =>
            get(request_review::comparison::get_request_revision_file_diff);
        REPO_REQUEST_REVISION_COMMIT_FILE_DIFF =>
            get(request_review::get_request_revision_commit_file_diff);
        REPO_REQUEST_ATTACHMENTS => get(request_attachments::list);
        REPO_REQUEST_ATTACHMENT_LIMITS => get(request_attachments::limits);
        REPO_REQUEST_ATTACHMENT_PREPARE => post(request_attachments::prepare);
        REPO_REQUEST_ATTACHMENT => get(request_attachments::get);
        REPO_REQUEST_ATTACHMENT_FINISH => post(request_attachments::finish);
        REPO_REQUEST_ATTACHMENT_RETRY => post(request_attachments::retry);
        REPO_REQUEST_DISCUSSIONS => get(request_discussions::list_discussions)
            .post(request_discussions::create_discussion);
        REPO_REQUEST_DISCUSSION_CHANGES => get(request_discussions::changed_discussions);
        REPO_REQUEST_DISCUSSION_REPLIES => get(request_discussions::list_replies)
            .post(request_discussions::create_reply);
        REPO_REQUEST_DISCUSSION_RESOLVE => post(request_discussions::resolve_discussion);
        REPO_REQUEST_DISCUSSION_REOPEN => post(request_discussions::reopen_discussion);
        REPO_REQUEST_DISCUSSION_REOPEN_AND_REPLY => post(request_discussions::reopen_and_reply);
        REPO_REQUEST_DISCUSSION_READ => put(request_discussions::mark_read);
        REPO_REQUEST_ACTIVITY => get(request_discussions::activity);
        REPO_HISTORY => get(history::get_history_page);
        REPO_HISTORY_ENTRY => get(history::get_history_entry);
        REPO_HISTORY_ENTRY_FILE_DIFF => get(history::get_history_entry_file_diff);
        REPO_MEMBERS => get(repo_collaboration::list_repository_collaboration);
        REPO_INVITES => post(repo_collaboration::create_repository_invite);
        REPO_INVITE => delete(repo_collaboration::delete_repository_invite);
        REPO_INVITE_LINKS => post(repo_collaboration::create_repository_invite_link);
        REPO_INVITE_EMAILS => post(repo_collaboration::create_repository_invite_email);
        REPO_MEMBER => patch(repo_collaboration::update_repository_member)
            .delete(repo_collaboration::delete_repository_member);
        REPOSITORY_INVITE => get(repo_collaboration::get_repository_invite);
        REPOSITORY_INVITE_ACCEPT => post(repo_collaboration::accept_repository_invite);
    };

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
        .layer(middleware::from_fn(http::conditional::etag_json_reads))
        .layer(http::conditional::compression_layer())
        .layer(middleware::from_fn(request_limits::enforce_default_timeout))
        .layer(RequestBodyLimitLayer::new(
            request_limits::DEFAULT_REQUEST_BODY_BYTES,
        ))
        .merge(self_limited_routes())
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
