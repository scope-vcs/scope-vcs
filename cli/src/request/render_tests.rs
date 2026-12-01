use super::*;
use crate::api::RequestChecksResponse;
use serde_json::json;

#[test]
fn detail_lines_render_the_request_summary() {
    let mut request = summary();
    request.state = RequestState::Open;
    request.submitted_at_unix = Some(10);
    request.permissions.can_edit_identity = true;
    request.invitees = serde_json::from_value(json!([{
        "user": {"id": "scope_usr_devon", "handle": "devon"},
        "invited_by_user_id": "scope_usr_author",
        "created_at_unix": 5
    }]))
    .unwrap();

    let rendered = request_detail_lines(
        &scope_api_contract::RequestDetailResponse {
            closer: None,
            request,
            author: None,
            author_record: None,
            claimer: None,
            asker: None,
            resolution_rollup: Default::default(),
            stack_navigation: scope_api_contract::RequestStackNavigationResponse {
                parent: None,
                ancestors: Vec::new(),
                ancestors_unavailable: false,
                children: scope_api_contract::RequestChildrenPageResponse {
                    requests: Vec::new(),
                    next_cursor: None,
                },
            },
            diff_stat: Some(scope_api_contract::RequestDiffStatResponse {
                additions: 128,
                deletions: 41,
                changed_files: 6,
            }),
            links: serde_json::from_value(json!({
                "resolves": [{
                    "id": "req_ask", "handle": "r-3", "title": "Login times out",
                    "author": null, "status": "NoChangeYet"
                }],
                "resolved_by": [{
                    "id": "req_two", "handle": "probe-timeout", "title": "Raise the probe timeout",
                    "author": {"id": "scope_usr_priya", "handle": "priya"}, "status": "Ready"
                }],
                "close_named": null
            }))
            .unwrap(),
        },
        &Views::builtin(),
    );

    assert_eq!(
        rendered,
        [
            "open       fix-refs (req_one) — Fix request refs · head bbbbbbb",
            "  lifecycle: open · submitted",
            "  branch: fix-refs · base Public main aaaaaaa · head bbbbbbb",
            "  changes: +128 -41 across 6 files",
            "  stack: depth 1 · Main",
            "  review base: main @ aaaaaaa",
            "  description: Atomic updates",
            "  invitees: @devon",
            "  resolves: Login times out (r-3) · no change yet",
            "  resolved by: Raise the probe timeout (probe-timeout) · @priya · ready to merge",
            "  capabilities: edit",
            "  mergeability: draft",
        ]
    );
}

#[test]
fn ask_only_detail_shows_who_asked_and_how_to_start_its_change_without_any_oid() {
    let detail = |origin: serde_json::Value, asker: serde_json::Value| {
        let mut request = summary();
        request.handle = "r-3".into();
        request.title = "Login times out".into();
        request.description_markdown = String::new();
        request.state = RequestState::Asked;
        request.change = None;
        request.ask = Some(
            serde_json::from_value(json!({
                "handle": "r-3", "number": 3, "origin": origin,
                "text_markdown": "It hangs after 30s", "asked_at_unix": 1,
                "suggested_branch_name": "login-times-out"
            }))
            .unwrap(),
        );
        scope_api_contract::RequestDetailResponse {
            request,
            author: None,
            author_record: None,
            claimer: None,
            closer: None,
            asker: serde_json::from_value(asker).unwrap(),
            resolution_rollup: scope_api_contract::RequestResolutionRollupResponse {
                total: 3,
                merged: 2,
                open: 1,
            },
            stack_navigation: serde_json::from_value(json!({
                "parent": null, "ancestors": [], "ancestors_unavailable": false,
                "children": {"requests": [], "next_cursor": null}
            }))
            .unwrap(),
            diff_stat: None,
            links: serde_json::from_value(
                json!({"resolves": [], "resolved_by": [], "close_named": null}),
            )
            .unwrap(),
        }
    };

    let mut attachable = detail(
        json!({"kind": "native"}),
        json!({"kind": "user", "user": {"id": "scope_usr_devon", "handle": "devon"}}),
    );
    let non_attachable = request_detail_lines(&attachable, &Views::builtin());
    assert_eq!(
        non_attachable[..6],
        [
            "asked      r-3 (req_one) — Login times out",
            "  lifecycle: asked · not yet submitted",
            "  ask: r-3 · asked by @devon",
            "  ask text: It hangs after 30s",
            "  change: none yet · Public view · start one with `scope request start login-times-out --resolves r-3`",
            "  invitees: none",
        ]
    );
    attachable.request.permissions.can_attach_change = true;
    let native = request_detail_lines(&attachable, &Views::builtin());
    assert_eq!(
        native[..6],
        [
            "asked      r-3 (req_one) — Login times out",
            "  lifecycle: asked · not yet submitted",
            "  ask: r-3 · asked by @devon",
            "  ask text: It hangs after 30s",
            "  change: none yet · Public view · start one with `scope request start login-times-out --for r-3`",
            "  invitees: none",
        ]
    );
    assert!(
        native.contains(&"  resolution: 2 of 3 resolving requests merged · 1 open".to_string())
    );
    assert!(
        !native.iter().any(|line| line.contains("head ")),
        "{native:?}"
    );

    let imported = request_detail_lines(
        &detail(
            json!({"kind": "github_issue", "github_issue_number": 142,
                "source_url": "https://github.com/owner/repo/issues/142"}),
            json!({"kind": "github", "account": {"github_user_id": 9, "login": "octo",
                "account_type": "user", "avatar_url": null}}),
        ),
        &Views::builtin(),
    );
    assert_eq!(
        imported[2],
        "  ask: r-3 · GitHub issue #142 (https://github.com/owner/repo/issues/142) · asked by octo on GitHub"
    );
}

#[test]
fn activity_renders_every_wire_event_in_order_and_escapes_free_text() {
    let identity = json!({"title_sha256": oid('a'), "title_byte_count": 5,
        "description_sha256": oid('b'), "description_byte_count": 10});
    let payloads = [
        json!({"Started": {"identity": identity}}),
        json!({"Submitted": {"head_oid": oid('a')}}),
        json!({"RevisionPushed": {"old_head_oid": oid('a'), "new_head_oid": oid('b'), "note": "note\n\u{1b}[31m"}}),
        json!({"Merged": {"head_oid": oid('b'), "main_oid": oid('c')}}),
        json!({"Closed": {"head_oid": oid('b')}}),
        json!({"IdentityEdited": {"before": identity, "after": identity}}),
        json!({"DiscussionResolved": {"discussion_id": "discussion\nresolved"}}),
        json!({"DiscussionReopened": {"discussion_id": "discussion\treopened"}}),
        json!({"AutoMergeEnabled": {"intent_id": "ami_one", "revision_id": "rev_one", "head_oid": oid('b')}}),
        json!({"AutoMergeCancelled": {"intent_id": "ami_one", "revision_id": "rev_one", "head_oid": oid('b')}}),
        json!({"AutoMergeStopped": {"intent_id": "ami_two", "revision_id": "rev_one", "head_oid": oid('b'), "reason": "ChecksFailed"}}),
        json!({"AutoMergeFulfilled": {"intent_id": "ami_three", "revision_id": "rev_one", "head_oid": oid('b'), "main_oid": oid('c')}}),
        json!({"AutoMergeStopped": {"intent_id": "ami_four", "revision_id": "rev_one", "head_oid": oid('b'), "reason": "ParentRewritten"}}),
        json!({"AutoMergeStopped": {"intent_id": "ami_five", "revision_id": "rev_one", "head_oid": oid('b'), "reason": "ParentClosed"}}),
        json!({"AutoMergeStopped": {"intent_id": "ami_six", "revision_id": "rev_one", "head_oid": oid('b'), "reason": "AncestorBlocked"}}),
        json!({"AutoMergeStopped": {"intent_id": "ami_seven", "revision_id": "rev_one", "head_oid": oid('b'), "reason": "NeedsMainUpdate"}}),
        json!({"BaseRetargeted": {"old_base": {"kind":"request","request_id":"req_parent","revision_id":"rev_parent","head_oid":oid('a')}, "landed_head_oid": oid('b'), "main_oid": oid('c')}}),
        json!({"BaseRetargeted": {"old_base": {"kind":"request","request_id":"req_parent","revision_id":"rev_parent","head_oid":oid('a')}, "landed_head_oid": oid('b'), "main_oid": null}}),
        json!({"Merged": {"head_oid": oid('b'), "main_oid": null}}),
        json!({"AutoMergeFulfilled": {"intent_id": "ami_eight", "revision_id": "rev_one", "head_oid": oid('b'), "main_oid": null}}),
    ];
    let activity: RequestActivityPageResponse = serde_json::from_value(json!({
        "events": payloads.into_iter().enumerate().rev().map(|(i, payload)| event(i as u64 + 1, payload)).collect::<Vec<_>>(),
        "through_position": 20
    })).unwrap();
    let lines = request_activity_lines(&activity);
    assert_eq!(lines.len(), 20);
    for (line, label) in lines.iter().zip([
        "Started request",
        "Submitted",
        "Revision pushed",
        "Merged",
        "Closed",
        "Edited title or description",
        "Resolved discussion",
        "Reopened discussion",
        "Enabled auto-merge",
        "Canceled auto-merge",
        "Stopped auto-merge",
        "Fulfilled auto-merge",
        "Stopped auto-merge",
        "Stopped auto-merge",
        "Stopped auto-merge",
        "Stopped auto-merge",
        "Parent landed",
        "Parent landed",
        "Merged",
        "Fulfilled auto-merge",
    ]) {
        assert!(line.starts_with(label), "{line}");
        assert!(!line.chars().any(char::is_control), "{line:?}");
    }
    assert!(lines[2].contains("note  [31m"), "{}", lines[2]);
    let main_oid = oid('c');
    assert!(lines[3].contains(short_oid(&main_oid)));
    assert!(lines[10].contains("CI failed"), "{}", lines[10]);
    for (line, reason) in lines[12..16].iter().zip([
        "the parent request was rewritten",
        "the parent request was closed",
        "an ancestor request is blocked",
        "request view main moved; restack onto main",
    ]) {
        assert!(line.contains(reason), "{line}");
    }
    assert!(lines[16].contains(" · main ccccccc"), "{}", lines[16]);
    for line in &lines[17..] {
        assert!(line.contains(" · head bbbbbbb"), "{line}");
        assert!(!line.contains(" · main"), "{line}");
    }
}

#[test]
fn discussion_receipts_show_line_ranges_and_their_latest_position() {
    let receipt = |anchor: serde_json::Value| {
        let response: RequestDiscussionMutationResponse = serde_json::from_value(json!({
            "discussion": {
                "id": "dsc_one", "request_id": "req_one", "client_discussion_id": "client",
                "opened_position": 1, "last_activity_position": 1, "author": null,
                "body_markdown": "Looks off", "anchor": anchor, "status": "Open",
                "reply_count": 0, "read_through_position": 1, "unread_count": 0,
                "latest_replies": [], "created_at_unix": 1, "resolved_at_unix": null,
                "resolved_by": null
            }
        }))
        .unwrap();
        discussion_started_receipt("req_one", &response)[1].clone()
    };
    let anchor = |lines: serde_json::Value, latest: serde_json::Value| {
        json!({"revision_id": "rev_1", "revision_position": 1, "commit_oid": null,
            "path": "/src/lib.rs", "lines": lines, "latest": latest})
    };

    assert_eq!(
        receipt(anchor(
            json!({"side": "new", "start_line": 7, "end_line": 9}),
            json!({"kind": "mapped", "revision_id": "rev_2", "start_line": 10, "end_line": 12})
        )),
        "Revision rev_1 · /src/lib.rs:7-9 (new) · latest revision rev_2: 10-12"
    );
    assert_eq!(
        receipt(anchor(
            json!({"side": "old", "start_line": 4, "end_line": 4}),
            json!({"kind": "outdated", "revision_id": "rev_2"})
        )),
        "Revision rev_1 · /src/lib.rs:4 (old) · outdated on latest revision rev_2"
    );
}

#[test]
fn receipts_for_imported_discussions_credit_the_github_account() {
    let response = |author: serde_json::Value| -> RequestDiscussionMutationResponse {
        serde_json::from_value(json!({
            "discussion": {
                "id": "dsc_one", "request_id": "req_one", "client_discussion_id": "github:review-comment:7",
                "opened_position": 1, "last_activity_position": 2, "author": author,
                "body_markdown": "Guard this", "anchor": null, "status": "Resolved",
                "reply_count": 0, "read_through_position": 2, "unread_count": 0,
                "latest_replies": [], "created_at_unix": 1, "resolved_at_unix": 2,
                "resolved_by": {"kind": "user", "id": "usr_author", "handle": "author"}
            }
        }))
        .unwrap()
    };
    let bot = json!({
        "kind": "github",
        "account": {"github_user_id": 9, "login": "greptile-apps[bot]", "account_type": "bot",
            "avatar_url": null},
        "source_url": "https://github.com/octo/repo/pull/1#discussion_r7\u{001b}[31m"
    });

    assert_eq!(
        discussion_resolved_receipt(&response(bot)),
        "Resolved discussion dsc_one from greptile-apps[bot] via GitHub \
         (https://github.com/octo/repo/pull/1#discussion_r7 [31m)"
    );
    assert_eq!(
        discussion_resolved_receipt(&response(
            json!({"kind": "user", "id": "usr_author", "handle": "author"})
        )),
        "Resolved discussion dsc_one"
    );
    assert_eq!(
        discussion_resolved_receipt(&response(serde_json::Value::Null)),
        "Resolved discussion dsc_one"
    );
}

#[test]
fn wait_labels_are_concise_and_saturating() {
    assert_eq!(wait_label(3_590, 3_600), "<1m");
    assert_eq!(wait_label(0, 3_600), "1h");
    assert_eq!(wait_label(4_000, 3_600), "<1m");
}

#[test]
fn checks_awaiting_approval_name_each_workflow_and_how_to_start_them() {
    let checks: RequestChecksResponse = serde_json::from_value(json!({
        "request_id": "req_one", "head_oid": oid('b'), "state": "awaiting-approval",
        "outcome": "awaiting-approval",
        "message": null, "can_approve": true, "github_push": null,
        "changes_github_workflows": false, "private_request_on_public_github": false, "review_bots": [], "review_bots_enforced": false,
        "checks": [
            {"name": "checks\u{001b}[31m", "status": null, "conclusion": null,
                "details_url": null},
            {"name": "lint", "status": null, "conclusion": null, "details_url": null}
        ],
        "mergeability": {
            "status": "ChecksAwaitingApproval", "current_main_oid": oid('a'),
            "request_head_oid": oid('b'),
            "reason": "CI is waiting for a maintainer to start it"
        }
    }))
    .unwrap();

    let rendered = request_checks_lines(&checks).join("\n");

    assert!(rendered.contains("head bbbbbbb"), "{rendered}");
    assert!(
        rendered.contains("waiting for maintainer approval"),
        "{rendered}"
    );
    assert!(
        rendered.contains("checks [31m · GitHub · no run yet"),
        "{rendered}"
    );
    assert!(
        rendered.contains("lint · GitHub · no run yet"),
        "{rendered}"
    );
    assert!(
        rendered.contains("Mergeability: CI is waiting for a maintainer to start it"),
        "{rendered}"
    );
    assert!(
        rendered.contains(&format!("scope request ci --approve --head {}", oid('b'))),
        "{rendered}"
    );
    assert!(!rendered.contains('\u{1b}'), "{rendered:?}");
}

#[test]
fn started_checks_report_each_state_and_where_its_logs_are() {
    let checks: RequestChecksResponse = serde_json::from_value(json!({
        "request_id": "req_one", "head_oid": oid('b'), "state": "started", "outcome": "failed",
        "message": null, "can_approve": false, "github_push": null,
        "changes_github_workflows": false, "private_request_on_public_github": false, "review_bots": [], "review_bots_enforced": false,
        "checks": [
            {"name": "ci / test", "status": "completed",
                "conclusion": "timed_out",
                "details_url": "https://github.com/o/r/runs/1\u{001b}[31m"},
            {"name": "ci / lint", "status": "in_progress",
                "conclusion": null, "details_url": null},
            {"name": "ci / docs", "status": null,
                "conclusion": null, "details_url": null}
        ],
        "mergeability": {
            "status": "ChecksFailed", "current_main_oid": oid('a'),
            "request_head_oid": oid('b'), "reason": "a required result did not succeed"
        }
    }))
    .unwrap();

    let rendered = request_checks_lines(&checks).join("\n");

    assert!(rendered.contains("CI: failed"), "{rendered}");
    assert!(
        rendered.contains("ci / test · GitHub · timed out (https://github.com/o/r/runs/1 [31m)"),
        "{rendered}"
    );
    assert!(
        rendered.contains("ci / lint · GitHub · in progress\n"),
        "{rendered}"
    );
    assert!(
        rendered.contains("ci / docs · GitHub · no run yet"),
        "{rendered}"
    );
    assert!(
        rendered.contains("Mergeability: a required result did not succeed"),
        "{rendered}"
    );
    assert!(!rendered.contains("--approve"), "{rendered}");
    assert!(!rendered.contains('\u{1b}'), "{rendered:?}");
}

#[test]
fn started_checks_that_all_succeeded_report_ci_passed() {
    let checks: RequestChecksResponse = serde_json::from_value(json!({
        "request_id": "req_one", "head_oid": oid('b'), "state": "started", "outcome": "clear",
        "message": null, "can_approve": false, "changes_github_workflows": false,
        "private_request_on_public_github": false, "review_bots": [], "review_bots_enforced": false,
        "github_push": {"state": "sent", "branch": "scope/requests/req_one", "error": null},
        "checks": [{"name": "Required PR checks", "status": "completed",
            "conclusion": "success", "details_url": null}],
        "mergeability": {
            "status": "Ready", "current_main_oid": oid('a'),
            "request_head_oid": oid('b'), "reason": null
        }
    }))
    .unwrap();

    assert_eq!(
        request_checks_lines(&checks),
        [
            "Request req_one, head bbbbbbb",
            "CI: passed",
            "  Required PR checks · GitHub · succeeded",
            "GitHub: sent to scope/requests/req_one",
            "Mergeability: ready",
        ]
    );
}

#[test]
fn github_checks_say_where_the_revision_is_and_warn_before_running_changed_workflows() {
    let checks = |state: &str, push: serde_json::Value, can_approve: bool| {
        serde_json::from_value::<RequestChecksResponse>(json!({
            "request_id": "req_one", "head_oid": oid('b'), "state": state,
            "outcome": if state == "started" { "pending" } else { state },
            "message": null, "can_approve": can_approve, "github_push": push,
            "changes_github_workflows": can_approve, "private_request_on_public_github": false, "review_bots": [], "review_bots_enforced": false,
            "checks": [{"name": "ci / test", "status": null,
                "conclusion": null, "details_url": null}],
            "mergeability": {
                "status": "ChecksPending", "current_main_oid": oid('a'),
                "request_head_oid": oid('b'), "reason": "CI has not finished"
            }
        }))
        .unwrap()
    };
    let push = |state: &str, error: Option<&str>| json!({"state": state, "branch": "scope/requests/req_one", "error": error});

    let awaiting = request_checks_lines(&checks(
        "awaiting-approval",
        push("awaiting_approval", None),
        true,
    ))
    .join("\n");
    assert!(
        awaiting.contains("ci / test · GitHub · no run yet"),
        "{awaiting}"
    );
    assert!(
        awaiting.contains("GitHub: waits for approval before going to scope/requests/req_one"),
        "{awaiting}"
    );
    assert!(
        awaiting.contains("This request changes GitHub workflow files."),
        "{awaiting}"
    );
    assert!(
        awaiting.contains(
            "Send this revision to GitHub Actions with `scope request ci --approve --head bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb`."
        ),
        "{awaiting}"
    );

    for (state, error, ci, line) in [
        (
            "sending",
            None,
            "CI: starting",
            "GitHub: sending to scope/requests/req_one",
        ),
        (
            "sending",
            Some("remote rejected\u{001b}[31m"),
            "CI: starting",
            "GitHub: sending to scope/requests/req_one again; the last attempt failed: remote rejected [31m",
        ),
        (
            "sent",
            None,
            "CI: running",
            "GitHub: sent to scope/requests/req_one",
        ),
        (
            "failed",
            Some("remote rejected"),
            "CI: couldn't start",
            "GitHub: sending to scope/requests/req_one failed: remote rejected",
        ),
    ] {
        let rendered =
            request_checks_lines(&checks("started", push(state, error), false)).join("\n");
        assert!(rendered.contains(ci), "{rendered}");
        assert!(rendered.contains(line), "{rendered}");
        assert!(!rendered.contains("--approve"), "{rendered}");
        assert!(!rendered.contains('\u{1b}'), "{rendered:?}");
        assert!(!rendered.contains("public GitHub repository"), "{rendered}");
    }

    let mut public = checks("started", push("sent", None), false);
    public.private_request_on_public_github = true;
    assert!(
        request_checks_lines(&public)
            .join("\n")
            .contains("this request is public there")
    );
}

#[test]
fn a_carrier_pull_request_is_named_with_its_link_and_state() {
    let base = json!({
        "request_id": "req_one", "head_oid": oid('b'), "state": "no-checks",
        "outcome": "clear", "message": null, "can_approve": false, "github_push": null,
        "changes_github_workflows": false, "private_request_on_public_github": false, "review_bots": [], "review_bots_enforced": false,
        "checks": [],
        "mergeability": {
            "status": "ChecksPending", "current_main_oid": oid('a'),
            "request_head_oid": oid('b'), "reason": "CI has not finished"
        }
    });
    let url = "https://github.com/o/r/pull/5";
    for (state, number, error, line) in [
        ("opening", None, None, "GitHub: opening a pull request"),
        (
            "opening",
            None,
            Some("GitHub was down"),
            "GitHub: opening a pull request again; the last attempt failed: GitHub was down",
        ),
        (
            "open",
            Some(5),
            None,
            "GitHub: pull request #5 (https://github.com/o/r/pull/5) for review bots",
        ),
        (
            "closed_on_github",
            Some(5),
            None,
            "GitHub: pull request #5 (https://github.com/o/r/pull/5) was closed on GitHub",
        ),
        (
            "failed",
            None,
            Some("no permission\u{001b}[31m"),
            "GitHub: keeping the pull request in step failed: no permission [31m",
        ),
    ] {
        let mut value = base.clone();
        value["github_pull_request"] = json!({
            "state": state, "number": number, "url": number.map(|_| url), "error": error,
        });
        let checks: RequestChecksResponse = serde_json::from_value(value).unwrap();
        let rendered = request_checks_lines(&checks).join("\n");
        assert!(rendered.contains(line), "{rendered}");
        assert!(!rendered.contains('\u{1b}'), "{rendered:?}");
    }
}

#[test]
fn review_bots_show_how_far_each_got_and_why_they_hold_the_merge() {
    let checks: RequestChecksResponse = serde_json::from_value(json!({
        "request_id": "req_one", "head_oid": oid('b'), "state": "no-checks",
        "outcome": "clear", "message": null, "can_approve": false, "github_push": null,
        "changes_github_workflows": false, "private_request_on_public_github": false,
        "review_bots": [
            { "login": "chatgpt-codex-connector[bot]", "required": true, "state": "working" },
            { "login": "greptile-apps[bot]", "required": false, "state": "clear" },
            { "login": "octo\u{001b}[31m[bot]", "required": false, "state": "commented" },
        ],
        "review_bots_enforced": true,
        "checks": [],
        "mergeability": {
            "status": "ReviewsPending", "current_main_oid": oid('a'), "request_head_oid": oid('b'),
            "reason": "a required review bot has not finished the latest commit"
        }
    }))
    .unwrap();
    let rendered = request_checks_lines(&checks).join("\n");
    assert!(
        rendered.contains(
            "Review bots:\n  chatgpt-codex-connector[bot] (required) is reviewing\n  greptile-apps[bot] finished with nothing found\n  octo [31m[bot] finished with comments"
        ),
        "{rendered}"
    );
    assert!(
        rendered.contains("Mergeability: a required review bot has not finished the latest commit"),
        "{rendered}"
    );
    let mut codex_only = checks;
    codex_only.review_bots.truncate(1);
    assert_eq!(
        review_bots_detail_lines(&codex_only),
        ["  review bots: chatgpt-codex-connector[bot] (required) is reviewing"]
    );
    codex_only.review_bots.clear();
    assert!(review_bots_detail_lines(&codex_only).is_empty());
}

#[test]
fn required_review_bots_say_when_they_do_not_hold_the_merge() {
    let mut checks: RequestChecksResponse = serde_json::from_value(json!({
        "request_id": "req_one", "head_oid": oid('b'), "state": "no-checks",
        "outcome": "clear", "message": null, "can_approve": false, "github_push": null,
        "changes_github_workflows": false, "private_request_on_public_github": false,
        "review_bots": [
            { "login": "chatgpt-codex-connector[bot]", "required": true, "state": "not_started" },
        ],
        "review_bots_enforced": false,
        "checks": [],
        "mergeability": {
            "status": "Ready", "current_main_oid": oid('a'), "request_head_oid": oid('b'),
            "reason": null
        }
    }))
    .unwrap();
    let note = "  Required review bots do not hold the merge while the repository opens no pull requests for review bots.";
    assert_eq!(review_bots_detail_lines(&checks)[1], note);
    assert!(request_checks_lines(&checks).join("\n").contains(note));
    checks.review_bots[0].required = false;
    assert_eq!(review_bots_detail_lines(&checks).len(), 1);
}

#[test]
fn a_head_without_checks_says_so_and_a_broken_workflow_shows_its_message() {
    let no_checks: RequestChecksResponse = serde_json::from_value(json!({
        "request_id": "req_one", "head_oid": oid('b'), "state": "no-checks",
        "outcome": "clear", "message": null, "can_approve": false, "github_push": null,
        "changes_github_workflows": false, "private_request_on_public_github": false, "review_bots": [], "review_bots_enforced": false, "checks": [],
        "mergeability": {
            "status": "Ready", "current_main_oid": oid('a'),
            "request_head_oid": oid('b'), "reason": null
        }
    }))
    .unwrap();
    let broken: RequestChecksResponse = serde_json::from_value(json!({
        "request_id": "req_one", "head_oid": oid('b'), "state": "configuration-error",
        "outcome": "configuration-error", "message": "checks.yml: unknown key 'runs-on'", "can_approve": false, "github_push": null,
        "changes_github_workflows": false, "private_request_on_public_github": false, "review_bots": [], "review_bots_enforced": false, "checks": [],
        "mergeability": {
            "status": "ChecksConfigurationError", "current_main_oid": oid('a'),
            "request_head_oid": oid('b'),
            "reason": "the request head\u{2019}s workflow configuration is invalid"
        }
    }))
    .unwrap();

    let rendered = request_checks_lines(&no_checks).join("\n");
    assert!(rendered.contains("CI: not required"), "{rendered}");
    assert!(rendered.contains("No CI is required"), "{rendered}");
    assert!(rendered.contains("Mergeability: ready"), "{rendered}");

    let rendered = request_checks_lines(&broken).join("\n");
    assert!(rendered.contains("CI: configuration error"), "{rendered}");
    assert!(rendered.contains("unknown key 'runs-on'"), "{rendered}");
    assert!(
        rendered.contains("workflow configuration is invalid"),
        "{rendered}"
    );
}

#[test]
fn an_unevaluated_head_reports_ci_as_not_evaluated() {
    let unevaluated: RequestChecksResponse = serde_json::from_value(json!({
        "request_id": "req_one", "head_oid": oid('b'), "state": null,
        "outcome": "not-evaluated", "message": null, "can_approve": false, "github_push": null,
        "changes_github_workflows": false, "private_request_on_public_github": false, "review_bots": [], "review_bots_enforced": false, "checks": [],
        "mergeability": {
            "status": "ChecksNotEvaluated", "current_main_oid": oid('a'),
            "request_head_oid": oid('b'),
            "reason": "CI has not been evaluated for this commit yet"
        }
    }))
    .unwrap();

    let rendered = request_checks_lines(&unevaluated).join("\n");

    assert!(
        rendered.contains("CI: not evaluated for this commit yet"),
        "{rendered}"
    );
    assert!(!rendered.contains("No CI is required"), "{rendered}");
    assert!(
        rendered.contains("Mergeability: CI has not been evaluated"),
        "{rendered}"
    );
}

fn summary() -> RequestSummaryResponse {
    serde_json::from_str(
        r#"{
            "id":"req_one","handle":"fix-refs","title":"Fix request refs",
            "description_markdown":"Atomic updates","author_user_id":"scope_usr_author",
            "author_role":"Public","view":"public",
            "change":{"branch_name":"fix-refs",
                "base":{"kind":"main","review_base_oid":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},"base_version":1,"stack_status":"main","stack_depth":1,"main_ancestor_oid":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "head_oid":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","pushed_at_unix":null},
            "state":"Draft",
            "activity_version":1,
            "submitted_at_unix":null,"closed_at_unix":null,"closed_by_user_id":null,
            "merged_at_unix":null,"merged_by_user_id":null,
            "merged_head_oid":null,"merged_main_oid":null,"created_at_unix":1,
            "updated_at_unix":2,"invitees":[],
            "permissions":{"can_view_activity":false,"can_open_discussion":false,"can_reply_to_discussion":false,"can_wait_after_reply":false, "can_comment_on_change":false,
                "can_edit_identity":false,"can_read_change":true,"can_pull_branch":false,"can_push_branch":false,
                "can_submit":false, "can_start_work":false,"can_release_work":false,"can_attach_change":false,
                "can_manage_invitees":false,"can_leave_request":false,
                "can_close":false, "can_reopen":false,"can_merge":false},
            "mergeability":{"status":"Draft",
                "current_main_oid":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "request_head_oid":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","reason":null}
        }"#,
    )
    .unwrap()
}

fn event(position: u64, payload: serde_json::Value) -> serde_json::Value {
    json!({
        "id": format!("event_{position}"),
        "position": position,
        "actor": {"id": "scope_usr_actor", "handle": "actor"},
        "kind": payload.as_object().unwrap().keys().next().unwrap(),
        "payload": payload,
        "created_at_unix": position * 10
    })
}

fn oid(character: char) -> String {
    std::iter::repeat_n(character, 40).collect()
}

#[test]
fn delivery_lines_say_the_head_has_not_reached_github_until_it_is_sent() {
    let delivered = |push: serde_json::Value| {
        github_delivery_lines(
            &serde_json::from_value::<RequestChecksResponse>(json!({
                "request_id": "req_one", "head_oid": oid('b'), "state": "started",
                "outcome": "pending", "message": null, "can_approve": false,
                "changes_github_workflows": false, "private_request_on_public_github": false,
                "review_bots": [], "review_bots_enforced": false, "github_push": push,
                "checks": [], "mergeability": {
                    "status": "ChecksPending", "current_main_oid": oid('a'),
                    "request_head_oid": oid('b'), "reason": "CI has not finished"
                }
            }))
            .unwrap(),
        )
    };
    let push = |state: &str, error: Option<&str>| json!({"state": state, "branch": "scope/requests/req_one", "error": error});
    let watch = "Watch it with `scope request ci`.";

    assert!(delivered(serde_json::Value::Null).is_empty());
    for (state, error, line) in [
        (
            "sending",
            None,
            "GitHub: head bbbbbbb is queued for scope/requests/req_one; its checks start once it arrives.",
        ),
        (
            "sending",
            Some("GitHub's rate limit was reached"),
            "GitHub: head bbbbbbb is queued for scope/requests/req_one; its checks start once it arrives. The last attempt failed: GitHub's rate limit was reached",
        ),
        (
            "awaiting_approval",
            None,
            "GitHub: head bbbbbbb waits for maintainer approval before going to scope/requests/req_one; its checks start once it arrives.",
        ),
        ("sent", None, "GitHub: sent to scope/requests/req_one"),
        (
            "failed",
            Some("push refused"),
            "GitHub: sending to scope/requests/req_one failed: push refused",
        ),
    ] {
        assert_eq!(delivered(push(state, error)), [line, watch], "{state}");
    }
}
