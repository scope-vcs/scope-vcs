use super::{commit, fake::Native};
use crate::support::*;
use axum::{Json, Router, routing::get};
use serde_json::json;
use std::{fs, path::Path, sync::atomic::Ordering};

fn sign_in_settings(work: &Path) -> Vec<String> {
    let mut settings = git_stdout(work, ["config", "--local", "--list"])
        .lines()
        .filter(|setting| setting.contains("proactiveauth") || setting.contains("followredirects"))
        .map(str::to_string)
        .collect::<Vec<_>>();
    settings.sort();
    settings
}

#[test]
fn a_moved_private_address_never_passes_the_sign_in_to_another_server() {
    let native = Native::start();
    let other = Native::start();
    let work = native.checkout("work");
    native.scope(&work, ["pull"]);
    assert_success(
        &native.signed_in_git(&work, &["fetch", "scope"]),
        "fetch before the move",
    );
    assert!(native.fake.sign_ins_seen.load(Ordering::SeqCst) > 0);
    commit(&work, "more.txt", "more\n");

    let elsewhere = other.url().replace("/git/private/owner/repo", "");
    *native.fake.moved_to.lock().unwrap() = Some(elsewhere);
    for args in [
        &["fetch", "scope"][..],
        &["push", "scope", "HEAD:refs/heads/moved"],
    ] {
        native.signed_in_git(&work, args);
        assert_eq!(
            other.fake.sign_ins_seen.load(Ordering::SeqCst),
            0,
            "{args:?}"
        );
    }
    assert_failure(
        &native.command(&work).arg("pull").output().unwrap(),
        "pull after the move",
    );
    assert_eq!(other.fake.sign_ins_seen.load(Ordering::SeqCst), 0);
}

#[test]
fn a_pull_signs_in_first_only_when_redirects_are_off_and_nobody_chose_otherwise() {
    let native = Native::start();
    let work = native.checkout("work");
    let url = native.url();
    let sign_in = format!("http.{url}.proactiveauth");
    let redirects = format!("http.{url}.followredirects");
    let after_pull = |changes: &[&[&str]]| {
        for change in changes {
            run_git(&work, [&["config", "--local"], *change].concat());
        }
        native.scope(&work, ["pull"]);
        sign_in_settings(&work)
    };
    let both = [format!("{redirects}=false"), format!("{sign_in}=basic")];
    assert_eq!(after_pull(&[]), both);

    let others_choice = format!("{redirects}=initial");
    assert_eq!(after_pull(&[&[&redirects, "initial"]]), [others_choice]);
    assert_eq!(
        after_pull(&[
            &["--unset", &redirects],
            &["http.followRedirects", "initial"],
        ]),
        ["http.followredirects=initial"]
    );
    assert_eq!(
        after_pull(&[&["--unset", "http.followRedirects"], &[&sign_in, "none"]]),
        [format!("{sign_in}=none")]
    );

    run_git(&work, ["config", "--unset", &sign_in]);
    let public = url.replace("/private/", "/public/");
    run_git(&work, ["remote", "set-url", "scope", &public]);
    assert_eq!(after_pull(&[]), Vec::<String>::new());
}

#[test]
fn a_failed_init_removes_the_sign_in_settings_it_added() {
    let repo = repository_response(json!({}));
    let server = TestServer::with_url(|url| {
        let init = json!({
            "repo": repo,
            "init": {
                "repo": repo,
                "git_remote_url": format!("{url}/git/private/owner/repo"),
                "remote_name": "scope",
                "push_branch": "main",
            },
        });
        Router::new()
            .route(
                "/v1/cli/session",
                get(|| async { Json(session_response("usr_test", "owner", "o@example.test")) }),
            )
            .route(
                "/v1/repos",
                axum::routing::post(move || async move { Json(init) }),
            )
    });
    let work = TempDir::new("failed-init");
    create_repo_with_head(work.path());
    let before = git_stdout(work.path(), ["config", "--local", "--list"]);
    fs::write(work.path().join(".git/scope"), "").unwrap();
    let output = server
        .command(work.path())
        .args(["init", "--name", "repo"])
        .output()
        .unwrap();
    assert_failure(&output, "init with a blocked state directory");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("local setup failed"), "{error}");
    assert_eq!(
        git_stdout(work.path(), ["config", "--local", "--list"]),
        before
    );
}
