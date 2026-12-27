use super::{commit, fake::Native};
use crate::support::*;
use std::{path::Path, sync::atomic::Ordering};

const MAIN: &str = "refs/remotes/scope/main";

fn listings_during(native: &Native, act: impl FnOnce()) -> usize {
    let before = native.fake.listings.load(Ordering::SeqCst);
    act();
    native.fake.listings.load(Ordering::SeqCst) - before
}

fn saved(work: &Path) -> String {
    git_stdout(
        work,
        [
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/remotes",
            "refs/scope",
        ],
    )
}

#[test]
fn a_pull_downloads_only_what_the_server_lists_as_new() {
    let native = Native::start();
    let work = native.checkout("work");
    let other = native.checkout("other");
    let pull = || {
        native.scope(&work, ["pull"]);
    };
    let publish_request = |contents: &str| {
        commit(&other, "topic.txt", contents);
        native.publish("other", "HEAD:refs/requests/topic");
        native.remote_ref("refs/requests/topic").unwrap()
    };
    let topic = "refs/scope/requests/scope/private/topic";
    pull();
    let settled = saved(&work);

    assert_eq!(listings_during(&native, pull), 1);
    assert_eq!(saved(&work), settled);

    for contents in ["one\n", "two\n"] {
        let oid = publish_request(contents);
        assert_eq!(listings_during(&native, pull), 2);
        assert_eq!(git_stdout(&work, ["rev-parse", topic]), oid);
    }

    run_git(&other, ["switch", "--quiet", "--detach", MAIN]);
    commit(&other, "main.txt", "main\n");
    native.publish("other", "HEAD:refs/heads/main");
    assert_eq!(listings_during(&native, pull), 2);
    let main = native.remote_ref("refs/heads/main").unwrap();
    assert_eq!(git_stdout(&work, ["rev-parse", "HEAD"]), main);

    run_git(&native.bare(), ["update-ref", "-d", "refs/requests/topic"]);
    assert_eq!(listings_during(&native, pull), 1);
    assert!(saved(&work).contains(topic));
    run_git(&work, ["config", "fetch.prune", "true"]);
    assert_eq!(listings_during(&native, pull), 2);
    assert!(!saved(&work).contains(topic));

    run_git(&work, ["update-ref", "refs/remotes/scope/gone", "HEAD"]);
    assert_eq!(listings_during(&native, pull), 2);
    assert!(!saved(&work).contains("scope/gone"));
    run_git(
        &work,
        [
            "config",
            "--add",
            "remote.scope.fetch",
            "+refs/requests/*:refs/remotes/scope/requests/*",
        ],
    );
    assert_eq!(listings_during(&native, pull), 3);
}
