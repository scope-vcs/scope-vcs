use super::*;

fn ignore(work: &Path) {
    fs::write(work.join(".git/info/exclude"), ".env\ncache/\n").unwrap();
}

fn save_local_files(work: &Path) {
    fs::write(work.join(".env"), "local secret\n").unwrap();
    fs::create_dir_all(work.join("cache")).unwrap();
    fs::write(work.join("cache/notes"), "local notes\n").unwrap();
}

fn refuses_until_moved<const N: usize>(native: &Native, work: &Path, args: [&str; N]) {
    save_local_files(work);
    let head = git_stdout(work, ["rev-parse", "HEAD"]);
    let branch = git_stdout(work, ["branch", "--show-current"]);
    native.scope_error(work, args);
    assert_eq!(git_stdout(work, ["branch", "--show-current"]), branch);
    assert_eq!(git_stdout(work, ["rev-parse", "HEAD"]), head);
    let read = |path: &str| fs::read_to_string(work.join(path)).unwrap();
    assert_eq!(read(".env"), "local secret\n");
    assert_eq!(read("cache/notes"), "local notes\n");
    fs::remove_file(work.join(".env")).unwrap();
    fs::remove_dir_all(work.join("cache")).unwrap();
    native.scope(work, args);
}

fn publish_colliding_files(native: &Native, from: &str, to: &str) {
    let seed = native.dir("seed");
    native.fetch_into(&seed, from);
    fs::write(seed.join(".env"), "upstream\n").unwrap();
    commit(&seed, "cache", "upstream\n");
    native.publish("seed", &format!("HEAD:{to}"));
}

#[test]
fn pull_and_request_start_keep_ignored_local_files() {
    let native = Native::start();
    let work = native.checkout("work");
    let other = native.checkout("other");
    ignore(&work);
    ignore(&other);
    publish_colliding_files(&native, "refs/heads/main", "refs/heads/main");
    refuses_until_moved(&native, &work, ["pull"]);
    refuses_until_moved(&native, &other, ["request", "start", "feature"]);
}

#[test]
fn request_checkout_keeps_ignored_local_files() {
    let native = Native::start();
    let work = native.checkout("work");
    ignore(&work);
    native.scope(&work, ["request", "start", "feature"]);
    commit(&work, "feature.txt", "one\n");
    native.scope(&work, ["request", "push"]);
    let feature = "refs/requests/feature";
    publish_colliding_files(&native, feature, feature);
    let checkout = ["request", "checkout", "--request", "req_feature"];
    run_git(&work, ["switch", "--quiet", "main"]);
    refuses_until_moved(&native, &work, checkout);
    run_git(&work, ["switch", "--quiet", "main"]);
    refuses_until_moved(&native, &work, checkout);
    run_git(&work, ["switch", "--quiet", "main"]);
    run_git(&work, ["branch", "--quiet", "-D", "feature"]);
    refuses_until_moved(&native, &work, checkout);
}

#[test]
fn restack_keeps_ignored_local_files_written_by_the_base_or_a_replayed_commit() {
    let native = Native::start();
    let work = native.checkout("work");
    native.scope(&work, ["request", "start", "feature"]);
    commit(&work, ".env", "committed by mistake\n");
    run_git(&work, ["rm", "--quiet", ".env"]);
    commit(&work, "feature.txt", "one\n");
    native.scope(&work, ["request", "push"]);
    ignore(&work);
    let seed = native.dir("seed");
    commit(&seed, "upstream.txt", "upstream\n");
    native.publish("seed", "HEAD:refs/heads/main");
    refuses_until_moved(&native, &work, ["request", "restack"]);

    commit(&seed, "cache", "upstream\n");
    native.publish("seed", "HEAD:refs/heads/main");
    refuses_until_moved(&native, &work, ["request", "restack"]);
}

#[test]
fn restack_keeps_ignored_files_when_a_replayed_edit_conflicts_with_a_deletion() {
    let native = Native::start();
    let seed = native.dir("seed");
    commit(&seed, ".env", "original\n");
    native.publish("seed", "HEAD:refs/heads/main");
    let work = native.checkout("work");
    native.scope(&work, ["request", "start", "feature"]);
    commit(&work, ".env", "changed\n");
    run_git(&work, ["rm", "--quiet", ".env"]);
    commit(&work, "feature.txt", "one\n");
    native.scope(&work, ["request", "push"]);
    run_git(&seed, ["rm", "--quiet", ".env"]);
    commit(&seed, "upstream.txt", "upstream\n");
    native.publish("seed", "HEAD:refs/heads/main");
    ignore(&work);
    save_local_files(&work);
    native.scope_error(&work, ["request", "restack"]);
    assert_eq!(git_stdout(&work, ["branch", "--show-current"]), "feature");
    assert_eq!(
        fs::read_to_string(work.join(".env")).unwrap(),
        "local secret\n"
    );
}
