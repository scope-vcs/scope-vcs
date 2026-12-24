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

fn fail_after_push<const N: usize>(native: &Native, work: &Path, args: [&str; N]) -> Vec<String> {
    *native.fake.fail_state.lock().unwrap() = true;
    let failed = native.scope_error(work, args);
    *native.fake.fail_state.lock().unwrap() = false;
    assert_eq!(native.calls_after_push(), ["GET state"]);
    let receipt = &failed["recovery"];
    assert_eq!(receipt["failed_step"], "refresh_request", "{failed}");
    assert_eq!(receipt["remote_push_confirmed"], true, "{failed}");
    serde_json::from_value(receipt["retry_command"].clone()).unwrap()
}

fn retry(native: &Native, work: &Path, command: &[String]) -> std::process::Output {
    let mut retry = native.command(work);
    retry.arg("--json").args(&command[1..]).output().unwrap()
}

#[test]
fn a_failed_read_after_a_push_can_be_retried_without_overwriting_someone_else() {
    let native = Native::start();
    let work = native.checkout("work");
    run_git(&work, ["switch", "--quiet", "-c", "feature"]);
    commit(&work, "feature.txt", "one\n");
    let start = ["request", "start", "feature", "--current-branch"];
    let command = fail_after_push(&native, &work, start);
    assert_success(&retry(&native, &work, &command), "retry request start");
    assert_eq!(request_starts(&native), 1);

    commit(&work, "feature.txt", "two\n");
    let command = fail_after_push(&native, &work, ["request", "push"]);
    let head = commit(&work, "feature.txt", "three\n");
    assert_success(&retry(&native, &work, &command), "retry request push");
    let exported = native.remote_ref("refs/requests/feature").unwrap();
    assert_eq!(tree(&work, &head), tree(&native.bare(), &exported));

    commit(&work, "feature.txt", "four\n");
    let command = fail_after_push(&native, &work, ["request", "push"]);
    let seed = native.dir("seed");
    for contents in ["theirs\n", "four\n"] {
        native.fetch_into(&seed, "refs/requests/feature");
        fs::write(seed.join("feature.txt"), contents).unwrap();
        commit_all(&seed, "Their revision");
        native.publish("seed", "HEAD:refs/requests/feature");
        let theirs = native.remote_ref("refs/requests/feature").unwrap();
        let refused = retry(&native, &work, &command);
        assert_failure(&refused, "retry over someone else's push");
        let message = String::from_utf8_lossy(&refused.stderr);
        assert!(message.contains("Someone else updated this request"));
        assert_eq!(native.remote_ref("refs/requests/feature").unwrap(), theirs);
    }
}

#[test]
fn a_failed_read_after_a_restack_to_another_base_can_be_retried() {
    let native = Native::start();
    let work = native.checkout("work");
    native.scope(&work, ["request", "start", "parent"]);
    commit(&work, "parent.txt", "parent\n");
    native.scope(&work, ["request", "push"]);
    native.scope(&work, ["request", "start", "child", "--base", "req_parent"]);
    commit(&work, "child.txt", "child\n");
    native.scope(&work, ["request", "push"]);

    let restack = ["request", "restack", "--onto", "main"];
    let command = fail_after_push(&native, &work, restack);
    let reparents = || {
        let seen = native.fake.seen.lock().unwrap();
        seen.iter().filter(|call| call.starts_with("base ")).count()
    };
    assert_eq!(reparents(), 1);
    assert_success(&retry(&native, &work, &command), "retry request restack");
    assert_eq!(reparents(), 1);
    let base = &native.fake.find("req_child").unwrap()["change"]["base"];
    assert_eq!(base["kind"], "main");
    let exported = native.remote_ref("refs/requests/child").unwrap();
    assert_eq!(tree(&work, "HEAD"), tree(&native.bare(), &exported));
    assert_eq!(
        native.scope(&work, ["request", "restack"])["result"]["status"],
        "up_to_date"
    );
}
