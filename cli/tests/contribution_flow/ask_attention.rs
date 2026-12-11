use super::*;

pub(super) fn exercise(maintainer: &Actor, suffix: &str) {
    let title = format!("E2E snoozed ask {suffix}");
    let asked = maintainer.json(["request", "ask", &title]);
    let ask_id = string_at(&asked, "/result/response/request/id");
    let active = || maintainer.json(["request", "list", "--search", &title]);
    let set_aside = || {
        maintainer.json([
            "request",
            "list",
            "--section",
            "set-aside",
            "--search",
            &title,
        ])
    };

    let snoozed = maintainer.json([
        "request",
        "snooze",
        "--request",
        &ask_id,
        "--for",
        "next-week",
    ]);
    assert_command(&snoozed, "request.snooze");
    assert_request_state(&set_aside(), &ask_id, "Asked");
    assert_request_absent(&active(), &ask_id);

    let restored = maintainer.json(["request", "restore", "--request", &ask_id]);
    assert_command(&restored, "request.restore");
    assert_request_absent(&set_aside(), &ask_id);
    assert_request_state(&active(), &ask_id, "Asked");

    let discussion = maintainer.json([
        "request",
        "discussion",
        "start",
        "--request",
        &ask_id,
        "--body",
        "Keep this discussion.",
    ]);
    let discussion_id = string_at(&discussion, "/result/discussion/id");
    let handle = string_at(&asked, "/result/response/request/handle");
    let view = string_at(&asked, "/result/response/request/view");
    let root = TempDir::new("native-ask");
    let workspace = root.path().join("work");
    let native = |cwd: &Path, args: &[&str]| {
        let output = maintainer
            .command(cwd)
            .env("SCOPE_VCS_HOME", root.path().join("store"))
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        assert_success(&output, &args.join(" "));
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    native(
        root.path(),
        &[
            "clone",
            &maintainer.repository,
            "work",
            "--native",
            "--view",
            &view,
        ],
    );
    fs::write(workspace.join("answer.txt"), "A change for the ask.").unwrap();
    let started = native(
        &workspace,
        &[
            "request",
            "start",
            &format!("answer-{suffix}"),
            "--for",
            &handle,
        ],
    );
    assert_eq!(string_at(&started, "/result/revision/request_id"), ask_id);
    let discussions = maintainer.json(["request", "discussion", "list", "--request", &ask_id]);
    assert_eq!(
        string_at(&discussions, "/result/discussions/0/id"),
        discussion_id
    );

    maintainer.json([
        "request",
        "close",
        "--request",
        &ask_id,
        "--yes",
        "--reason",
        "not-planned",
    ]);
}
