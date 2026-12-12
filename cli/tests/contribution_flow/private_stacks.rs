use super::*;

pub(super) fn exercise(contributor: &Actor, maintainer: &Actor, suffix: &str) {
    maintainer.sync_main();
    let parent_name = format!("e2e-private-parent-{suffix}");
    let child_name = format!("e2e-private-child-{suffix}");
    let parent_path = format!("internal/stack-parent-{suffix}.txt");
    let child_path = format!("internal/stack-child-{suffix}.txt");

    let parent = maintainer.json(["request", "start", &parent_name, "--view", "private"]);
    let parent_id = string_at(&parent, "/result/request/id");
    let parent_head = maintainer.publish(
        &parent_path,
        "parent layer\n",
        "Exercise private parent request",
    );
    maintainer.json(["request", "submit", "--yes"]);
    let parent_diff = maintainer.json(["request", "diff"]);
    let parent_revision = string_at(&parent_diff, "/result/revisions/comparison/revision_id");

    let child = maintainer.json(["request", "start", &child_name, "--base", &parent_id]);
    let child_id = string_at(&child, "/result/request/id");
    assert_eq!(
        child["result"]["request"]["change"]["base"]["request_id"],
        parent_id
    );
    assert_eq!(
        child["result"]["request"]["change"]["base"]["revision_id"],
        parent_revision
    );
    assert_eq!(
        child["result"]["request"]["change"]["base"]["head_oid"],
        parent_head
    );
    assert_eq!(
        string_at(&child, "/result/base_oid"),
        tracked_request(maintainer, "private", &parent_name)
    );
    maintainer.publish(
        &child_path,
        "child layer\n",
        "Exercise private child request",
    );
    maintainer.json(["request", "submit", "--yes"]);

    let diff = maintainer.json(["request", "diff"]);
    assert_eq!(diff["result"]["revisions"]["comparison"]["mode"], "request");
    assert_layer(&diff, &child_path);
    let shown = maintainer.json(["request", "show", "--request", &child_id]);
    assert_eq!(
        shown["result"]["request"]["change"]["base"]["head_oid"],
        parent_head
    );
    assert_eq!(shown["result"]["request"]["change"]["stack_depth"], 2);
    assert_eq!(
        shown["result"]["request"]["change"]["stack_status"],
        "waiting_for_parent"
    );
    assert_eq!(
        shown["result"]["request"]["mergeability"]["status"],
        "WaitingForParent"
    );

    for (id, name) in [(&parent_id, &parent_name), (&child_id, &child_name)] {
        assert_error(
            contributor,
            ["request", "show", "--request", id],
            "not_found",
        );
        let public_list = contributor.json(["request", "list", "--search", name]);
        assert_request_absent(&public_list, id);
        let serialized = public_list.to_string();
        assert!(!serialized.contains(name));
        assert!(!serialized.contains(&parent_head));
        assert!(!serialized.contains(&parent_path));
        assert!(!serialized.contains(&child_path));
    }

    maintainer.json(["request", "close", "--request", &parent_id, "--yes"]);
    let blocked = maintainer.json(["request", "show", "--request", &child_id]);
    assert_eq!(blocked["result"]["request"]["state"], "Open");
    assert_eq!(
        blocked["result"]["request"]["change"]["stack_status"],
        "parent_closed"
    );
    assert_eq!(
        blocked["result"]["request"]["mergeability"]["status"],
        "ParentClosed"
    );
    let original_head = string_at(&blocked, "/result/request/change/head_oid");
    let local_head = git_stdout(&maintainer.repo, ["rev-parse", "HEAD"]);
    let restacked = maintainer.json(["request", "restack", "--onto", "main"]);
    assert_eq!(restacked["result"]["status"], "pushed");
    assert_eq!(restacked["result"]["request_id"], child_id);
    assert_eq!(restacked["result"]["selected_base"]["kind"], "main");
    assert_eq!(restacked["result"]["original_head_oid"], local_head);
    let backup_ref = string_at(&restacked, "/result/backup_ref");
    assert_eq!(
        git_stdout(&maintainer.repo, ["rev-parse", &backup_ref]),
        local_head
    );
    assert!(!maintainer.repo.join(&parent_path).exists());
    assert_eq!(maintainer.read(&child_path), "child layer\n");
    let published = maintainer.json(["request", "show", "--request", &child_id]);
    assert_eq!(published["result"]["request"]["id"], child_id);
    assert_ne!(
        string_at(&published, "/result/request/change/head_oid"),
        original_head
    );
    assert_eq!(
        published["result"]["request"]["change"]["stack_status"],
        "main"
    );
    assert_eq!(
        published["result"]["request"]["change"]["base"]["review_base_oid"],
        restacked["result"]["selected_base"]["review_base_oid"]
    );
    assert_eq!(
        published["result"]["request"]["change"]["base"]["kind"],
        "main"
    );
    assert_eq!(published["result"]["request"]["change"]["stack_depth"], 1);
    assert_layer(&maintainer.json(["request", "diff"]), &child_path);
    assert_error(
        contributor,
        ["request", "show", "--request", &child_id],
        "not_found",
    );
    maintainer.json(["request", "close", "--request", &child_id, "--yes"]);
    maintainer.sync_main();
    assert!(!maintainer.repo.join(parent_path).exists());
    assert!(!maintainer.repo.join(child_path).exists());
}
