use super::*;

pub(super) fn exercise(contributor: &Actor, maintainer: &Actor, suffix: &str) {
    for extended in [false, true] {
        let scenario = if extended { "extended" } else { "exact" };
        contributor.sync_main();
        let parent_name = format!("e2e-public-{scenario}-parent-{suffix}");
        let child_name = format!("e2e-public-{scenario}-child-{suffix}");
        let parent_path = format!("public-{scenario}-parent-{suffix}.txt");
        let child_path = format!("public-{scenario}-child-{suffix}.txt");

        let parent = contributor.json(["request", "start", &parent_name, "--view", "public"]);
        assert_command(&parent, "request.start");
        assert_eq!(parent["result"]["request"]["view"], "public");
        let parent_id = string_at(&parent, "/result/request/id");
        let parent_head = contributor.publish(&parent_path, "parent layer\n", &parent_path);
        contributor.json(["request", "submit", "--yes"]);
        let parent_diff = contributor.json(["request", "diff"]);
        let parent_revision = string_at(&parent_diff, "/result/revisions/comparison/revision_id");

        let child = contributor.json(["request", "start", &child_name, "--base", &parent_id]);
        assert_command(&child, "request.start");
        let child_id = string_at(&child, "/result/request/id");
        assert_eq!(child["result"]["request"]["view"], "public");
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
            remote_ref(contributor, &format!("refs/requests/{parent_name}"))
        );
        let child_head = contributor.publish(&child_path, "child layer\n", &child_path);
        contributor.json(["request", "submit", "--yes"]);
        let original_diff = contributor.json(["request", "diff"]);
        assert_based_layer(&original_diff, &parent_head, &child_path);
        let child_revision = string_at(&original_diff, "/result/revisions/comparison/revision_id");
        let checks = maintainer.json(["request", "ci", "--request", &child_id]);
        assert_eq!(checks["result"]["checks"]["state"], "no-checks");
        assert_eq!(
            checks["result"]["checks"]["mergeability"]["status"],
            "WaitingForParent"
        );
        assert_error(
            maintainer,
            ["request", "merge", "--request", &child_id, "--yes"],
            "conflict",
        );

        let landed_parent_head = if extended {
            run_git(&contributor.repo, ["switch", &parent_name]);
            let head = contributor.publish(&parent_path, "parent extension\n", &parent_path);
            run_git(&contributor.repo, ["switch", &child_name]);
            let shown = contributor.json(["request", "show"]);
            assert_eq!(
                shown["result"]["request"]["change"]["stack_status"],
                "parent_extended"
            );
            assert_eq!(
                shown["result"]["request"]["change"]["base"]["head_oid"],
                parent_head
            );
            head
        } else {
            parent_head.clone()
        };

        let merged = maintainer.json(["request", "merge", "--request", &parent_id, "--yes"]);
        assert_command(&merged, "request.merge");
        assert_eq!(merged["result"]["response"]["request"]["state"], "Merged");
        run_git(&contributor.repo, ["fetch", "origin", "refs/heads/main"]);
        let view_main_commit = git_stdout(&contributor.repo, ["rev-parse", "FETCH_HEAD"]);
        let local_child_head = git_stdout(&contributor.repo, ["rev-parse", "HEAD"]);
        assert_eq!(view_main_commit, remote_ref(contributor, "refs/heads/main"));
        assert_eq!(
            git_stdout(
                &contributor.repo,
                ["show", &format!("{view_main_commit}:{parent_path}")]
            ),
            if extended {
                "parent extension"
            } else {
                "parent layer"
            }
        );
        assert_eq!(
            merged["result"]["response"]["request"]["merged_head_oid"],
            landed_parent_head
        );
        let shown = contributor.json(["request", "show"]);
        let view_main = string_at(&shown, "/result/request/mergeability/current_main_oid");
        assert_eq!(shown["result"]["request"]["change"]["head_oid"], child_head);
        assert_eq!(
            shown["result"]["request"]["mergeability"]["status"],
            if extended {
                "NeedsMainUpdate"
            } else {
                "NotMaintainer"
            }
        );
        let maintainer_checks = maintainer.json(["request", "ci", "--request", &child_id]);
        assert_eq!(shown["result"]["request"]["change"]["base"]["kind"], "main");
        assert_eq!(
            shown["result"]["request"]["change"]["base"]["review_base_oid"],
            parent_head
        );
        let retained = contributor.json(["request", "diff"]);
        assert_eq!(
            retained["result"]["revisions"]["comparison"],
            original_diff["result"]["revisions"]["comparison"]
        );
        assert_based_layer(&retained, &parent_head, &child_path);

        if extended {
            assert_eq!(
                shown["result"]["request"]["change"]["stack_status"],
                "needs_main_update"
            );
            assert_eq!(
                maintainer_checks["result"]["checks"]["mergeability"]["status"],
                "NeedsMainUpdate"
            );
            assert_error(
                maintainer,
                ["request", "merge", "--request", &child_id, "--yes"],
                "conflict",
            );
            let restacked = contributor.json(["request", "restack", "--onto", "main"]);
            assert_command(&restacked, "request.restack");
            assert_eq!(restacked["result"]["status"], "pushed");
            assert_eq!(restacked["result"]["selected_base"]["kind"], "main");
            assert_eq!(
                restacked["result"]["selected_base"]["review_base_oid"],
                view_main
            );
            assert_eq!(restacked["result"]["original_head_oid"], local_child_head);
            let backup = string_at(&restacked, "/result/backup_ref");
            assert_eq!(
                git_stdout(&contributor.repo, ["rev-parse", &backup]),
                local_child_head
            );
            assert_eq!(contributor.read(&parent_path), "parent extension\n");
            assert_eq!(contributor.read(&child_path), "child layer\n");
            let published = contributor.json(["request", "show"]);
            assert_command(&published, "request.show");
            assert_eq!(
                published["result"]["request"]["change"]["base"]["review_base_oid"],
                view_main
            );
            assert_eq!(
                published["result"]["request"]["change"]["main_ancestor_oid"],
                view_main
            );
            assert_eq!(
                published["result"]["request"]["change"]["stack_status"],
                "main"
            );
            let restacked_head = string_at(&published, "/result/request/change/head_oid");
            assert_ne!(restacked_head, child_head);
            run_git(
                &contributor.repo,
                ["merge-base", "--is-ancestor", &view_main_commit, "HEAD"],
            );
            let revised = contributor.json(["request", "diff"]);
            assert_based_layer(&revised, &view_main, &child_path);
            assert_ne!(
                string_at(&revised, "/result/revisions/comparison/revision_id"),
                child_revision
            );
            let previous = contributor.json(["request", "diff", "--revision", &child_revision]);
            assert_eq!(
                previous["result"]["revisions"]["comparison"],
                original_diff["result"]["revisions"]["comparison"]
            );
            assert_based_layer(&previous, &parent_head, &child_path);
        } else {
            assert_eq!(shown["result"]["request"]["change"]["stack_status"], "main");
            assert_eq!(
                shown["result"]["request"]["change"]["main_ancestor_oid"],
                view_main
            );
            assert_eq!(
                maintainer_checks["result"]["checks"]["mergeability"]["status"],
                "Ready"
            );
            assert_eq!(
                shown["result"]["request"]["mergeability"]["request_head_oid"],
                child_head
            );
        }

        let merged = maintainer.json(["request", "merge", "--request", &child_id, "--yes"]);
        assert_eq!(merged["result"]["response"]["request"]["state"], "Merged");
        contributor.sync_main();
        assert_eq!(
            contributor.read(&parent_path),
            if extended {
                "parent extension\n"
            } else {
                "parent layer\n"
            }
        );
        assert_eq!(contributor.read(&child_path), "child layer\n");
        assert!(!contributor.repo.join("internal/notes.md").exists());
        maintainer.sync_main();
        assert_eq!(maintainer.read(&child_path), "child layer\n");
        assert!(maintainer.repo.join("internal/notes.md").is_file());
    }
}

fn assert_based_layer(diff: &Value, base: &str, path: &str) {
    assert_eq!(diff["result"]["revisions"]["comparison"]["base_oid"], base);
    assert_layer(diff, path);
}
