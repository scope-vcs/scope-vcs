mod request_diffs;

use super::*;
use crate::{
    auth::agent::verified_agent_token,
    clerk_backend::{ClerkOAuthAccessToken, ClerkOAuthTokenCheck},
    config::public_mcp_resource,
};
use axum::response::IntoResponse;
use scope_api_contract::routes;
use serde_json::{Value, json};
use std::time::Duration;

mod log_search;

const OWNER_AGENT: &str = "Bearer oat_owner";
const OUTSIDER_AGENT: &str = "Bearer oat_outsider";
const OUTSIDER_ID: &str = "user_outsider";
const OUTSIDER_EMAIL: &str = "outsider@example.com";

async fn signed_in_app() -> (AppState, axum::Router) {
    let state = test_state_with_repo();
    cache_test_jwks(&state);
    set_test_file_zones(&state, &[("/secret.txt", "private")]).await;
    let files = [("/README.md", "hello"), ("/secret.txt", "owner only")];
    seed_main(&state, "initial", &files).await;
    let app = router(state.clone());
    for session in [
        bearer_header(),
        bearer_header_for(OUTSIDER_ID, OUTSIDER_EMAIL),
    ] {
        app.get("/v1/repos/owner/repo", &session)
            .expect_status(StatusCode::OK)
            .await;
    }
    (state, app)
}

fn grant(state: &AppState, bearer: &str, subject: &str, scopes: &[&str], audience: &str) {
    grant_until(
        state,
        bearer,
        subject,
        scopes,
        audience,
        Some(unix_now() + 3_600),
    );
}

fn grant_until(
    state: &AppState,
    bearer: &str,
    subject: &str,
    scopes: &[&str],
    audience: &str,
    expires_at_unix: Option<u64>,
) {
    script_clerk_answer(
        state,
        bearer,
        ClerkOAuthTokenCheck::Active(ClerkOAuthAccessToken {
            subject: subject.to_string(),
            scopes: scopes.iter().map(|scope| scope.to_string()).collect(),
            audiences: vec![audience.to_string()],
            expires_at_unix,
        }),
    );
}

fn script_clerk_answer(state: &AppState, bearer: &str, answer: ClerkOAuthTokenCheck) {
    scripted_clerk(state)
        .oauth_tokens
        .lock()
        .unwrap()
        .insert(bearer.trim_start_matches("Bearer ").to_string(), answer);
}

async fn pass_time(duration: Duration) {
    tokio::time::pause();
    tokio::time::advance(duration).await;
    tokio::time::resume();
}

async fn rpc(app: &axum::Router, bearer: Option<&str>, body: Value) -> Response {
    let mut request = Request::builder()
        .method("POST")
        .uri(routes::MCP)
        .header(CONTENT_TYPE, "application/json");
    if let Some(bearer) = bearer {
        request = request.header(AUTHORIZATION, bearer);
    }
    app.clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap()
}

fn legacy_call(tool: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": arguments },
    })
}

fn challenge(response: &Response) -> String {
    response.headers()[WWW_AUTHENTICATE]
        .to_str()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn an_agent_without_a_token_is_sent_to_sign_in_through_the_resource_metadata() {
    let (_, app) = signed_in_app().await;

    let refused = rpc(&app, None, legacy_call("repo_list", json!({}))).await;

    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    let challenge = challenge(&refused);
    assert!(challenge.contains(r#"scope="read""#), "{challenge}");
    let metadata_url = challenge
        .split(r#"resource_metadata=""#)
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap();
    let metadata_path = metadata_url
        .strip_prefix(crate::config::LOCAL_API_ORIGIN)
        .unwrap_or(metadata_url);
    let metadata = app.get(metadata_path, None).ok().await;
    assert_eq!(metadata["resource"], public_mcp_resource().unwrap());
    assert_eq!(
        metadata["authorization_servers"],
        json!([TEST_CLERK_ISSUER])
    );
}

#[tokio::test]
async fn only_active_agent_tokens_issued_for_this_endpoint_reach_the_tools() {
    let (state, app) = signed_in_app().await;
    let resource = public_mcp_resource().unwrap();
    grant(
        &state,
        "Bearer oat_elsewhere",
        TEST_CLERK_USER_ID,
        &["read"],
        "https://elsewhere.example/mcp",
    );
    grant(
        &state,
        "Bearer oat_stranger",
        "user_never_signed_in",
        &["read"],
        &resource,
    );
    grant(
        &state,
        OWNER_AGENT,
        TEST_CLERK_USER_ID,
        &["read"],
        &resource,
    );

    for refused in [
        "Bearer oat_revoked",
        "Bearer oat_elsewhere",
        "Bearer oat_stranger",
        &bearer_header(),
    ] {
        let response = rpc(&app, Some(refused), legacy_call("repo_list", json!({}))).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{refused}");
    }
    let listed = expect_json(
        rpc(&app, Some(OWNER_AGENT), legacy_call("repo_list", json!({}))).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(listed["result"]["isError"], false);
    assert_eq!(
        listed["result"]["structuredContent"]["repositories"][0]["name"],
        "repo"
    );
}

#[tokio::test]
async fn a_verified_agent_token_is_checked_with_clerk_again_after_five_minutes() {
    const OUTAGE_AGENT: &str = "Bearer oat_outage";
    let (state, app) = signed_in_app().await;
    let resource = public_mcp_resource().unwrap();
    let list = async |agent: &str| {
        rpc(&app, Some(agent), legacy_call("repo_list", json!({})))
            .await
            .status()
    };
    for agent in [OWNER_AGENT, OUTAGE_AGENT] {
        grant(&state, agent, TEST_CLERK_USER_ID, &["read"], &resource);
        assert_eq!(list(agent).await, StatusCode::OK);
    }
    script_clerk_answer(&state, OWNER_AGENT, ClerkOAuthTokenCheck::Inactive);
    script_clerk_answer(
        &state,
        OUTAGE_AGENT,
        ClerkOAuthTokenCheck::Unavailable("Clerk answered 503".into()),
    );

    pass_time(Duration::from_secs(290)).await;
    for agent in [OWNER_AGENT, OUTAGE_AGENT] {
        assert_eq!(list(agent).await, StatusCode::OK, "{agent}");
    }

    pass_time(Duration::from_secs(10)).await;
    assert_eq!(list(OWNER_AGENT).await, StatusCode::UNAUTHORIZED);
    assert_eq!(list(OUTAGE_AGENT).await, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn a_remembered_agent_token_is_refused_once_it_expires() {
    let state = AppState::test_state();
    let now = unix_now();
    grant_until(
        &state,
        OWNER_AGENT,
        TEST_CLERK_USER_ID,
        &["read"],
        "resource",
        Some(now + 60),
    );
    let token = OWNER_AGENT.trim_start_matches("Bearer ");
    verified_agent_token(&state, token, now).await.unwrap();
    script_clerk_answer(&state, OWNER_AGENT, ClerkOAuthTokenCheck::Inactive);

    verified_agent_token(&state, token, now + 59).await.unwrap();
    let expired = verified_agent_token(&state, token, now + 60).await;
    assert_eq!(
        expired.unwrap_err().into_response().status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn a_deleted_account_loses_its_sessions_and_remembered_agent_token() {
    let (state, app) = signed_in_app().await;
    let resource = public_mcp_resource().unwrap();
    let cli = cli_bearer(&app).await;
    let session = async |bearer: &str| app.get("/v1/session", bearer).await.status();
    let list = async |agent: &str| {
        rpc(&app, Some(agent), legacy_call("repo_list", json!({})))
            .await
            .status()
    };
    grant(
        &state,
        OWNER_AGENT,
        TEST_CLERK_USER_ID,
        &["read"],
        &resource,
    );
    grant(&state, OUTSIDER_AGENT, OUTSIDER_ID, &["read"], &resource);
    assert_eq!(list(OUTSIDER_AGENT).await, StatusCode::OK);
    app.delete(
        "/v1/account",
        &bearer_header_for(OUTSIDER_ID, OUTSIDER_EMAIL),
    )
    .expect_status(StatusCode::NO_CONTENT)
    .await;
    assert_eq!(list(OUTSIDER_AGENT).await, StatusCode::UNAUTHORIZED);

    for bearer in [&cli, &bearer_header()] {
        assert_eq!(session(bearer).await, StatusCode::OK);
    }
    assert_eq!(list(OWNER_AGENT).await, StatusCode::OK);
    let deleted_without_an_invalidation = state
        .metadata
        .auth()
        .delete_account(&test_owner_id(), unix_now())
        .await;
    deleted_without_an_invalidation.unwrap();
    assert_eq!(list(OWNER_AGENT).await, StatusCode::OK);
    assert_eq!(session(&cli).await, StatusCode::OK);

    pass_time(Duration::from_secs(15)).await;
    for bearer in [&cli, &bearer_header()] {
        assert_eq!(session(bearer).await, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(list(OWNER_AGENT).await, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_tool_needs_its_permission_and_reads_only_what_the_signed_in_user_can() {
    let (mut state, _) = signed_in_app().await;
    let (analytics, recording) = scope_product_analytics::ProductAnalytics::recording();
    state.product_analytics = analytics;
    let app = router(state.clone());
    let resource = public_mcp_resource().unwrap();
    grant(
        &state,
        "Bearer oat_profile",
        TEST_CLERK_USER_ID,
        &["profile", "email"],
        &resource,
    );
    grant(
        &state,
        OWNER_AGENT,
        TEST_CLERK_USER_ID,
        &["read"],
        &resource,
    );
    grant(&state, OUTSIDER_AGENT, OUTSIDER_ID, &["read"], &resource);
    let read_secret = legacy_call(
        "file_read",
        json!({ "repo": "owner/repo", "path": "secret.txt" }),
    );

    let unscoped = rpc(&app, Some("Bearer oat_profile"), read_secret.clone()).await;
    assert_eq!(unscoped.status(), StatusCode::FORBIDDEN);
    let challenge = challenge(&unscoped);
    assert!(
        challenge.contains(r#"error="insufficient_scope""#),
        "{challenge}"
    );
    assert!(challenge.contains(r#"scope="read""#), "{challenge}");

    let owner = expect_json(
        rpc(&app, Some(OWNER_AGENT), read_secret.clone()).await,
        StatusCode::OK,
    )
    .await;
    let http = app
        .get(
            "/v1/repos/owner/repo/files/content?path=secret.txt",
            &bearer_header(),
        )
        .ok()
        .await;
    assert_eq!(owner["result"]["structuredContent"], http);

    let outsider = expect_json(
        rpc(&app, Some(OUTSIDER_AGENT), read_secret).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(outsider["result"]["isError"], true);
    assert!(
        outsider["result"]["structuredContent"]
            .get("content")
            .is_none()
    );

    let unknown = rpc(
        &app,
        Some(OWNER_AGENT),
        legacy_call("repo_delete", json!({})),
    )
    .await;
    assert_eq!(unknown.status(), StatusCode::OK);
    assert_eq!(recording.event_names(), ["mcp:tool_call"; 4]);
    let calls = (0..4)
        .map(|index| {
            (
                recording.property(index, "tool").unwrap(),
                recording.property(index, "outcome").unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        calls,
        [
            ("file_read".into(), "permission_denied".into()),
            ("file_read".into(), "ok".into()),
            ("file_read".into(), "not_found".into()),
            ("unknown".into(), "invalid_arguments".into()),
        ]
    );
    assert_eq!(recording.property(0, "protocol_era"), Some("legacy".into()));
    assert_eq!(recording.property(0, "source"), Some("mcp".into()));
    assert!(recording.property(0, "duration_ms").unwrap().is_u64());
}

#[tokio::test]
async fn presentation_writes_require_separate_consent_and_an_explicit_replacement_or_clear() {
    const PUBLISHER: &str = "Bearer oat_publisher";
    const PUBLISH: &str = "request_presentation_publish";
    const SHOW: &str = "request_presentation_show";

    let (state, app) = signed_in_app().await;
    let resource = public_mcp_resource().unwrap();
    grant(
        &state,
        OWNER_AGENT,
        TEST_CLERK_USER_ID,
        &["read"],
        &resource,
    );
    grant(
        &state,
        PUBLISHER,
        TEST_CLERK_USER_ID,
        &["presentation:publish"],
        &resource,
    );
    grant(
        &state,
        OUTSIDER_AGENT,
        OUTSIDER_ID,
        &["read", "presentation:publish"],
        &resource,
    );
    let ask = requests::open_ask(&app, &bearer_header(), "Retry uploads", Some("private")).await;
    let request = expect_json(ask, StatusCode::OK).await["request"]["id"].clone();
    let target = json!({ "repo": TEST_REPO_ID, "request": request });
    let call = async |agent: &str, name: &str, args: Value| {
        let response = rpc(&app, Some(agent), legacy_call(name, args)).await;
        expect_json(response, StatusCode::OK).await["result"].clone()
    };
    let current = call(OWNER_AGENT, SHOW, target.clone()).await;
    let mut args = target.clone();
    args["expected_version"] = current["structuredContent"]["version"].clone();
    args["expected_revision_id"] = current["structuredContent"]["revision_id"].clone();
    args["presentation"] = json!({ "html": "<scope-title/>", "visuals": {} });

    let denied = rpc(&app, Some(OWNER_AGENT), legacy_call(PUBLISH, args.clone())).await;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert!(challenge(&denied).contains(r#"scope="presentation:publish""#));
    let denied = rpc(&app, Some(PUBLISHER), legacy_call(SHOW, target.clone())).await;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        call(OUTSIDER_AGENT, PUBLISH, args.clone()).await["isError"],
        true
    );

    let saved = call(PUBLISHER, PUBLISH, args.clone()).await;
    assert_eq!(saved["isError"], false, "{saved}");
    args["expected_version"] = saved["structuredContent"]["version"].clone();
    let presentation = args
        .as_object_mut()
        .unwrap()
        .remove("presentation")
        .unwrap();
    assert_eq!(
        call(PUBLISHER, PUBLISH, args.clone()).await["isError"],
        true
    );
    let shown = call(OWNER_AGENT, SHOW, target.clone()).await;
    assert_eq!(shown["structuredContent"]["presentation"], presentation);
    assert!(shown["structuredContent"]["content_warning"].is_string());
    assert_eq!(
        call(OUTSIDER_AGENT, SHOW, target.clone()).await["isError"],
        true
    );

    args["presentation"] = Value::Null;
    let cleared = call(PUBLISHER, PUBLISH, args).await;
    assert_eq!(cleared["isError"], false, "{cleared}");
    let shown = call(OWNER_AGENT, SHOW, target).await;
    assert_eq!(shown["isError"], false, "{shown}");
    assert!(shown["structuredContent"]["presentation"].is_null());
}

#[tokio::test]
async fn home_writes_require_home_consent_an_explicit_target_and_an_explicit_clear() {
    const PUBLISHER: &str = "Bearer oat_home";
    let (state, app) = signed_in_app().await;
    let resource = public_mcp_resource().unwrap();
    grant(
        &state,
        OWNER_AGENT,
        TEST_CLERK_USER_ID,
        &["read", "presentation:publish"],
        &resource,
    );
    grant(
        &state,
        PUBLISHER,
        TEST_CLERK_USER_ID,
        &["home:publish"],
        &resource,
    );
    grant(
        &state,
        OUTSIDER_AGENT,
        OUTSIDER_ID,
        &["home:publish"],
        &resource,
    );
    let call = async |agent: &str, name: &str, args: Value| {
        let response = rpc(&app, Some(agent), legacy_call(name, args)).await;
        expect_json(response, StatusCode::OK).await["result"].clone()
    };
    let target = json!({"repo": TEST_REPO_ID, "target": "repository"});
    let mut args = target.clone();
    args["expected_version"] = json!(0);
    args["html"] = json!("<scope-files/>");
    let denied = rpc(
        &app,
        Some(OWNER_AGENT),
        legacy_call("home_publish", args.clone()),
    )
    .await;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert!(challenge(&denied).contains(r#"scope="home:publish""#));
    assert_eq!(
        call(OUTSIDER_AGENT, "home_publish", args.clone()).await["isError"],
        true
    );

    args.as_object_mut().unwrap().remove("target");
    assert_eq!(
        call(PUBLISHER, "home_publish", args.clone()).await["isError"],
        true
    );
    args["target"] = target["target"].clone();
    let saved = call(PUBLISHER, "home_publish", args.clone()).await;
    assert_eq!(saved["isError"], false, "{saved}");
    args["expected_version"] = saved["structuredContent"]["version"].clone();
    let html = args.as_object_mut().unwrap().remove("html").unwrap();
    assert_eq!(
        call(PUBLISHER, "home_publish", args.clone()).await["isError"],
        true
    );
    let shown = call(OWNER_AGENT, "home_show", target.clone()).await;
    assert_eq!(shown["structuredContent"]["html"], html);
    assert!(shown["structuredContent"]["content_warning"].is_string());

    args["html"] = Value::Null;
    let cleared = call(PUBLISHER, "home_publish", args).await;
    assert_eq!(cleared["isError"], false, "{cleared}");
    let shown = call(OWNER_AGENT, "home_show", target).await;
    assert_eq!(shown["isError"], false, "{shown}");
    assert!(shown["structuredContent"]["html"].is_null());
}

#[tokio::test]
async fn theme_preview_resolves_private_layers_without_saving_and_writes_need_separate_consent() {
    const PUBLISHER: &str = "Bearer oat_theme_publish";
    const READER: &str = "Bearer oat_theme_read";
    let (state, app) = signed_in_app().await;
    let resource = public_mcp_resource().unwrap();
    grant(
        &state,
        OWNER_AGENT,
        TEST_CLERK_USER_ID,
        &["read", "home:publish"],
        &resource,
    );
    grant(
        &state,
        PUBLISHER,
        TEST_CLERK_USER_ID,
        &["theme:publish"],
        &resource,
    );
    grant(
        &state,
        READER,
        TEST_CLERK_USER_ID,
        &["theme:read"],
        &resource,
    );
    grant(
        &state,
        OUTSIDER_AGENT,
        OUTSIDER_ID,
        &["theme:publish"],
        &resource,
    );
    let call = async |agent: &str, name: &str, args: Value| {
        let response = rpc(&app, Some(agent), legacy_call(name, args)).await;
        expect_json(response, StatusCode::OK).await["result"].clone()
    };
    let account =
        json!({"target": "account", "expected_version": 0, "theme": r#"{"syntax":"nord"}"#});
    let target = json!({"target": "repository", "repo": TEST_REPO_ID});
    let mut preview = target.clone();
    preview["theme"] = json!(r#"{"density":"compact","motion":"system"}"#);
    let mut publish = preview.clone();
    publish["expected_version"] = json!(0);
    let mut clear = target.clone();
    clear["expected_version"] = json!(0);
    for (agent, name, args, scope) in [
        (
            OWNER_AGENT,
            "theme_show",
            json!({"target":"account"}),
            "theme:read",
        ),
        (PUBLISHER, "theme_preview", preview.clone(), "theme:read"),
        (
            OWNER_AGENT,
            "theme_publish",
            account.clone(),
            "theme:publish",
        ),
        (READER, "theme_clear", clear.clone(), "theme:publish"),
    ] {
        let denied = rpc(&app, Some(agent), legacy_call(name, args)).await;
        assert_eq!(denied.status(), StatusCode::FORBIDDEN, "{name}");
        assert!(challenge(&denied).contains(&format!(r#"scope="{scope}""#)));
    }
    app.get(routes::ACCOUNT_THEME, OWNER_AGENT)
        .expect_status(StatusCode::UNAUTHORIZED)
        .await;
    app.put(
        routes::repo_theme("owner", "repo", "repository"),
        OWNER_AGENT,
        json!({"expected_version": 0, "theme": preview["theme"]}),
    )
    .expect_status(StatusCode::UNAUTHORIZED)
    .await;
    assert_eq!(
        call(OUTSIDER_AGENT, "theme_publish", publish.clone()).await["isError"],
        true
    );
    let saved = call(PUBLISHER, "theme_publish", account).await;
    assert_eq!(saved["isError"], false, "{saved}");
    app.put(
        routes::repo_theme("owner", "repo", "personal"),
        &bearer_header(),
        json!({"expected_version": 0, "theme": r#"{"motion":"reduced"}"#}),
    )
    .ok()
    .await;
    let proposed = call(READER, "theme_preview", preview).await;
    assert_eq!(proposed["isError"], false, "{proposed}");
    let resolved = &proposed["structuredContent"]["resolved"];
    assert_eq!(resolved["syntax"], "nord");
    assert_eq!(resolved["density"], "compact");
    assert_eq!(resolved["motion"], "reduced");

    let saved = call(PUBLISHER, "theme_publish", publish.clone()).await;
    assert_eq!(saved["isError"], false, "{saved}");
    assert_eq!(
        call(PUBLISHER, "theme_clear", clear.clone()).await["isError"],
        true
    );
    clear["expected_version"] = saved["structuredContent"]["version"].clone();
    let mut implicit_clear = clear.clone();
    implicit_clear["theme"] = Value::Null;
    assert_eq!(
        call(PUBLISHER, "theme_publish", implicit_clear).await["isError"],
        true
    );
    let shown = call(READER, "theme_show", target.clone()).await;
    assert_eq!(shown["structuredContent"]["theme"], publish["theme"]);
    assert_eq!(&shown["structuredContent"]["resolved"], resolved);
    let cleared = call(PUBLISHER, "theme_clear", clear).await;
    assert_eq!(cleared["isError"], false, "{cleared}");
    let shown = call(READER, "theme_show", target).await;
    assert_eq!(shown["isError"], false, "{shown}");
    assert!(shown["structuredContent"]["theme"].is_null());
}

#[tokio::test]
async fn request_diff_sends_hunks_and_explains_revisions_from_before_native_storage() {
    use super::native_vcs::{member, native, owner};
    let native = native().await;
    native.seed_main().await;
    let resource = public_mcp_resource().unwrap();
    grant(
        &native.state,
        OWNER_AGENT,
        TEST_CLERK_USER_ID,
        &["read"],
        &resource,
    );
    let request_id = native.start_request_id(&member(), "hunks", "public").await;
    let revised = native
        .revise_files(
            ("public", &member()),
            &request_id,
            &[("/README.md", b"edited\n")],
        )
        .await;
    let latest = native
        .revise_files(
            ("public", &member()),
            &request_id,
            &[("/docs/later.md", b"later\n")],
        )
        .await;
    native.submit(&member(), &request_id).await;
    let repo = format!("{TEST_REPO_OWNER}/{TEST_REPO_NAME}");
    let call = |tool: &'static str, arguments: Value| {
        let app = native.app.clone();
        async move {
            expect_json(
                rpc(&app, Some(OWNER_AGENT), legacy_call(tool, arguments)).await,
                StatusCode::OK,
            )
            .await["result"]
                .clone()
        }
    };
    let file = |format: Option<&str>| {
        let mut arguments = json!({
            "repo": repo,
            "request": request_id,
            "revision": revised.revision_id,
            "path": "README.md",
        });
        if let Some(format) = format {
            arguments["format"] = json!(format);
        }
        call("request_diff", arguments)
    };

    let hunks = file(None).await;
    assert_eq!(hunks["isError"], false, "{hunks}");
    let unified = hunks["structuredContent"]["patch"]["unified"]
        .as_str()
        .unwrap();
    assert!(unified.contains("\n+edited\n"), "{unified}");
    assert_eq!(hunks["structuredContent"]["old_content"], Value::Null);
    assert_eq!(hunks["structuredContent"]["new_content"], Value::Null);
    let full = file(Some("full")).await;
    assert_eq!(full["structuredContent"]["patch"], Value::Null);
    assert_eq!(
        full["structuredContent"]["new_content"],
        json!({ "kind": "text", "text": "edited\n" })
    );

    for (revision, listed, unlisted) in [
        (None, &latest, &revised),
        (Some(&revised.revision_id), &revised, &latest),
    ] {
        let query = revision.map_or(String::new(), |id| format!("?revision={id}"));
        let mut expected = native.changes(&owner(), &request_id, &query).await;
        for entry in expected["revisions"].as_array_mut().unwrap() {
            assert_eq!(entry["commits"][0]["files"].as_array().unwrap().len(), 1);
            if entry["id"] == json!(unlisted.revision_id) {
                entry["commits"][0]["files"] = json!([]);
            }
        }
        assert_eq!(expected["review_revision_id"], json!(listed.revision_id));
        let mut arguments = json!({ "repo": repo, "request": request_id });
        if let Some(revision) = revision {
            arguments["revision"] = json!(revision);
        }
        let listing = call("request_diff", arguments).await;
        assert_eq!(listing["structuredContent"], expected);
    }

    native
        .state
        .metadata
        .admin()
        .execute_for_tests(&format!(
            "DELETE FROM scope_vcs_request_revisions WHERE request_id = '{request_id}'"
        ))
        .await
        .unwrap();
    let listing = call(
        "request_diff",
        json!({ "repo": repo, "request": request_id }),
    )
    .await;
    assert_eq!(listing["structuredContent"]["comparison"], Value::Null);
    assert_eq!(
        listing["structuredContent"]["revisions"][0]["inspection"],
        "Unavailable"
    );
    let read = call(
        "file_read",
        json!({ "repo": repo, "path": "README.md", "request": request_id }),
    )
    .await;
    for missing in [file(None).await, read] {
        assert_eq!(missing["isError"], true, "{missing}");
        let text = missing["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains("pushed before the repository moved to native Scope VCS"),
            "{text}"
        );
    }
}

#[tokio::test]
async fn request_backlog_matches_http_for_filtered_pages_and_view_access() {
    let (state, app) = signed_in_app().await;
    let resource = public_mcp_resource().unwrap();
    grant(
        &state,
        OWNER_AGENT,
        TEST_CLERK_USER_ID,
        &["read"],
        &resource,
    );
    grant(&state, OUTSIDER_AGENT, OUTSIDER_ID, &["read"], &resource);
    let owner = bearer_header();
    for (title, view) in [
        ("Retry sync", "public"),
        ("Retry downloads", "public"),
        ("Retry uploads", "public"),
        ("Fix login", "public"),
        ("Retry imports", "private"),
    ] {
        let response = requests::open_ask(&app, &owner, title, Some(view)).await;
        expect_json(response, StatusCode::OK).await;
    }
    app.post(
        "/v1/repos/owner/repo/requests/r-1/change",
        &owner,
        r#"{"name":"retry-sync"}"#,
    )
    .ok()
    .await;

    let call = async |agent: &str, args: Value| {
        let response = rpc(&app, Some(agent), legacy_call("request_backlog", args)).await;
        expect_json(response, StatusCode::OK).await["result"].clone()
    };
    let mine = call(OWNER_AGENT, json!({"repo": TEST_REPO_ID, "working": "me"})).await;
    assert_eq!(mine["structuredContent"]["total"], 1);
    assert_eq!(mine["structuredContent"]["requests"][0]["handle"], "r-1");
    let public = call(
        OUTSIDER_AGENT,
        json!({"repo": TEST_REPO_ID, "working": "anyone"}),
    )
    .await;
    assert_eq!(public["structuredContent"]["total"], 4);
    assert_eq!(public["structuredContent"]["requests"][0]["handle"], "r-1");

    let mut args = json!({
        "repo": TEST_REPO_ID, "working": "nobody", "sort": "newest",
        "view": "public", "search": "Retry", "limit": 1,
    });
    let mut path = format!(
        "/v1/repos/{TEST_REPO_ID}/requests/backlog?working=nobody&sort=newest&view=public&search=Retry&limit=1"
    );
    for title in ["Retry uploads", "Retry downloads"] {
        let http = app.get(&path, &owner).ok().await;
        let page = call(OWNER_AGENT, args.clone()).await;
        assert_eq!(page["structuredContent"], http);
        assert_eq!(http["total"], 2);
        assert_eq!(http["requests"][0]["title"], title);
        if let Some(cursor) = http["next_cursor"].as_str() {
            args["cursor"] = json!(cursor);
            path.push_str(&format!("&cursor={cursor}"));
        }
    }

    let denied = call(
        OUTSIDER_AGENT,
        json!({"repo": TEST_REPO_ID, "view": "private"}),
    )
    .await;
    assert_eq!(denied["isError"], true);
    assert!(denied["structuredContent"]["requests"].is_null());
}

#[tokio::test]
async fn agents_search_only_visible_builds_and_compare_without_leaking_whole_logs() {
    use scope_domain::github::workflow_jobs::{GitHubJobLog, GitHubJobLogState};
    let (mut state, _) = signed_in_app().await;
    let _fake = github_checks::connect_github(&mut state, &[]).await;
    let app = router(state.clone());
    let resource = public_mcp_resource().unwrap();
    grant(
        &state,
        OWNER_AGENT,
        TEST_CLERK_USER_ID,
        &["read"],
        &resource,
    );
    grant(&state, OUTSIDER_AGENT, OUTSIDER_ID, &["read"], &resource);
    let call = async |agent: &str, tool: &str, mut args: Value| {
        args["repo"] = json!(TEST_REPO_ID);
        let response = rpc(&app, Some(agent), legacy_call(tool, args)).await;
        expect_json(response, StatusCode::OK).await["result"].clone()
    };
    for run in 1..=18 {
        let text = if run == 1 {
            format!(
                "unrelated output\n{}[x].*\n{}",
                "界".repeat(210),
                "[x].*\n".repeat(16)
            )
        } else {
            "no match".to_owned()
        };
        let log = GitHubJobLogState::Kept(GitHubJobLog {
            text,
            truncated: run == 1,
        });
        github_checks::failed_run(&state, TEST_REPO_ID, run, log).await;
    }
    github_checks::failed_run(&state, TEST_REPO_ID, 19, GitHubJobLogState::Expired).await;
    state
        .metadata
        .repositories()
        .queue_github_workflow_job_read(
            TEST_REPO_ID,
            fake_github::GITHUB_REPOSITORY_ID,
            19,
            unix_now(),
        )
        .await
        .unwrap();
    let mut other = test_repo(&test_owner_id());
    other.record.id = "owner/other".into();
    other.record.name = "other".into();
    other.record.incarnation_id = "repoi_other".into();
    replace_test_repo(&state, other).await;
    github_checks::failed_run(
        &state,
        "owner/other",
        20,
        GitHubJobLogState::Kept(GitHubJobLog {
            text: "private [x].*".into(),
            truncated: false,
        }),
    )
    .await;
    let compare = json!({"run_id":"19","baseline_run_id":1});
    let history = json!({"query":"[x].*"});
    let job = json!({"run_id":"1","job_id":10,"query":"[x].*"});
    for (tool, args) in [
        ("ci_runs", json!({})),
        ("ci_run_compare", compare.clone()),
        ("ci_log_search", history.clone()),
        ("ci_log_search", job.clone()),
    ] {
        assert_eq!(call(OUTSIDER_AGENT, tool, args).await["isError"], true);
    }
    let runs = call(OWNER_AGENT, "ci_runs", json!({"workflow":"ci"})).await;
    assert_eq!(
        runs["structuredContent"]["github"]["workflow_runs"][0]["id"],
        19
    );
    let compared = call(OWNER_AGENT, "ci_run_compare", compare).await;
    assert_eq!(
        compared["structuredContent"]["current"]["refresh_pending"],
        true
    );
    let jobs = &compared["structuredContent"]["jobs"]["test"];
    assert_eq!(jobs["current"][0]["job_id"], 190);
    assert_eq!(jobs["baseline"][0]["job_id"], 10);
    assert!(!compared.to_string().contains("unrelated output"));
    let search = async |args| call(OWNER_AGENT, "ci_log_search", args).await;
    let first = search(json!({"query":"no match"})).await;
    let cursor = &first["structuredContent"]["next_cursor"];
    let last = search(json!({"query":"no match","cursor":cursor})).await;
    assert_eq!(last["structuredContent"]["matches"][0]["run_id"], 2);
    let found = search(history).await;
    assert_eq!(found["structuredContent"]["logs_searched"], 18);
    assert_eq!(found["structuredContent"]["logs_unavailable"], 1);
    assert_eq!(
        found["structuredContent"]["matches"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(found["structuredContent"]["truncated_logs"], 1);
    let hit = &found["structuredContent"]["matches"][0];
    assert_eq!(hit["job_id"], 10);
    assert_eq!(hit["match"]["line"], 2);
    assert!(hit["match"]["text"].as_str().unwrap().ends_with("[x].*"));
    assert_eq!(hit["match"]["clipped"], true);
    let mut job = job;
    let page = search(job.clone()).await;
    assert_eq!(page["structuredContent"]["truncated"], true);
    job["cursor"] = page["structuredContent"]["next_cursor"].clone();
    let last = search(job).await;
    assert_eq!(last["structuredContent"]["matches"][0]["line"], 18);
    assert_eq!(last["structuredContent"]["next_cursor"], Value::Null);
    let wrong = search(json!({"run_id":19,"job_id":10,"query":"[x].*"})).await;
    assert_eq!(wrong["isError"], true);
    let expired = search(json!({"run_id":19,"job_id":190,"query":"[x].*"})).await;
    assert_eq!(expired["structuredContent"]["state"], "expired");
}
