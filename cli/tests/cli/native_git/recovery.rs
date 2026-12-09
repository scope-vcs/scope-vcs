use super::*;
use std::os::unix::fs::PermissionsExt;

fn request_starts(native: &Native) -> usize {
    let seen = native.fake.seen.lock().unwrap();
    seen.iter()
        .filter(|entry| entry.starts_with("POST request"))
        .count()
}

#[test]
fn native_git_request_start_metadata_failure_retries_push_without_creating_another_request() {
    let native = Native::start();
    let work = native.checkout("work");
    let main = git_stdout(&work, ["rev-parse", "HEAD"]);
    let hook = work.join(".git/hooks/post-checkout");
    fs::write(&hook, "#!/bin/sh\n: > .git/config.lock\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();

    let failed = native.scope_error(&work, ["request", "start", "feature"]);
    assert_eq!(failed["recovery"]["request_id"], "req_feature", "{failed}");
    assert_eq!(failed["recovery"]["failed_step"], "save_local_metadata");
    assert_eq!(failed["recovery"]["remote_push_confirmed"], false);
    assert_eq!(
        failed["recovery"]["retry_command"],
        json!([
            "scope",
            "request",
            "push",
            "--remote",
            "scope",
            "--request",
            "req_feature"
        ])
    );
    assert_eq!(
        failed["recovery"]["follow_up_command"],
        json!([
            "scope",
            "request",
            "checkout",
            "--remote",
            "scope",
            "--request",
            "req_feature",
            "--branch",
            "feature"
        ])
    );
    assert_eq!(git_stdout(&work, ["branch", "--show-current"]), "feature");
    assert_eq!(git_stdout(&work, ["rev-parse", "HEAD"]), main);
    assert_eq!(native.remote_ref("refs/requests/feature"), None);
    assert_eq!(request_starts(&native), 1);

    fs::remove_file(&hook).unwrap();
    fs::remove_file(work.join(".git/config.lock")).unwrap();
    let first = commit(&work, "feature.txt", "one\n");
    let pushed = native.scope(
        &work,
        [
            "request",
            "push",
            "--remote",
            "scope",
            "--request",
            "req_feature",
        ],
    );
    assert_eq!(pushed["command"], "request.push");
    assert_eq!(pushed["result"]["request"]["id"], "req_feature");
    let exported = native.remote_ref("refs/requests/feature").unwrap();
    assert_eq!(tree(&work, &first), tree(&native.bare(), &exported));
    assert_eq!(config(&work, "branch.feature.scopePushedLocal"), first);
    assert!(
        !std::process::Command::new("git")
            .current_dir(&work)
            .args(["config", "--get", "branch.feature.scopeRequestId"])
            .status()
            .unwrap()
            .success()
    );

    run_git(&work, ["branch", "stray", &first]);
    run_git(&work, ["config", "branch.stray.scopePushedLocal", &first]);
    let stray = native.scope_error(
        &work,
        [
            "request",
            "checkout",
            "--request",
            "req_feature",
            "--branch",
            "stray",
        ],
    );
    assert!(
        stray["message"]
            .as_str()
            .unwrap()
            .contains("unpublished or diverged commits"),
        "{stray}"
    );
    assert_eq!(git_stdout(&work, ["branch", "--show-current"]), "feature");

    let checked = native.scope(
        &work,
        [
            "request",
            "checkout",
            "--remote",
            "scope",
            "--request",
            "req_feature",
            "--branch",
            "feature",
        ],
    );
    assert_eq!(checked["command"], "request.checkout");
    assert_eq!(
        config(&work, "branch.feature.scopeRequestId"),
        "req_feature"
    );
    assert_eq!(git_stdout(&work, ["rev-parse", "HEAD"]), first);

    let second = commit(&work, "feature.txt", "two\n");
    native.scope(&work, ["request", "push"]);
    let exported = native.remote_ref("refs/requests/feature").unwrap();
    assert_eq!(tree(&work, &second), tree(&native.bare(), &exported));
    assert_eq!(request_starts(&native), 1);
    native.assert_native_only();
}
