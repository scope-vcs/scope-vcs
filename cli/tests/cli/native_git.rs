use crate::support::*;
use serde_json::json;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Command, Stdio},
};

mod early_questions;
mod fake;
mod ignored_files;
mod pull_listing;
mod pull_settings;
#[cfg(unix)]
mod recovery;
mod sign_in_first;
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
fn a_shortened_clone_works_on_a_request_older_than_its_history() {
    let native = Native::start();
    let seed = native.dir("seed");
    run_git(&seed, ["switch", "--quiet", "-c", "old"]);
    commit(&seed, "old.txt", "old\n");
    native.insert("old", summary("old", main_base(), "usr_test", "private"));
    native.publish("seed", "HEAD:refs/requests/old");
    let old = native.remote_ref("refs/requests/old").unwrap();
    run_git(&seed, ["switch", "--quiet", "main"]);
    for number in ["one\n", "two\n"] {
        commit(&seed, "main.txt", number);
    }
    native.publish("seed", "HEAD:refs/heads/main");
    let work = native.shortened_checkout("work");
    let main_start = || git_stdout(&work, ["rev-list", "--max-parents=0", "scope/main"]);
    let start = main_start();

    native.scope(&work, ["pull"]);
    let tracking = "refs/scope/requests/scope/private/old";
    assert_eq!(git_stdout(&work, ["rev-parse", tracking]), old);
    assert_eq!(main_start(), start);

    native.scope(&work, ["request", "checkout", "--request", "req_old"]);
    let head = commit(&work, "more.txt", "more\n");
    native.scope(&work, ["request", "push"]);
    let updated = native.remote_ref("refs/requests/old").unwrap();
    assert_eq!(tree(&work, &head), tree(&native.bare(), &updated));

    run_git(&seed, ["switch", "--quiet", "main"]);
    let main = commit(&seed, "main.txt", "three\n");
    native.publish("seed", "HEAD:refs/heads/main");
    native.scope(&work, ["request", "restack"]);
    let restacked = native.remote_ref("refs/requests/old").unwrap();
    assert_eq!(
        git_stdout(&native.bare(), ["rev-parse", &format!("{restacked}^")]),
        main
    );
    assert_eq!(
        git_stdout(&work, ["diff", "--name-only", "scope/main...HEAD"]),
        "more.txt\nold.txt"
    );
    run_git(&work, ["switch", "--quiet", "main"]);
    assert_eq!(native.scope(&work, ["pull"])["result"]["head"], main);
    let unshallow = native.signed_in_git(&work, &["fetch", "--quiet", "--unshallow", "scope"]);
    assert_success(&unshallow, "fetch the whole history");
    run_git(&work, ["fsck", "--strict", "--no-dangling"]);
    assert_eq!(git_stdout(&work, ["rev-list", "--count", "main"]), "4");
}

#[test]
fn a_clone_too_far_behind_to_join_main_never_reports_success() {
    let native = Native::start();
    let work = native.checkout("work");
    let before = git_stdout(&work, ["rev-parse", "scope/main"]);
    let seed = native.dir("seed");
    commit(&seed, "main.txt", "one\n");
    let main = commit(&seed, "main.txt", "two\n");
    native.publish("seed", "HEAD:refs/heads/main");
    let history_start = native.bare().join("shallow");
    fs::write(&history_start, format!("{main}\n")).unwrap();

    let refused = |args: &[&str]| {
        let failed = scope_json_error(native.command(&work).arg("--json").args(args));
        let message = failed["message"].as_str().unwrap();
        assert!(message.contains("too far behind"), "{failed}");
        assert_eq!(git_stdout(&work, ["rev-parse", "scope/main"]), before);
    };
    refused(&["pull"]);
    refused(&["push", "--main", "--no-review"]);
    run_git(&work, ["switch", "--quiet", "-c", "topic"]);
    refused(&["pull"]);

    fs::remove_file(history_start).unwrap();
    native.scope(&work, ["pull"]);
    assert_eq!(git_stdout(&work, ["rev-parse", "scope/main"]), main);
}

#[test]
fn request_show_prints_the_request_before_the_import_check_finishes() {
    let native = Native::start();
    let work = native.checkout("work");
    let mut mine = summary("mine", main_base(), "usr_test", "private");
    mine["handle"] = json!("r-7");
    native.insert("mine", mine);
    let mut show = native
        .command(&work)
        .args(["request", "show", "--request", "req_mine"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(show.stdout.take().unwrap());
    let mut first = String::new();
    output.read_line(&mut first).unwrap();
    assert!(first.contains("req_mine"), "{first}");

    native.fake.finished_import_checks.add_permits(1);
    let mut rest = String::new();
    output.read_to_string(&mut rest).unwrap();
    assert!(show.wait().unwrap().success());
    assert!(
        rest.ends_with(
            "Imports: 1 new broken import\n  src/a.ts → internal/c.ts · hidden from Public\n"
        ),
        "{rest}"
    );

    native.fake.finished_import_checks.add_permits(1);
    let shown = native.scope(&work, ["request", "show", "--request", "r-7"]);
    let shown = &shown["result"];
    assert_eq!(shown["dependencies"]["diff"]["new_crossing_count"], 1);
    assert_eq!(shown["request"]["id"], "req_mine");
    assert_eq!(shown["auto_merge"]["request_id"], "req_mine");
    assert_eq!(shown["review_bots"], json!([]));
    assert!(shown.get("viewer").is_none(), "{shown}");
}

#[test]
fn visibility_publish_requires_confirmed_preview_and_review_works_from_the_cli() {
    let native = Native::start();
    let work = native.checkout("publish");
    native.scope(&work, ["pull"]);
    let path = scope_cli::repo_config::repo_config_path(&work).unwrap();
    let mut draft: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    draft["files"]["default"] = json!("public");
    fs::write(&path, draft.to_string()).unwrap();
    let preview = native.scope(&work, ["visibility", "preview"]);
    assert_eq!(preview["result"]["after"], draft["files"]);
    native.scope_error(&work, ["visibility", "publish"]);
    native.scope_error(&work, ["visibility", "publish", "--yes"]);
    native.scope_error(
        &work,
        ["visibility", "publish", "--expected-preview", "preview1"],
    );
    let proposed = || {
        native
            .fake
            .seen
            .lock()
            .unwrap()
            .iter()
            .filter(|entry| entry.starts_with("POST visibility"))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert!(proposed().is_empty());
    let published = native.scope(
        &work,
        [
            "visibility",
            "publish",
            "--yes",
            "--expected-preview",
            preview["result"]["preview_id"].as_str().unwrap(),
        ],
    );
    assert_eq!(proposed(), ["POST visibility expected_preview=preview1"]);
    assert_eq!(published["result"]["status"], "approved");
    assert_eq!(
        native.scope(&work, ["visibility", "list"])["result"]["requests"][0]["id"],
        "vis_test"
    );
    for (verb, expected) in [("decline", "declined"), ("approve", "approved")] {
        native.scope(&work, ["visibility", "request", "--reason", "Share docs"]);
        native.scope_error(&work, ["visibility", verb, "vis_test"]);
        assert_eq!(
            native.scope(&work, ["visibility", "show", "vis_test"])["result"]["status"],
            "open"
        );
        assert_eq!(
            native.scope(&work, ["visibility", verb, "vis_test", "--yes"])["result"]["status"],
            expected
        );
    }
    native.scope_error(&work, ["visibility", "policy", "independent"]);
    assert_eq!(
        native.scope(&work, ["visibility", "policy", "independent", "--yes"])["result"]["require_independent_review"],
        true
    );
}

#[test]
fn visibility_request_preserves_the_draft_and_requires_the_original_sync_base() {
    let native = Native::start();
    let work = native.checkout("visibility");
    native.scope(&work, ["pull"]);
    let path = scope_cli::repo_config::repo_config_path(&work).unwrap();
    let state = path.with_file_name("repo-state.json");
    let base = fs::read(&state).unwrap();
    let live = fs::read(&path).unwrap();
    let mut draft: serde_json::Value = serde_json::from_slice(&live).unwrap();
    draft["files"]["rules"] = json!([{"path":"/docs/**","zone":"public"}]);
    fs::write(&path, draft.to_string()).unwrap();
    let args = ["visibility", "request", "--reason", "Publish docs"];
    let result = native.scope(&work, args);
    assert_eq!(result["result"]["request"]["after"], draft["files"]);
    assert_eq!(fs::read(&state).unwrap(), base);
    assert_eq!(
        native.scope_error(&work, ["push", "--main", "--no-review"])["code"],
        "conflict"
    );

    fs::write(&state, "malformed").unwrap();
    let broken = native.scope_error(&work, ["push", "--main", "--no-review"]);
    assert_eq!(broken["code"], "conflict");
    assert!(
        broken["message"]
            .as_str()
            .unwrap()
            .contains("parse Scope repo config state"),
        "{broken}"
    );
    assert_eq!(fs::read(&state).unwrap(), b"malformed");
    fs::write(&state, &base).unwrap();

    *native.fake.config.lock().unwrap() = draft.clone();
    native.scope(&work, ["pull"]);
    let approved_base = fs::read(&state).unwrap();
    assert_ne!(approved_base, base);
    fs::write(&path, &live).unwrap();
    let revert = ["visibility", "request", "--reason", "Restrict docs"];
    native.scope(&work, revert);

    native.fake.config.lock().unwrap()["files"]["default"] = "public".into();
    let pulled = native.scope(&work, ["pull"]);
    assert_eq!(pulled["result"]["visibility_setup"], "diverged");
    let conflict = native.scope_error(&work, ["push", "--main", "--no-review"]);
    let declined = native.scope_error(&work, revert);
    assert_eq!(declined["code"], "conflict");
    assert!(
        declined["message"]
            .as_str()
            .unwrap()
            .contains("draft is intact")
    );
    assert_eq!(conflict["message"], declined["message"]);
    assert_eq!(fs::read(&path).unwrap(), live);
    assert_eq!(fs::read(&state).unwrap(), approved_base);

    fs::write(&path, draft.to_string()).unwrap();
    native.scope(&work, ["pull"]);
    let refreshed: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(refreshed, *native.fake.config.lock().unwrap());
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
fn a_branch_behind_main_starts_a_request_only_when_it_merges_and_holds_nothing_but_its_own_work() {
    let native = Native::start();
    let work = native.checkout("work");
    let fork = git_stdout(&work, ["rev-parse", "HEAD"]);
    for branch in ["clean", "clashing", "mirrored"] {
        run_git(&work, ["branch", branch]);
    }
    let seed = native.dir("seed");
    commit(&seed, "upstream.txt", "upstream\n");
    native.publish("seed", "HEAD:refs/heads/main");

    run_git(&work, ["switch", "--quiet", "mirrored"]);
    let mirror = commit(&work, "elsewhere.txt", "landed on another remote\n");
    run_git(&work, ["update-ref", "refs/remotes/origin/main", &mirror]);
    commit(&work, "mine.txt", "mine\n");
    run_git(&work, ["switch", "--quiet", "clashing"]);
    commit(&work, "upstream.txt", "mine\n");
    for branch in ["mirrored", "clashing"] {
        run_git(&work, ["switch", "--quiet", branch]);
        native.fake.seen.lock().unwrap().clear();
        let start = ["request", "start", branch, "--current-branch"];
        let refused = native.scope_error(&work, start);
        let message = refused["message"].as_str().unwrap();
        assert!(message.contains("git rebase scope/main"), "{refused}");
        let seen = native.fake.seen.lock().unwrap();
        assert!(!seen.iter().any(|entry| entry.starts_with("POST")));
    }

    run_git(&work, ["switch", "--quiet", "clean"]);
    let head = commit(&work, "mine.txt", "mine\n");
    let started = native.scope(&work, ["request", "start", "clean", "--current-branch"]);
    assert_eq!(started["result"]["base_oid"], fork);
    assert_eq!(git_stdout(&work, ["rev-parse", "HEAD"]), head);
    let exported = native.remote_ref("refs/requests/clean").unwrap();
    assert_eq!(tree(&work, &head), tree(&native.bare(), &exported));
    commit(&work, "mine.txt", "mine again\n");
    native.scope(&work, ["request", "push"]);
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
    let downloads = native.downloads();
    native.scope(&work, ["request", "push"]);
    assert_eq!(native.downloads(), downloads);
    let exported = native.remote_ref("refs/requests/feature").unwrap();
    assert_eq!(tree(&work, &second), tree(&native.bare(), &exported));

    let seed = native.dir("seed");
    let main = commit(&seed, "upstream.txt", "upstream\n");
    native.publish("seed", "HEAD:refs/heads/main");
    commit(&work, "feature.txt", "two again\n");
    native.scope(&work, ["request", "push"]);
    assert_eq!(native.downloads(), downloads + 1);
    assert_eq!(git_stdout(&work, ["rev-parse", "scope/main"]), main);

    let mut requests = native.fake.requests.lock().unwrap();
    requests.get_mut("feature").unwrap()["change"]["pushed_at_unix"] = json!(2);
    drop(requests);
    let unguessed = commit(&work, "feature.txt", "recorded at another time\n");
    native.scope(&work, ["request", "push"]);
    assert_eq!(native.downloads(), downloads + 2);
    let exported = native.remote_ref("refs/requests/feature").unwrap();
    assert_eq!(tree(&work, &unguessed), tree(&native.bare(), &exported));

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
    assert_eq!(native.downloads(), downloads + 3);
    run_git(&work, ["fsck", "--full", "--strict", "--no-dangling"]);
    native.assert_native_only();
}

#[test]
fn a_request_that_looks_unpushed_never_overwrites_a_revision_someone_else_pushed() {
    let native = Native::start();
    let work = native.checkout("work");
    native.scope(&work, ["request", "start", "feature"]);
    let seed = native.dir("seed");
    commit(&seed, "theirs.txt", "theirs\n");
    native.publish("seed", "HEAD:refs/requests/feature");
    let theirs = native.remote_ref("refs/requests/feature").unwrap();
    commit(&work, "feature.txt", "mine\n");

    for revision_recorded in [true, false] {
        if !revision_recorded {
            let key = "branch.feature.scopeRequestRevision";
            run_git(&work, ["config", "--unset", key]);
        }
        let mut requests = native.fake.requests.lock().unwrap();
        requests.get_mut("feature").unwrap()["change"]["pushed_at_unix"] = json!(null);
        drop(requests);
        let refused = native.scope_error(&work, ["request", "push"]);
        assert!(
            refused["message"]
                .as_str()
                .unwrap()
                .contains("Someone else updated this request"),
            "{refused}"
        );
        assert_eq!(native.remote_ref("refs/requests/feature").unwrap(), theirs);
    }
}

#[test]
fn a_pushed_request_whose_ref_is_missing_is_pushed_without_its_stale_tracking_ref() {
    let native = Native::start();
    let work = native.checkout("work");
    native.scope(&work, ["request", "start", "feature"]);
    for contents in ["one\n", "two\n"] {
        commit(&work, "feature.txt", contents);
        native.scope(&work, ["request", "push"]);
    }
    let tracking = "refs/scope/requests/scope/private/feature";
    git_stdout(&work, ["rev-parse", "--verify", tracking]);
    let remote_ref = "refs/requests/feature";
    run_git(&native.bare(), ["update-ref", "-d", remote_ref]);

    let head = commit(&work, "feature.txt", "three\n");
    native.scope(&work, ["request", "push"]);
    let exported = native.remote_ref(remote_ref).unwrap();
    assert_eq!(tree(&work, &head), tree(&native.bare(), &exported));
}

#[test]
fn request_pushes_load_the_request_once_after_they_land() {
    let native = Native::start();
    let work = native.checkout("work");
    native.scope(&work, ["request", "start", "feature"]);
    let push = |contents: &str, evaluating: bool| {
        commit(&work, "feature.txt", contents);
        *native.fake.evaluating_checks.lock().unwrap() = evaluating;
        let mut command = native.command(&work);
        let output = command.args(["request", "push"]).output().unwrap();
        assert_success(&output, "scope request push");
        let shown = String::from_utf8(output.stdout).unwrap();
        assert!(shown.contains("is queued for scope/requests/"), "{shown}");
        native.calls_after_push()
    };
    assert_eq!(push("one\n", false), ["GET state"]);
    assert_eq!(push("two\n", true), ["GET state", "GET checks"]);

    commit(&work, "feature.txt", "three\n");
    *native.fake.evaluating_checks.lock().unwrap() = true;
    let pushed = native.scope(&work, ["request", "push"]);
    assert_eq!(native.calls_after_push(), ["GET state"]);
    assert!(pushed["result"].get("checks").is_none(), "{pushed}");

    run_git(&work, ["switch", "--quiet", "-c", "ready", "scope/main"]);
    commit(&work, "ready.txt", "ready\n");
    let started = native.scope(&work, ["request", "start", "ready", "--current-branch"]);
    assert_eq!(native.calls_after_push(), ["GET state"]);
    let saved = native.fake.find("req_ready").unwrap();
    assert_eq!(
        started["result"]["request"]["change"]["head_oid"],
        saved["change"]["head_oid"]
    );
    assert_ne!(saved["change"]["head_oid"], NATIVE_HEAD);
    native.assert_native_only();
}

#[test]
fn a_request_push_survives_another_worktree_fetching_main_first() {
    let native = Native::start();
    let work = native.checkout("work");
    native.scope(&work, ["request", "start", "feature"]);
    commit(&work, "feature.txt", "one\n");

    let seed = native.dir("seed");
    let main = commit(&seed, "upstream.txt", "upstream\n");
    native.publish("seed", "HEAD:refs/heads/main");
    *native.fake.fetching_elsewhere.lock().unwrap() = Some(work.clone());

    native.scope(&work, ["request", "push"]);
    assert!(native.fake.fetching_elsewhere.lock().unwrap().is_none());
    assert_eq!(git_stdout(&work, ["rev-parse", "scope/main"]), main);
    assert!(native.remote_ref("refs/requests/feature").is_some());
    native.assert_native_only();
}

#[test]
fn an_alternative_starts_at_the_shared_parent_and_credits_exact_revisions() {
    let native = Native::start();
    let work = native.checkout("work");
    native.scope(&work, ["request", "start", "parent"]);
    commit(&work, "parent.txt", "parent\n");
    native.scope(&work, ["request", "push"]);
    let parent = native.remote_ref("refs/requests/parent").unwrap();
    native.scope(&work, ["request", "start", "first", "--base", "req_parent"]);
    commit(&work, "first.txt", "first\n");
    native.scope(&work, ["request", "push"]);
    let mut first = native.fake.find("req_first").unwrap();
    first["change"]["base"]["revision_id"] = json!("rev_parent_earlier");
    first["links"] = json!({
        "resolves": [], "resolved_by": [], "revision_id": "rev_first",
        "alternatives": [{"id":"req_second", "revision_id":"rev_second", "state":"Open",
            "title":"Second", "handle":"second", "status":"Ready"}]
    });
    native.insert("first", first);

    native.scope(
        &work,
        [
            "request",
            "start",
            "combined",
            "--alternative-to",
            "req_first",
            "--derived-from",
            "first",
            "--derived-from",
            "second",
        ],
    );
    assert_eq!(git_stdout(&work, ["rev-parse", "HEAD"]), parent);
    assert!(!work.join("first.txt").exists());
    let calls = native.fake.seen.lock().unwrap();
    let start = calls
        .iter()
        .rev()
        .find_map(|call| call.strip_prefix("POST request "))
        .unwrap();
    let body: serde_json::Value = serde_json::from_str(start).unwrap();
    assert_eq!(body["base"]["request_id"], "req_parent");
    assert_eq!(body["base"]["revision_id"], "rev_req_parent");
    assert_eq!(body["alternative_to"], "req_first");
    assert_eq!(
        body["derived_from"],
        json!([
            {"request_id":"req_first", "revision_id":"rev_first"},
            {"request_id":"req_second", "revision_id":"rev_second"}
        ])
    );
}

#[test]
fn merging_an_alternative_confirms_and_pins_only_other_open_approaches() {
    let native = Native::start();
    let work = native.checkout("work");
    let mut first = summary("first", main_base(), "usr_test", "private");
    first["links"] = json!({
        "resolves": [], "resolved_by": [], "revision_id": "rev_first",
        "alternatives": [
            {"id":"req_second", "revision_id":"rev_second", "state":"Open",
                "title":"Second", "handle":"second", "status":"Ready"},
            {"id":"req_old", "revision_id":"rev_old", "state":"Closed",
                "title":"Old", "handle":"old", "status":"Closed"}
        ]
    });
    native.insert("first", first);
    let args = ["request", "merge", "--request", "req_first"];
    let prompt = native.scope_error(&work, args);
    assert!(
        prompt
            .to_string()
            .contains("close the other approaches (second)"),
        "{prompt}"
    );
    let receipt = native
        .command(&work)
        .args(args)
        .arg("--yes")
        .output()
        .unwrap();
    assert_success(&receipt, "merge");
    assert!(String::from_utf8_lossy(&receipt.stdout).contains("Closed alternative second"));
    let calls = native.fake.seen.lock().unwrap();
    let merge = calls
        .iter()
        .find_map(|call| call.strip_prefix("POST merge "))
        .unwrap();
    let body: serde_json::Value = serde_json::from_str(merge).unwrap();
    assert_eq!(
        body["expected_alternative_revision_ids"],
        json!(["rev_second"])
    );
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
    assert_eq!(native.calls_after_push(), ["GET state"]);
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
    assert_eq!(native.calls_after_push(), ["GET state"]);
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

#[test]
fn a_push_over_the_servers_limit_stops_before_anything_is_uploaded() {
    let native = Native::start();
    let work = native.checkout("work");
    let limit = |bytes: Option<u64>| *native.fake.max_push_bytes.lock().unwrap() = bytes;
    let refused = |args: &[&str]| {
        native.fake.seen.lock().unwrap().clear();
        let failed = scope_json_error(native.command(&work).arg("--json").args(args));
        assert_eq!(failed["code"], "payload_too_large", "{failed}");
        assert!(failed["message"].as_str().unwrap().contains("big.txt"));
        let seen = native.fake.seen.lock().unwrap();
        let wrote = |entry: &String| entry == "push" || entry.starts_with("POST");
        assert!(!seen.iter().any(wrote), "{seen:?}");
    };
    limit(Some(1000));
    fs::write(work.join("copy.txt"), "a".repeat(1000)).unwrap();
    commit(&work, "same.txt", &"a".repeat(1000));
    native.scope(&work, ["push", "--main", "--no-review"]);

    commit(&work, "big.txt", &"b".repeat(1001));
    refused(&["push", "--main", "--no-review"]);
    run_git(&work, ["switch", "--quiet", "-c", "topic"]);
    refused(&["request", "start", "topic", "--current-branch"]);

    limit(Some(1001));
    native.scope(&work, ["request", "start", "topic", "--current-branch"]);
    let head = commit(&work, "more.txt", "more\n");
    refused(&["request", "push"]);
    limit(None);
    native.scope(&work, ["request", "push"]);
    native.scope(&work, ["push", "--main", "--no-review"]);
    assert_eq!(native.remote_ref("refs/heads/main").unwrap(), head);
}

#[test]
fn a_push_names_everything_scope_cannot_store_before_anything_is_uploaded() {
    let native = Native::start();
    let work = native.checkout("work");
    let limit = |bytes: Option<u64>| *native.fake.max_push_bytes.lock().unwrap() = bytes;
    let commit_index = |entries: &[u8]| {
        let mut index = Command::new("git")
            .current_dir(&work)
            .args(["update-index", "-z", "--index-info"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        index.stdin.take().unwrap().write_all(entries).unwrap();
        assert!(index.wait().unwrap().success());
        run_git(&work, ["commit", "--quiet", "-m", "index only"]);
    };
    let submodule = |path: &str| format!("160000 {}\t{path}\0", "1".repeat(40)).into_bytes();
    let blob = git_stdout(&work, ["rev-parse", "HEAD:README.md"]);
    let refused = |args: &[&str], code: &str, named: &[&str]| {
        native.fake.seen.lock().unwrap().clear();
        let failed = scope_json_error(native.command(&work).arg("--json").args(args));
        assert_eq!(failed["code"], code, "{failed}");
        let message = failed["message"].as_str().unwrap();
        assert!(named.iter().all(|path| message.contains(path)), "{message}");
        assert!(!message.contains("vendor/kept"), "{message}");
        let seen = native.fake.seen.lock().unwrap();
        let wrote = |entry: &String| entry == "push" || entry.starts_with("POST");
        assert!(!seen.iter().any(wrote), "{seen:?}");
    };
    let push_main = ["push", "--main", "--no-review"];
    commit_index(&submodule("vendor/kept"));
    native.scope(&work, push_main);

    limit(Some(1000));
    let mut entries = [submodule("vendor/one"), submodule("vendor/two")].concat();
    entries.extend_from_slice(format!("100644 {blob}\tcaf").as_bytes());
    entries.extend_from_slice(b"\xe9.txt\0");
    commit_index(&entries);
    let named = ["vendor/one", "vendor/two", r"caf\xe9.txt"];
    refused(&push_main, "bad_request", &named);

    fs::write(work.join("big.txt"), "b".repeat(1001)).unwrap();
    run_git(&work, ["add", "big.txt"]);
    run_git(&work, ["commit", "--quiet", "-m", "big"]);
    refused(
        &push_main,
        "payload_too_large",
        &[&named[..], &["big.txt"]].concat(),
    );

    let mut entries = format!("0 {}\tvendor/one\0", "0".repeat(40)).into_bytes();
    entries.extend_from_slice(format!("0 {}\tbig.txt\0", "0".repeat(40)).as_bytes());
    entries.extend_from_slice(format!("100644 {blob}\tvendor/two\0").as_bytes());
    entries.extend_from_slice(format!("0 {}\tcaf", "0".repeat(40)).as_bytes());
    entries.extend_from_slice(b"\xe9.txt\0");
    commit_index(&entries);
    native.scope(&work, push_main);
}
