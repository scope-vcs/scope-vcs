use super::{fake::Connection, *};
use sha2::Digest as _;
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
fn work_continues_after_a_push_is_cut_off_without_losing_anyones_commits() {
    let native = Native::start();
    let work = native.checkout("work");
    let push = ["request", "push"];
    let checkout = ["request", "checkout", "--request", "req_feature"];
    let head = || git_stdout(&work, ["rev-parse", "HEAD"]);
    let published = || {
        let exported = native.remote_ref("refs/requests/feature").unwrap();
        tree(&native.bare(), &exported) == tree(&work, "HEAD")
    };
    let cut_off = |connection: Connection, args: &[&str]| {
        *native.fake.connection.lock().unwrap() = connection;
        let output = native.command(&work).args(args).output().unwrap();
        assert_failure(&output, "push without an answer");
        *native.fake.connection.lock().unwrap() = Connection::Up;
    };

    run_git(&work, ["switch", "--quiet", "-c", "feature"]);
    commit(&work, "feature.txt", "one\n");
    let start = ["request", "start", "feature", "--current-branch"];
    cut_off(Connection::GoesDownAfterPush, &start);
    assert!(published());
    fs::write(work.join("feature.txt"), "amended\n").unwrap();
    run_git(
        &work,
        ["commit", "--quiet", "--amend", "--all", "--no-edit"],
    );
    native.scope(&work, push);
    assert!(published());

    let sent = commit(&work, "feature.txt", "two\n");
    cut_off(Connection::GoesDownAfterPush, &push);
    native.scope(&work, checkout);
    assert_eq!(head(), sent);

    commit(&work, "feature.txt", "three\n");
    cut_off(Connection::GoesDownAfterPush, &push);
    let unsent = commit(&work, "feature.txt", "four\n");
    cut_off(Connection::LosesPush, &push);
    native.scope_error(&work, checkout);
    assert_eq!(head(), unsent);
    commit(&work, "feature.txt", "five\n");
    native.scope(&work, push);
    assert!(published());

    commit(&work, "feature.txt", "six\n");
    *native.fake.connection.lock().unwrap() = Connection::LosesReply;
    native.scope(&work, push);
    *native.fake.connection.lock().unwrap() = Connection::Up;
    assert!(published());

    let guess_wrong_commit = || {
        let mut requests = native.fake.requests.lock().unwrap();
        requests.get_mut("feature").unwrap()["change"]["pushed_at_unix"] = json!(2);
    };
    guess_wrong_commit();
    commit(&work, "feature.txt", "wrong guess, lost reply\n");
    *native.fake.connection.lock().unwrap() = Connection::LosesReply;
    native.scope(&work, push);
    *native.fake.connection.lock().unwrap() = Connection::Up;
    assert!(published());

    guess_wrong_commit();
    commit(&work, "feature.txt", "wrong guess, cut off\n");
    cut_off(Connection::GoesDownAfterPush, &push);
    commit(&work, "feature.txt", "after a wrong guess\n");
    native.scope(&work, push);
    assert!(published());

    commit(&work, "feature.txt", "seven\n");
    cut_off(Connection::GoesDownAfterPush, &push);
    let seed = native.dir("seed");
    native.fetch_into(&seed, "refs/requests/feature");
    commit(&seed, "theirs.txt", "theirs\n");
    native.publish("seed", "HEAD:refs/requests/feature");
    let theirs = native.remote_ref("refs/requests/feature");
    for _ in 0..2 {
        let refused = native.scope_error(&work, push).to_string();
        assert!(refused.contains("Someone else updated this request"));
        assert_eq!(native.remote_ref("refs/requests/feature"), theirs);
    }
}

#[test]
fn a_push_landing_right_after_ours_is_never_mistaken_for_our_own() {
    let native = Native::start();
    let work = native.checkout("work");
    let push = ["request", "push"];
    let checkout = ["request", "checkout", "--request", "req_feature"];
    let remote = || native.remote_ref("refs/requests/feature").unwrap();
    let published = || tree(&native.bare(), &remote()) == tree(&work, "HEAD");
    native.scope(&work, ["request", "start", "feature"]);
    commit(&work, "feature.txt", "one\n");
    native.scope(&work, push);

    commit(&work, "feature.txt", "two\n");
    *native.fake.before_state.lock().unwrap() = Some(Box::new(|fake| {
        let mut requests = fake.requests.lock().unwrap();
        let version = &mut requests.get_mut("feature").unwrap()["activity_version"];
        *version = json!(version.as_u64().unwrap() + 1);
    }));
    native.scope(&work, push);
    commit(&work, "feature.txt", "after a comment\n");
    native.scope(&work, push);
    assert!(published());

    let seed = native.dir("seed");
    for (theirs, ours) in [("one", Some("mine\n")), ("two", None)] {
        native.fetch_into(&seed, "refs/requests/feature");
        let theirs = commit(&seed, "theirs.txt", theirs);
        let from = seed.clone();
        *native.fake.before_state.lock().unwrap() = Some(Box::new(move |fake| {
            let bare = fake.bare("private");
            let refspec = "HEAD:refs/requests/feature";
            let bare = bare.to_str().unwrap();
            run_git(&from, ["push", "--quiet", "--force", bare, refspec]);
            fake.sync();
        }));
        if let Some(contents) = ours {
            commit(&work, "feature.txt", contents);
        }
        let pushed = git_stdout(&work, ["rev-parse", "HEAD"]);
        native.scope(&work, push);
        let landed = remote();
        assert_eq!(tree(&native.bare(), &landed), tree(&seed, &theirs));

        let unsent = commit(&work, "feature.txt", "unsent\n");
        for _ in 0..2 {
            let refused = native.scope_error(&work, push).to_string();
            assert!(refused.contains("Someone else updated this request"));
            assert_eq!(remote(), landed);
        }
        native.scope_error(&work, checkout);
        assert_eq!(git_stdout(&work, ["rev-parse", "HEAD"]), unsent);

        run_git(&work, ["reset", "--quiet", "--hard", &pushed]);
        native.scope(&work, checkout);
        assert!(published());
    }
    commit(&work, "feature.txt", "on top of theirs\n");
    native.scope(&work, push);
    assert!(published());
}

#[test]
fn a_repeat_push_uploads_only_what_changed_and_resends_all_when_the_server_lacks_it() {
    let native = Native::start();
    let work = native.checkout("work");
    native.scope(&work, ["request", "start", "feature"]);
    let bytes = (0..4096).flat_map(|line: u64| sha2::Sha256::digest(line.to_le_bytes()));
    let large = bytes.map(|byte| format!("{byte:02x}")).collect::<String>();
    commit(&work, "large.txt", &large);
    native.scope(&work, ["request", "push"]);
    let push = |contents: &str| {
        let head = commit(&work, "small.txt", contents);
        native.fake.uploads.lock().unwrap().clear();
        native.scope(&work, ["request", "push"]);
        let exported = native.remote_ref("refs/requests/feature").unwrap();
        assert_eq!(tree(&work, &head), tree(&native.bare(), &exported));
        native.fake.uploads.lock().unwrap().clone()
    };
    let changed = push("one\n");
    assert!(
        matches!(changed[..], [small] if small < 4096),
        "{changed:?}"
    );

    *native.fake.lacks_objects.lock().unwrap() = true;
    let resent = push("two\n");
    assert!(
        matches!(resent[..], [small, all] if small < 4096 && all > 64 * 1024),
        "{resent:?}"
    );
    run_git(
        &native.bare(),
        ["fsck", "--full", "--strict", "--no-dangling"],
    );
    let shallow = ["rev-parse", "--is-shallow-repository"];
    assert_eq!(git_stdout(&work, shallow), "false");
}

#[test]
fn an_unconfirmed_restack_to_another_base_can_be_retried() {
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

    *native.fake.connection.lock().unwrap() = Connection::GoesDownAfterPush;
    native.scope_error(&work, ["request", "restack", "--onto", "req_parent"]);
    *native.fake.connection.lock().unwrap() = Connection::Up;
    assert_eq!(reparents(), 2);
    native.scope(&work, ["request", "push"]);
    assert_eq!(reparents(), 2);
    let base = &native.fake.find("req_child").unwrap()["change"]["base"];
    assert_eq!(base["request_id"], "req_parent");
}

#[test]
fn a_restack_that_keeps_the_same_files_still_changes_the_base_after_a_stale_lease() {
    let native = Native::start();
    let work = native.checkout("work");
    native.scope(&work, ["request", "start", "parent"]);
    commit(&work, "parent.txt", "parent\n");
    native.scope(&work, ["request", "push"]);
    native.scope(&work, ["request", "start", "child", "--base", "req_parent"]);
    commit(&work, "child.txt", "child\n");
    native.scope(&work, ["request", "push"]);

    let seed = native.dir("seed");
    native.fetch_into(&seed, "refs/requests/parent");
    native.publish("seed", "HEAD:refs/heads/main");
    let mut requests = native.fake.requests.lock().unwrap();
    requests.get_mut("child").unwrap()["change"]["pushed_at_unix"] = json!(2);
    drop(requests);
    native.scope(&work, ["request", "restack", "--onto", "main"]);
    let base = &native.fake.find("req_child").unwrap()["change"]["base"];
    assert_eq!(base["kind"], "main");
}

fn strand(native: &Native, view: &str, name: &str) -> String {
    let bare = native.bare_in(view);
    let git_ref = format!("refs/requests/{name}");
    let head = native.fake.find(name).unwrap()["change"]["head_oid"].clone();
    commit(&native.dir("seed"), "main.txt", &format!("before {head}\n"));
    native.publish("seed", "HEAD:refs/heads/main");
    let object = scope_domain::git_commit::pruned_revision_commit(head.as_str().unwrap());
    let file = native.dir("placeholder");
    fs::write(&file, object).unwrap();
    let file = file.to_str().unwrap();
    let placeholder = git_stdout(&bare, ["hash-object", "-t", "commit", "-w", file]);
    run_git(&bare, ["update-ref", &git_ref, &placeholder]);
    run_git(&bare, ["config", "--add", "uploadpack.hideRefs", &git_ref]);
    placeholder
}

fn refused_command<const N: usize>(native: &Native, work: &Path, args: [&str; N]) -> String {
    let refused = native.scope_error(work, args);
    let message = refused["message"].as_str().unwrap();
    let (reason, command) = message.split_once("run: ").unwrap();
    assert!(reason.contains("no record of having seen it"), "{refused}");
    command.to_string()
}

#[test]
fn a_request_git_stopped_serving_is_replaced_only_by_a_branch_that_saw_its_last_revision() {
    let native = Native::start();
    let work = native.checkout("work");
    let feature = "refs/requests/feature";
    let push = ["request", "push", "--request", "req_feature"];
    let main = git_stdout(&work, ["rev-parse", "HEAD"]);
    native.scope(&work, ["request", "start", "feature"]);
    commit(&work, "feature.txt", "one\n");
    native.scope(&work, ["request", "push"]);

    let seed = native.dir("seed");
    native.fetch_into(&seed, feature);
    commit(&seed, "theirs.txt", "theirs\n");
    native.publish("seed", &format!("HEAD:{feature}"));
    run_git(&seed, ["reset", "--quiet", "--hard", &main]);
    run_git(&work, ["switch", "--quiet", "-c", "stray", &main]);
    commit(&work, "stray.txt", "stray\n");
    let hook = work.join(".git/hooks/pre-push");
    fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
    native.scope_error(&work, push);
    fs::remove_file(&hook).unwrap();
    let theirs = native.fake.find("feature").unwrap()["change"]["head_oid"].clone();
    let recorded = config(&work, "branch.stray.scopeRequestRevision");
    assert_eq!(theirs, json!(recorded));

    let stranded = strand(&native, "private", "feature");
    let earlier_push = ["config", "branch.stray.scopePushedLocal", &main];
    for _ in 0..2 {
        refused_command(&native, &work, push);
        assert_eq!(native.remote_ref(feature).unwrap(), stranded);
        run_git(&work, earlier_push);
    }
    run_git(&work, ["switch", "--quiet", "feature"]);
    refused_command(&native, &work, push);
    assert_eq!(native.remote_ref(feature).unwrap(), stranded);
}

#[test]
fn a_branch_that_pushed_or_checked_out_the_last_revision_replaces_it_after_git_stops_serving_it() {
    let native = Native::start();
    let author = native.checkout("author");
    native.scope(&author, ["request", "start", "feature"]);
    commit(&author, "feature.txt", "one\n");
    native.scope(&author, ["request", "push"]);
    let other = native.checkout("other");
    native.scope(&other, ["request", "checkout", "req_feature"]);

    let feature = "refs/requests/feature";
    for contents in ["checked out\n", "pushed\n"] {
        commit(&other, "feature.txt", contents);
        let stranded = strand(&native, "private", "feature");
        native.scope(&other, ["request", "restack"]);
        let exported = native.remote_ref(feature).unwrap();
        assert_ne!(exported, stranded);
        assert_eq!(tree(&other, "HEAD"), tree(&native.bare(), &exported));
    }
    let stranded = strand(&native, "private", "feature");
    refused_command(&native, &author, ["request", "push"]);
    assert_eq!(native.remote_ref(feature).unwrap(), stranded);
}

#[test]
fn the_command_offered_for_an_unseen_revision_reaches_the_requests_own_view_without_a_login() {
    let native = Native::start();
    let work = native.checkout("work");
    native.scope(&work, ["request", "start", "open", "--view", "public"]);
    commit(&work, "open.txt", "one\n");
    native.scope(&work, ["request", "push"]);
    let stranded = strand(&native, "public", "open");
    run_git(&work, ["config", "--unset", "branch.open.scopeRequestSeen"]);
    let remote = git_stdout(&work, ["remote", "get-url", "scope"]);
    let named = remote.replace("http://", "http://secret-login@");
    run_git(&work, ["remote", "set-url", "scope", &named]);

    commit(&work, "open.txt", "two\n");
    let command = refused_command(&native, &work, ["request", "push"]);
    let address = remote.replace("/git/private/", "/git/public/");
    let expected = format!("git push --force {address} HEAD:refs/requests/open");
    assert_eq!(command, expected);
    run_git(&work, command.split(' ').skip(1));
    let exported = native
        .remote_ref_in("public", "refs/requests/open")
        .unwrap();
    assert_ne!(exported, stranded);

    let bare = native.bare_in("public");
    run_git(&bare, ["config", "--unset-all", "uploadpack.hideRefs"]);
    let head = commit(&work, "open.txt", "three\n");
    native.scope(&work, ["request", "push"]);
    let exported = native
        .remote_ref_in("public", "refs/requests/open")
        .unwrap();
    assert_eq!(tree(&work, &head), tree(&bare, &exported));
}
