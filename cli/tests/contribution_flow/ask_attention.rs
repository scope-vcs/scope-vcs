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
