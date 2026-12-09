use super::{ViewId, discussion::collect_discussions, new_client_mutation_id, start_view};
use crate::{api::RepositoryActor, git_repo::GitRepo, test_support::TempDir};
use scope_domain::views::Views;

fn discussion_page(
    discussions: &[(&str, &str)],
    next_cursor: Option<&str>,
) -> crate::api::RequestDiscussionPageResponse {
    let discussions = discussions
        .iter()
        .map(|(id, status)| {
            serde_json::json!({
                "id": id, "request_id": "req_one", "client_discussion_id": id,
                "opened_position": 1, "last_activity_position": 1, "author": null,
                "body_markdown": "body", "anchor": null, "status": status,
                "reply_count": 0, "read_through_position": 0, "unread_count": 0,
                "latest_replies": [], "created_at_unix": 1, "resolved_at_unix": null,
                "resolved_by": null
            })
        })
        .collect::<Vec<_>>();
    serde_json::from_value(serde_json::json!({
        "discussions": discussions, "next_cursor": next_cursor, "snapshot_version": 1
    }))
    .unwrap()
}

fn paged_discussions(open_only: bool) -> (Vec<String>, Vec<Option<String>>) {
    let mut pages = vec![
        discussion_page(&[("dsc_a", "Open"), ("dsc_b", "Resolved")], Some("page-2")),
        discussion_page(&[("dsc_c", "Resolved")], Some("page-3")),
        discussion_page(&[("dsc_d", "Open")], None),
    ]
    .into_iter();
    let mut cursors = Vec::new();
    let discussions = collect_discussions(open_only, |cursor| {
        cursors.push(cursor.map(str::to_owned));
        Ok(pages.next().unwrap())
    })
    .unwrap();
    (discussions.into_iter().map(|d| d.id).collect(), cursors)
}

#[test]
fn discussion_listing_follows_every_cursor_until_the_last_page() {
    let (ids, cursors) = paged_discussions(false);

    assert_eq!(ids, ["dsc_a", "dsc_b", "dsc_c", "dsc_d"]);
    assert_eq!(
        cursors,
        [None, Some("page-2".to_string()), Some("page-3".to_string())]
    );
}

#[test]
fn open_discussion_listing_drops_resolved_ones_on_every_page() {
    let (ids, cursors) = paged_discussions(true);

    assert_eq!(ids, ["dsc_a", "dsc_d"]);
    assert_eq!(cursors.len(), 3);
}

#[test]
fn client_mutation_ids_are_unique_across_kinds() {
    let mut ids = std::collections::HashSet::new();
    for kind in ["discussion", "reply", "discussion", "reply"] {
        assert!(ids.insert(new_client_mutation_id(kind).unwrap()));
    }
}

#[test]
fn a_new_request_takes_the_current_branch_only_when_it_holds_scope_main() {
    let dir = TempDir::git_repo("request-current-branch", "main");
    dir.run_git(["config", "user.email", "scope@example.test"]);
    dir.run_git(["config", "user.name", "Scope Test"]);
    dir.run_git(["commit", "--allow-empty", "-m", "base"]);
    let old_main = git_oid(&dir);
    dir.run_git(["switch", "-c", "docs/rules"]);
    dir.run_git(["commit", "--allow-empty", "-m", "work"]);
    dir.run_git(["switch", "main"]);
    dir.run_git(["commit", "--allow-empty", "-m", "main moved"]);
    let new_main = git_oid(&dir);
    let repo = GitRepo {
        root: dir.path().to_path_buf(),
    };
    let refusal = |base: &str| {
        let error = super::local::adoptable_current_branch(&repo, base, "scope/main").unwrap_err();
        assert_eq!(crate::error::exit_code(&error), 2);
        error.to_string()
    };

    assert!(refusal(&new_main).contains("main cannot become a request branch"));
    dir.run_git(["switch", "docs/rules"]);
    let stale = refusal(&new_main);
    assert!(stale.contains("does not contain the selected base"));
    assert!(stale.contains("`git rebase scope/main`, then retry"));
    assert_eq!(
        super::local::adoptable_current_branch(&repo, &old_main, "scope/main").unwrap(),
        "docs/rules"
    );
    dir.run_git(["config", "branch.docs/rules.scopeRequestId", "req_taken"]);
    assert!(refusal(&old_main).contains("already belongs to request req_taken"));
}

fn git_oid(dir: &TempDir) -> String {
    String::from_utf8(dir.run_git(["rev-parse", "HEAD"]).stdout)
        .unwrap()
        .trim()
        .to_string()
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

fn requested(view: &str) -> ViewId {
    ViewId::parse(view).unwrap()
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
fn requests_start_in_any_view_their_author_can_read() {
    let views = agent_views();
    let agent_member = access(RepositoryActor::Member, "agent");
    let owner = access(RepositoryActor::Owner, "private");
    for (author, view) in [
        (&agent_member, "public"),
        (&owner, "agent"),
        (&owner, "public"),
    ] {
        assert_eq!(
            start_view(author, &views, Some(requested(view))).unwrap(),
            ViewId::parse(view).unwrap()
        );
    }

    let refusal = |author, view| {
        let error = start_view(author, &views, Some(requested(view))).unwrap_err();
        assert_eq!(crate::error::exit_code(&error), 2);
        error.to_string()
    };
    assert!(
        refusal(&agent_member, "private")
            .contains("requests in the Private view need an author who can read it")
    );
    assert!(refusal(&owner, "ops").contains("this repository has no ops view"));
    assert!(
        refusal(&access(RepositoryActor::Public, "public"), "agent")
            .contains("public contributors can only create requests in the Public view")
    );
}

#[test]
fn discussion_start_anchors_whole_request_line_ranges() {
    use super::{RequestDiscussionStartArgs, discussion_start_anchor};
    use clap::Parser;
    let parse = |args: &[&str]| {
        RequestDiscussionStartArgs::try_parse_from(
            ["start", "--body", "Looks off"].iter().chain(args),
        )
    };

    let anchor = discussion_start_anchor(
        &parse(&["--revision", "rev_1", "--path", "src/lib.rs", "--line", "9"]).unwrap(),
    )
    .unwrap();
    assert_eq!(anchor.commit_oid, None);
    assert_eq!(anchor.path.as_deref(), Some("src/lib.rs"));
    assert_eq!(
        anchor.lines,
        Some(crate::api::RequestDiscussionLineRange {
            side: scope_api_contract::RequestDiffSide::New,
            start_line: 9,
            end_line: 9,
        })
    );

    let range = discussion_start_anchor(
        &parse(&[
            "--revision",
            "rev_1",
            "--path",
            "src/lib.rs",
            "--side",
            "old",
            "--start-line",
            "7",
            "--line",
            "9",
        ])
        .unwrap(),
    )
    .unwrap()
    .lines
    .unwrap();
    assert_eq!(
        (range.side, range.start_line, range.end_line),
        (scope_api_contract::RequestDiffSide::Old, 7, 9)
    );

    for invalid in [
        &["--revision", "rev_1", "--line", "9"][..],
        &["--revision", "rev_1", "--path", "a", "--line", "0"],
        &["--revision", "rev_1", "--path", "a", "--start-line", "2"],
    ] {
        assert!(parse(invalid).is_err(), "{invalid:?}");
    }
}

#[test]
fn close_names_a_request_only_with_the_reason_its_flag_belongs_to() {
    use super::{args::RequestCloseArgs, args::RequestStartArgs, close_query};
    use crate::api::RequestCloseReason::{Completed, Duplicate, NotPlanned};
    use clap::Parser;
    let query = |args: &[&str]| {
        let args = RequestCloseArgs::try_parse_from(["close"].iter().chain(args))
            .map_err(|error| error.to_string())?;
        close_query(args.reason, args.duplicate_of, args.fixed_by)
            .map(|query| (query.reason, query.named_request))
            .map_err(|error| error.to_string())
    };
    for (args, expected) in [
        (
            vec!["--reason", "duplicate", "--duplicate-of", "gh-7"],
            (Some(Duplicate), Some("gh-7".to_string())),
        ),
        (
            vec!["--reason", "completed", "--fixed-by", "req_fix"],
            (Some(Completed), Some("req_fix".to_string())),
        ),
        (vec!["--reason", "completed"], (Some(Completed), None)),
        (vec!["--reason", "not-planned"], (Some(NotPlanned), None)),
        (vec![], (None, None)),
    ] {
        assert_eq!(query(&args).unwrap(), expected, "{args:?}");
    }
    for args in [
        vec!["--reason", "completed", "--duplicate-of", "gh-7"],
        vec!["--reason", "duplicate", "--fixed-by", "req_fix"],
        vec!["--reason", "not-planned", "--fixed-by", "req_fix"],
        vec!["--duplicate-of", "gh-7"],
        vec![
            "--reason",
            "duplicate",
            "--duplicate-of",
            "gh-7",
            "--fixed-by",
            "req_fix",
        ],
    ] {
        assert!(query(&args).is_err(), "{args:?}");
    }

    let start =
        |args: &[&str]| RequestStartArgs::try_parse_from(["start", "fix"].iter().chain(args));
    assert_eq!(
        start(&["--resolves", "gh-7", "--resolves", "req_other"])
            .ok()
            .map(|args| args.resolves),
        Some(vec!["gh-7".to_string(), "req_other".to_string()])
    );
    assert!(start(&["--resolves", "gh-7", "--for", "gh-7"]).is_err());
}
