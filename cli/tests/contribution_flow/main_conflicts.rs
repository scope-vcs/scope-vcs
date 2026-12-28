use super::*;

pub(super) fn exercise(maintainer: &Actor, suffix: &str) {
    maintainer.sync_main();
    let path = format!("internal/conflict-{suffix}.txt");
    let started = maintainer.json([
        "request",
        "start",
        &format!("e2e-conflict-{suffix}"),
        "--view",
        "private",
    ]);
    let id = string_at(&started, "/result/request/id");
    maintainer.publish(&path, "from the request\n", "Add a file main also adds");
    maintainer.json(["request", "submit", "--yes"]);
    maintainer.sync_main();
    fs::write(maintainer.repo.join(&path), "from main\n").unwrap();
    run_git(&maintainer.repo, ["add", &path]);
    commit_all(&maintainer.repo, "Add the same file to main");
    maintainer.json(["push", "--main", "--no-review"]);

    let shown = maintainer.json(["request", "show", "--request", &id]);
    let mergeability = &shown["result"]["request"]["mergeability"];
    assert_eq!(mergeability["status"], "IntegrationConflict");
    assert_eq!(mergeability["conflicts"]["paths"][0], format!("/{path}"));
    let human = maintainer.run(["request", "show", "--request", &id]);
    let human = String::from_utf8(human.stdout).unwrap();
    assert!(human.contains(&path), "{human}");
    let refused = assert_error(
        maintainer,
        ["request", "merge", "--request", &id, "--yes"],
        "conflict",
    );
    assert!(string_at(&refused, "/message").contains(&path), "{refused}");

    maintainer.json(["request", "checkout", "--request", &id]);
    assert_error(maintainer, ["request", "restack"], "conflict");
    fs::write(maintainer.repo.join(&path), "from main\nfrom the request\n").unwrap();
    run_git(&maintainer.repo, ["add", &path]);
    let restacked = maintainer.json(["request", "restack", "--continue"]);
    assert_eq!(restacked["result"]["status"], "pushed");
    let checks = maintainer.run(["request", "ci", "--request", &id, "--wait=10"]);
    assert_success(&checks, "evaluate the resolved revision");
    let resolved = maintainer.json(["request", "show", "--request", &id]);
    let mergeability = &resolved["result"]["request"]["mergeability"];
    assert_eq!(mergeability["status"], "Ready");
    assert!(mergeability["conflicts"].is_null());
    maintainer.json(["request", "merge", "--request", &id, "--yes"]);
    maintainer.sync_main();
    assert_eq!(maintainer.read(&path), "from main\nfrom the request\n");
}
