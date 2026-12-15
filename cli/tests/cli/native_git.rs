use crate::support::*;
use serde_json::json;
use std::{fs, path::Path};

mod fake;
#[cfg(unix)]
mod recovery;
use fake::{NATIVE_HEAD, Native, summary};

fn commit(dir: &Path, file: &str, contents: &str) -> String {
    fs::write(dir.join(file), contents).unwrap();
    commit_all(dir, file);
    git_stdout(dir, ["rev-parse", "HEAD"])
}

fn tree(dir: &Path, commit: &str) -> String {
    git_stdout(dir, ["rev-parse", &format!("{commit}^{{tree}}")])
}

fn config(dir: &Path, key: &str) -> String {
    git_stdout(dir, ["config", key])
}

fn main_base() -> serde_json::Value {
    json!({"kind": "main", "review_base_oid": NATIVE_HEAD})
}

#[test]
fn native_git_checkouts_pull_requests_and_push_main_without_push_intents() {
    let native = Native::start();
    let seed = native.dir("seed");
    run_git(&seed, ["switch", "--quiet", "-c", "theirs"]);
    let theirs = commit(&seed, "theirs.txt", "theirs\n");
    native.insert(
        "theirs",
        summary("theirs", main_base(), "usr_other", "private"),
    );
    native.publish("seed", "HEAD:refs/requests/theirs");
    let exported = native.remote_ref("refs/requests/theirs").unwrap();
    assert_ne!(exported, theirs);
    assert_eq!(tree(&seed, &theirs), tree(&native.bare(), &exported));
    let work = native.checkout("work");

    run_git(&seed, ["switch", "--quiet", "main"]);
    let main = commit(&seed, "upstream.txt", "upstream\n");
    native.publish("seed", "HEAD:refs/heads/main");
    let pulled = native.scope(&work, ["pull"]);
    assert_eq!(pulled["result"]["head"], main);
    let tracking = "refs/scope/requests/scope/private/theirs";
    assert_eq!(git_stdout(&work, ["rev-parse", tracking]), exported);
    let refspecs = git_stdout(&work, ["config", "--get-all", "remote.scope.fetch"]);
    assert!(!refspecs.contains("refs/requests"), "{refspecs}");

    let head = commit(&work, "mine.txt", "mine\n");
    native.scope(&work, ["push", "--main", "--no-review"]);
    assert_eq!(native.remote_ref("refs/heads/main").unwrap(), head);
    assert_eq!(git_stdout(&work, ["rev-parse", "scope/main"]), head);

    let checked = native.scope(&work, ["request", "checkout", "--request", "req_theirs"]);
    assert_eq!(checked["result"]["head_oid"], exported);
    assert_eq!(git_stdout(&work, ["branch", "--show-current"]), "theirs");
    assert_eq!(git_stdout(&work, ["rev-parse", "HEAD"]), exported);
    assert_eq!(config(&work, "branch.theirs.scopeRequestId"), "req_theirs");
    native.assert_native_only();
}

#[test]
fn request_start_compares_with_scope_when_origin_has_different_history() {
    let native = Native::start();
    let work = native.checkout("work");
    run_git(&work, ["remote", "rename", "scope", "review"]);
    let seed = native.dir("seed");
    commit(&seed, "upstream.txt", "already on Scope main\n");
    native.publish("seed", "HEAD:refs/heads/main");

    fs::write(work.join("upstream.txt"), "already on Scope main\n").unwrap();
    let mirror = commit_all(&work, "mirror");
    run_git(&work, ["update-ref", "refs/remotes/origin/main", &mirror]);

    native.scope(&work, ["request", "start", "fix", "--remote", "review"]);
    commit(&work, "fix.txt", "fix\n");
    let base = config(&work, "branch.fix.t3-merge-base-ref");
    assert_eq!(base, "refs/remotes/review/main");
    assert_eq!(
        git_stdout(&work, ["diff", "--name-only", &format!("{base}...HEAD")]),
        "fix.txt"
    );
    assert_eq!(
        git_stdout(&work, ["diff", "--name-only", "origin/main...HEAD"]),
        "fix.txt\nupstream.txt"
    );
}

#[test]
fn attaching_a_request_keeps_a_custom_comparison_base() {
    let native = Native::start();
    let work = native.checkout("work");
    run_git(&work, ["switch", "-c", "topic"]);
    let key = "branch.topic.t3-merge-base-ref";
    run_git(&work, ["config", key, "refs/heads/release"]);
    native.scope(&work, ["request", "start", "fix", "--current-branch"]);
    assert_eq!(config(&work, key), "refs/heads/release");
}

#[test]
fn native_git_requests_push_to_request_refs_with_revision_guards() {
    let native = Native::start();
    let work = native.checkout("work");
    let started = native.scope(&work, ["request", "start", "feature"]);
    assert_eq!(started["result"]["branch"], "feature");
    assert_eq!(native.remote_ref("refs/requests/feature"), None);

    let first = commit(&work, "feature.txt", "one\n");
    native.scope(&work, ["request", "push"]);
    let exported = native.remote_ref("refs/requests/feature").unwrap();
    assert_ne!(exported, first);
    assert_eq!(tree(&work, &first), tree(&native.bare(), &exported));
    assert_eq!(config(&work, "branch.feature.scopePushedLocal"), first);
    let second = commit(&work, "feature.txt", "two\n");
    native.scope(&work, ["request", "push"]);
    let exported = native.remote_ref("refs/requests/feature").unwrap();
    assert_eq!(tree(&work, &second), tree(&native.bare(), &exported));

    let seed = native.dir("seed");
    native.fetch_into(&seed, "refs/requests/feature");
    commit(&seed, "other.txt", "concurrent\n");
    native.publish("seed", "HEAD:refs/requests/feature");
    let theirs = native.remote_ref("refs/requests/feature").unwrap();
    commit(&work, "feature.txt", "three\n");
    let refused = native.scope_error(&work, ["request", "push"]);
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("Someone else updated this request"),
        "{refused}"
    );
    assert_eq!(native.remote_ref("refs/requests/feature").unwrap(), theirs);
    native.assert_native_only();
}

#[test]
fn native_git_stacked_requests_restack_after_scope_reexports_the_child() {
    let native = Native::start();
    let work = native.checkout("work");
    native.scope(&work, ["request", "start", "parent"]);
    commit(&work, "parent.txt", "parent\n");
    native.scope(&work, ["request", "push"]);
    let parent_v1 = native.remote_ref("refs/requests/parent").unwrap();

    let started = native.scope(&work, ["request", "start", "child", "--base", "req_parent"]);
    assert_eq!(started["result"]["base_oid"], parent_v1);
    assert!(
        !git_stdout(&work, ["config", "--local", "--list"])
            .contains("branch.child.t3-merge-base-ref=")
    );
    let base = &native.fake.find("req_child").unwrap()["change"]["base"];
    assert_eq!(base["request_id"], "req_parent");
    assert_eq!(base["revision_id"], "rev_req_parent");
    assert_eq!(git_stdout(&work, ["rev-parse", "HEAD"]), parent_v1);
    commit(&work, "child.txt", "child\n");
    native.scope(&work, ["request", "push"]);
    let child_v1 = native.remote_ref("refs/requests/child").unwrap();
    assert_eq!(
        native.remote_ref("refs/requests/child^").unwrap(),
        parent_v1
    );

    let seed = native.dir("seed");
    native.fetch_into(&seed, "refs/heads/main");
    fs::write(seed.join("parent.txt"), "parent v2\n").unwrap();
    commit_all(&seed, "Parent v2");
    native.publish("seed", "HEAD:refs/requests/parent");
    let parent_v2 = native.remote_ref("refs/requests/parent").unwrap();
    let reexported = native.remote_ref("refs/requests/child").unwrap();
    assert_ne!(reexported, child_v1);
    assert_ne!(
        native.remote_ref("refs/requests/child^").unwrap(),
        parent_v2
    );

    commit(&work, "child.txt", "child v2\n");
    let stale = native.scope_error(&work, ["request", "push"]);
    assert!(
        stale["message"]
            .as_str()
            .unwrap()
            .contains("scope request restack"),
        "{stale}"
    );
    assert_eq!(
        native.remote_ref("refs/requests/child").unwrap(),
        reexported
    );

    let restacked = native.scope(&work, ["request", "restack"]);
    assert_eq!(restacked["result"]["status"], "pushed");
    let child_v2 = native.remote_ref("refs/requests/child").unwrap();
    assert_eq!(
        native.remote_ref("refs/requests/child^").unwrap(),
        parent_v2
    );
    assert_eq!(tree(&work, "HEAD"), tree(&native.bare(), &child_v2));
    assert_eq!(git_stdout(&work, ["rev-parse", "HEAD~2"]), parent_v2);
    assert_eq!(
        fs::read_to_string(work.join("parent.txt")).unwrap(),
        "parent v2\n"
    );
    assert_eq!(
        fs::read_to_string(work.join("child.txt")).unwrap(),
        "child v2\n"
    );
    let again = native.scope(&work, ["request", "restack"]);
    assert_eq!(again["result"]["status"], "up_to_date");
    let local_refs = git_stdout(
        &work,
        ["for-each-ref", "--format=%(refname)", "refs/scope/parents"],
    );
    assert!(local_refs.is_empty(), "{local_refs}");
    native.assert_native_only();
}

#[test]
fn native_git_restack_conflicts_keep_the_recorded_base_until_they_finish() {
    let native = Native::start();
    let work = native.checkout("work");
    native.scope(&work, ["request", "start", "parent"]);
    commit(&work, "parent.txt", "parent\n");
    native.scope(&work, ["request", "push"]);
    let parent_v1 = native.remote_ref("refs/requests/parent").unwrap();
    native.scope(&work, ["request", "start", "child", "--base", "req_parent"]);
    let child = commit(&work, "child.txt", "child\n");
    native.scope(&work, ["request", "push"]);

    let seed = native.dir("seed");
    native.fetch_into(&seed, "refs/heads/main");
    fs::write(seed.join("parent.txt"), "parent v2\n").unwrap();
    fs::write(seed.join("child.txt"), "conflict\n").unwrap();
    commit_all(&seed, "Parent v2");
    native.publish("seed", "HEAD:refs/requests/parent");

    let stopped = native.scope_error(&work, ["request", "restack"]);
    assert!(
        stopped["message"].as_str().unwrap().contains("conflict"),
        "{stopped}"
    );
    assert_eq!(config(&work, "branch.child.scopeRequestBaseOid"), parent_v1);
    assert_eq!(
        config(&work, "branch.child.scopeRequestRestackFrom"),
        parent_v1
    );
    let aborted = native.scope(&work, ["request", "restack", "--abort"]);
    assert_eq!(aborted["result"]["status"], "aborted");
    assert_eq!(git_stdout(&work, ["rev-parse", "HEAD"]), child);
    assert_eq!(config(&work, "branch.child.scopeRequestBaseOid"), parent_v1);
    let restacking = std::process::Command::new("git")
        .current_dir(&work)
        .args(["config", "branch.child.scopeRequestRestackFrom"])
        .output()
        .unwrap();
    assert!(!restacking.status.success(), "{restacking:?}");
    native.assert_native_only();
}
