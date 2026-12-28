use super::{ViewId, new_client_mutation_id, start_view};
use crate::api::RepositoryActor;
use scope_domain::views::Views;

#[test]
fn client_mutation_ids_are_unique_across_kinds() {
    let mut ids = std::collections::HashSet::new();
    for kind in ["discussion", "reply", "discussion", "reply"] {
        assert!(ids.insert(new_client_mutation_id(kind).unwrap()));
    }
}

fn agent_views() -> Views {
    serde_json::from_value(serde_json::json!({
        "zones": ["public", "private", "agent"],
        "views": [
            {"id": "public", "name": "Public", "zones": ["public"], "readers": "anyone"},
            {"id": "private", "name": "Private", "zones": "all", "readers": "assigned"},
            {"id": "agent", "name": "Agent", "zones": ["agent", "public"], "readers": "assigned"},
        ],
    }))
    .unwrap()
}

fn access(actor: RepositoryActor, view: &str) -> crate::api::RepositoryAccessResponse {
    crate::api::RepositoryAccessResponse {
        actor,
        view: Some(ViewId::parse(view).unwrap()),
        can_push: false,
        can_change_file_visibility: false,
        can_manage_members: false,
        can_delete_repo: false,
    }
}
#[test]
fn request_view_defaults_follow_repository_access() {
    let views = agent_views();
    for (actor, view) in [
        (RepositoryActor::Owner, "private"),
        (RepositoryActor::Member, "private"),
        (RepositoryActor::Member, "agent"),
        (RepositoryActor::Public, "public"),
    ] {
        assert_eq!(
            start_view(&access(actor, view), &views, None).unwrap(),
            ViewId::parse(view).unwrap()
        );
    }
}

#[test]
fn an_unreachable_import_check_is_reported_without_failing_the_request() {
    let client = crate::api::http_client_builder().build().unwrap();
    let api = crate::api::ApiSession::new(
        &client,
        "http://127.0.0.1:1",
        crate::api::Bearer::Issued("token"),
    );
    let target = crate::api::RequestTarget {
        owner: "owner",
        repo: "repo",
        request_id: "req_1",
    };

    let lines =
        super::render::import_change_lines(&super::check_imports(api, target), &agent_views());

    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("Imports: not checked"), "{lines:?}");
}

#[test]
fn an_incomplete_import_check_is_not_shown_as_clean() {
    let response = serde_json::from_value(serde_json::json!({
        "status": "Ready",
        "error": "only some languages were checked",
        "diff": {
            "base_commit_oid": "base",
            "head_commit_oid": "head",
            "added_edges": [],
            "removed_edges": [],
            "added_edge_count": 0,
            "removed_edge_count": 0,
            "new_crossing_count": 0,
            "resolved_crossing_count": 0,
            "new_crossings": [],
            "resolved_crossings": [],
            "newly_unreferenced_files": [],
        },
    }))
    .unwrap();

    assert_eq!(
        super::render::import_change_lines(&response, &agent_views()),
        ["Imports: incomplete · only some languages were checked"]
    );
}

#[test]
fn inspecting_a_request_accepts_its_name_with_or_without_the_flag() {
    use super::args::{InspectedRequestArgs, RequestArgs, RequestTargetArgs};
    use clap::{CommandFactory, FromArgMatches};

    let inspected = |args: &[&str]| -> Option<Option<String>> {
        let mut matches = RequestArgs::command()
            .try_get_matches_from(std::iter::once("request").chain(args.iter().copied()))
            .ok()?;
        while let Some((_, nested)) = matches.remove_subcommand() {
            matches = nested;
        }
        let target: RequestTargetArgs = InspectedRequestArgs::from_arg_matches(&matches)
            .ok()?
            .into();
        Some(target.request)
    };
    for command in [
        &["show"][..],
        &["ci"],
        &["diff"],
        &["checkout"],
        &["discussion", "list"],
    ] {
        let inspected = |rest: &[&str]| inspected(&[command, rest].concat());
        assert_eq!(inspected(&[]), Some(None));
        assert_eq!(inspected(&["r-42"]), Some(Some("r-42".into())));
        assert_eq!(inspected(&["--request", "r-42"]), Some(Some("r-42".into())));
        assert_eq!(inspected(&["r-42", "--request", "r-7"]), None);
    }
}

#[test]
fn a_file_diff_shows_distant_edits_without_the_lines_between_them() {
    let diff_lines = |last_line: usize| {
        let content = |first: &str, last: &str| {
            let between = (2..last_line).map(|line| format!("line {line}\n"));
            let text = format!("{first}\n{}{last}", between.collect::<String>());
            serde_json::json!({"kind": "text", "text": text})
        };
        let diff = serde_json::from_value(serde_json::json!({
            "path": "notes.txt",
            "old_path": null,
            "kind": "Modified",
            "old_mode": null,
            "new_mode": null,
            "old_content": content("first", "last\n"),
            "new_content": content("\u{1b}[2Jfirst", "last"),
        }))
        .unwrap();
        super::diff::file_diff_lines(&diff)
    };

    assert_eq!(
        diff_lines(40),
        [
            "diff --git a/notes.txt b/notes.txt",
            "--- a/notes.txt",
            "+++ b/notes.txt",
            "@@ -1,4 +1,4 @@",
            "-first",
            "+ [2Jfirst",
            " line 2",
            " line 3",
            " line 4",
            "@@ -37,4 +37,4 @@",
            " line 37",
            " line 38",
            " line 39",
            "-last",
            "+last",
            "\\ No newline at end of file",
        ]
    );
    assert_eq!(
        diff_lines(20_001)[3],
        "@@ -1,20001 +1,20001 @@",
        "comparing longer files line by line can take minutes"
    );
}

#[test]
fn file_diff_pages_are_followed_until_the_server_stops_helping() {
    use std::io::Write;
    let page = |path: &str, next: &str| {
        format!(
            r#"{{"files":[{{"path":"{path}","old_path":null,"kind":"Deleted","old_mode":null,"new_mode":null,"old_content":null,"new_content":null}}],"next_after":{next}}}"#
        )
    };
    let fetched = |answers: Vec<Option<(u16, String)>>| {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                requests.push(crate::test_support::read_http_request(&mut stream).unwrap());
                if let Some((status, body)) = answer {
                    write!(
                        stream,
                        "HTTP/1.1 {status} Status\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .unwrap();
                }
            }
            requests
        });
        let client = crate::api::http_client_builder().build().unwrap();
        let diffs = super::inspect::file_diffs_together(
            crate::api::ApiSession::new(&client, &url, crate::api::Bearer::Issued("token")),
            crate::api::RequestTarget {
                owner: "owner",
                repo: "repo",
                request_id: "req_1",
            },
            super::inspect::DiffSource {
                revision: "rev_1",
                commit: None,
            },
            super::args::ComparisonArg::Request,
            3,
        );
        let mut paths = diffs.into_keys().collect::<Vec<_>>();
        paths.sort();
        (paths, server.join().unwrap())
    };

    let (paths, requests) = fetched(vec![
        Some((200, page("a b.md", r#""a b.md""#))),
        Some((200, page("c.md", "null"))),
    ]);
    assert_eq!(paths, ["a b.md", "c.md"]);
    assert!(requests[1].contains("after=a+b.md "), "{}", requests[1]);
    assert!(fetched(vec![Some((404, String::new()))]).0.is_empty());
    let dropped = fetched(vec![Some((200, page("a.md", r#""a.md""#))), None]);
    assert_eq!(dropped.0, ["a.md"]);
    let repeated = Some((200, page("a.md", r#""a.md""#)));
    assert_eq!(fetched(vec![repeated.clone(), repeated]).0, ["a.md"]);
}

#[test]
fn a_cut_file_list_says_so_even_when_an_older_server_calls_it_complete() {
    let note = |mode: &str, inspection: &str, change_count: usize| {
        let head = "a".repeat(40);
        let file = serde_json::json!({
            "path": "a.md", "old_path": null, "kind": "Added", "old_mode": null, "new_mode": null,
            "old_oid": null, "new_oid": null, "label": "public",
            "lines": {"kind": "text", "additions": 1, "deletions": 0},
        });
        let list: scope_api_contract::RequestRevisionListResponse =
            serde_json::from_value(serde_json::json!({
                "comparison": {
                    "revision_id": "rev_1", "mode": mode, "base_oid": head, "head_oid": head,
                    "files": [file], "inspection": inspection,
                },
                "review_revision_id": "rev_1",
                "revisions": [{
                    "base": {"kind": "main", "review_base_oid": head},
                    "base_version": 1, "id": "rev_1", "position": 1, "actor": null,
                    "old_head_oid": null, "new_head_oid": head, "inspection": "Complete",
                    "created_at_unix": 1,
                    "commits": [{
                        "oid": head, "parent_oids": [], "author": null, "authored_at_unix": 1,
                        "message": "change", "change_count": change_count, "files": [],
                        "files_truncated": change_count > 1,
                    }],
                }],
                "has_earlier_revisions": false,
            }))
            .unwrap();
        super::inspect::left_out_files(&list, &list.revisions[0])
    };

    let cut = note("request", "Complete", 3).unwrap();
    assert!(
        cut.contains("1 of 3") && cut.contains("2 are left out"),
        "{cut}"
    );
    assert!(note("push", "Incomplete", 3).is_some());
    assert_eq!(note("push", "Complete", 3), None);
    assert_eq!(note("request", "Complete", 1), None);
}
