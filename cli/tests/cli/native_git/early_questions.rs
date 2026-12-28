use super::{
    commit,
    fake::{Native, checks, summary},
    main_base,
};
use crate::support::*;
use axum::{
    Json, Router,
    body::Bytes,
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::sync::Barrier;

const REPO: &str = "/v1/repos/owner/repo";

fn answer(path: &str) -> Value {
    let request = || request_detail(summary("mine", main_base(), "usr_test", "private"));
    match path.strip_prefix(REPO) {
        None => session_response("usr_test", "owner", "o@example.test"),
        Some("") => repository_response(json!({"access": {"actor": "Owner", "view": "private"}})),
        Some("/requests/queue") => json!({"requests": [], "next_cursor": null}),
        Some("/requests/req_mine") => request(),
        Some("/requests/req_mine/checks") => checks("req_mine"),
        Some("/requests/req_mine/state") => {
            let mut detail = request();
            detail["request"]["activity_version"] = json!(1);
            json!({
                "viewer": null, "detail": detail, "checks": checks("req_mine"),
                "auto_merge": {"request_id": "req_mine", "revision_id": null, "head_oid": null, "intent": null, "waiting_reason": null, "can_enable": false, "can_cancel": false},
            })
        }
        Some("/requests/req_mine/activity") => json!({"events": [], "through_position": 1}),
        Some("/requests/req_mine/dependencies") => {
            json!({"status": "Pending", "error": null, "diff": null})
        }
        Some(other) => panic!("unexpected question {other}"),
    }
}

fn refusal(status: StatusCode, message: &str) -> Response {
    let code = if status == StatusCode::NOT_FOUND {
        "not_found"
    } else {
        "forbidden"
    };
    (status, Json(json!({"code": code, "message": message}))).into_response()
}

#[test]
fn a_command_asks_its_independent_questions_at_the_same_time() {
    let cwd = TempDir::new("early-questions");
    let inspect = |command: &[&str], together: &[usize]| {
        let rounds: Vec<_> = together
            .iter()
            .flat_map(|size| std::iter::repeat_n(Arc::new(Barrier::new(*size)), *size))
            .collect();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        let server = TestServer::new(Router::new().fallback(move |uri: Uri| {
            let round = {
                let mut seen = seen.lock().unwrap();
                seen.push(uri.path().to_string());
                rounds[seen.len() - 1].clone()
            };
            async move {
                round.wait().await;
                Json(answer(uri.path()))
            }
        }));
        let output = server
            .command(cwd.path())
            .args(["--json", "--non-interactive", "--repo", "owner/repo"])
            .args(command)
            .output()
            .unwrap();
        assert_success(&output, &format!("{command:?}"));
        assert_eq!(asked.lock().unwrap().len(), together.iter().sum::<usize>());
    };
    inspect(&["request", "show", "req_mine"], &[3, 2]);
    inspect(&["request", "ci", "req_mine"], &[4]);
    inspect(&["request", "list"], &[4]);
}

#[test]
fn the_first_refusal_is_the_one_reported_when_every_question_fails() {
    let cwd = TempDir::new("early-refusals");
    let refused = |session: StatusCode, repo: StatusCode| {
        let server = TestServer::new(Router::new().fallback(move |uri: Uri| async move {
            match uri.path() {
                "/v1/cli/session" if session == StatusCode::OK => {
                    Json(answer(uri.path())).into_response()
                }
                "/v1/cli/session" => refusal(session, "session refused"),
                REPO if repo == StatusCode::OK => Json(answer(uri.path())).into_response(),
                REPO => refusal(repo, "no such repository"),
                _ => refusal(StatusCode::FORBIDDEN, "no such request"),
            }
        }));
        let error = scope_json_error(
            server
                .command(cwd.path())
                .args(["--json", "--non-interactive", "--repo", "owner/repo"])
                .args(["request", "ci", "req_mine"]),
        );
        error["message"].as_str().unwrap().to_string()
    };
    let signed_out = refused(StatusCode::UNAUTHORIZED, StatusCode::NOT_FOUND);
    assert!(signed_out.starts_with("not signed in"), "{signed_out}");
    assert_eq!(
        refused(StatusCode::OK, StatusCode::NOT_FOUND),
        "no such repository"
    );
    assert_eq!(refused(StatusCode::OK, StatusCode::OK), "no such request");
}

#[test]
fn answers_asked_with_a_replaced_login_are_asked_again() {
    let current = Arc::new(Mutex::new("test-token".to_string()));
    let arrived = Arc::new(Barrier::new(3));
    let respond = move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| async move {
        let token = headers[header::AUTHORIZATION].to_str().unwrap()["Bearer ".len()..].to_string();
        if method == Method::POST {
            let proposed: Value = serde_json::from_slice(&body).unwrap();
            *current.lock().unwrap() = proposed["session_token"].as_str().unwrap().to_string();
            return StatusCode::NO_CONTENT.into_response();
        }
        if token == "test-token" {
            arrived.wait().await;
        }
        let mut answer = answer(uri.path());
        if uri.path() == "/v1/cli/session" {
            answer["token_rotation_due"] = json!(true);
        } else if token == "test-token" {
            return refusal(StatusCode::FORBIDDEN, "answered for the old login");
        }
        assert_eq!(token, *current.lock().unwrap());
        Json(answer).into_response()
    };
    let server = TestServer::new(Router::new().fallback(respond));
    let cwd = TempDir::new("early-replaced-login");
    let status = scope_json(
        server
            .command(cwd.path())
            .args(["--json", "--non-interactive", "--repo", "owner/repo"])
            .args(["request", "status", "--request", "req_mine"]),
    );
    assert_eq!(status["result"]["request"]["id"], "req_mine");
}

#[test]
fn a_push_checks_the_request_again_right_before_uploading() {
    let native = Native::start();
    let work = native.checkout("work");
    native.scope(&work, ["request", "start", "feature"]);
    commit(&work, "feature.txt", "one\n");
    native.scope(&work, ["request", "push"]);
    commit(&work, "feature.txt", "two\n");
    native.fake.seen.lock().unwrap().clear();
    native.scope(&work, ["request", "push"]);
    let seen = native.fake.seen.lock().unwrap().clone();
    assert_eq!(seen[2..], ["GET request", "push", "GET state"], "{seen:?}");
    assert!(seen[..2].contains(&"GET request".to_string()), "{seen:?}");
}

#[test]
fn only_a_waiting_ci_read_reports_failed_ci_as_a_failure() {
    let cwd = TempDir::new("ci-exit");
    let asked = Arc::new(Mutex::new(0));
    let seen = asked.clone();
    let server = TestServer::new(Router::new().fallback(move |uri: Uri| async move {
        *seen.lock().unwrap() += 1;
        let mut answer = answer(uri.path());
        if uri.path().ends_with("/checks") {
            answer["outcome"] = json!("failed");
        }
        Json(answer)
    }));
    let read = |options: &[&str]| {
        *asked.lock().unwrap() = 0;
        let output = server
            .command(cwd.path())
            .args(["--json", "--non-interactive", "--repo", "owner/repo"])
            .args(["request", "ci", "req_mine"])
            .args(options)
            .output()
            .unwrap();
        (output, *asked.lock().unwrap())
    };
    let (once, once_asked) = read(&[]);
    let (waited, waited_asked) = read(&["--wait"]);

    assert_eq!((once.status.code(), once_asked), (Some(0), 4));
    assert!(once.stderr.is_empty());
    assert_eq!((waited.status.code(), waited_asked), (Some(5), 4));
    assert_eq!(waited.stdout, once.stdout);
    let refusal: Value = serde_json::from_slice(&waited.stderr).unwrap();
    assert_eq!(refusal["message"], "CI failed.");
}
