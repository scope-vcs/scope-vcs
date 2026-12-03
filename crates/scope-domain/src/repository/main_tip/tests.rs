use super::*;
use crate::{
    account::UserAccount,
    content::DEFAULT_GIT_FILE_MODE,
    content_ref::ContentRef,
    projection::project_graph,
    repo_config::RepoConfigFileRule,
    repository::{
        Repository,
        git::{GitPoolPack, GitPoolPackOwner, GitPoolPackStorage},
    },
    reviewed_updates::content::{
        ReviewedContentChange, apply_request_merge_to_repo, apply_reviewed_update_to_repo,
    },
    views::ZoneId,
};

fn blob(label: &str) -> SourceBlob {
    SourceBlob {
        content_ref: ContentRef::blob_sha256(label),
        sha256: format!("sha256-{label}"),
        git_oid: crate::content_ref::git_blob_oid(label.as_bytes()),
        git_file_mode: DEFAULT_GIT_FILE_MODE.to_string(),
        size_bytes: label.len() as u64,
    }
}

fn path(value: &str) -> ScopePath {
    ScopePath::parse(value).unwrap()
}

fn head_oid(sequence: u64) -> String {
    format!("{sequence:040x}")
}

fn update(
    config: &RepoConfig,
    sequence: u64,
    change_version: u64,
    changes: &[(&str, Option<&str>)],
) -> ReviewedUpdateInput {
    let head = head_oid(sequence);
    ReviewedUpdateInput {
        occurred_at_unix: None,
        branch: "refs/heads/main".to_string(),
        author_id: "owner-id".to_string(),
        message: format!("update {sequence}"),
        git_head: GitHead::new(head.clone(), sequence, change_version + 1),
        main_pack: GitPoolPack {
            id: format!("pack-{sequence}"),
            owner: GitPoolPackOwner::Main {
                first_sequence: sequence,
                last_sequence: sequence,
            },
            head_oid: head,
            prerequisites: (sequence > 1)
                .then(|| head_oid(sequence - 1))
                .into_iter()
                .collect(),
            storage: GitPoolPackStorage::Inline {
                sealed: vec![u8::try_from(sequence).unwrap()],
            },
        },
        changes: changes
            .iter()
            .map(|(changed, content)| ReviewedContentChange {
                path: path(changed),
                content: content.map(blob),
            })
            .collect(),
        previous_config: Some(config.clone()),
        config: config.clone(),
        open_requests_by_view: BTreeMap::new(),
    }
}

fn origin(sequence: u64) -> RequestMergeOrigin {
    RequestMergeOrigin::Canonical {
        request_id: format!("req_{sequence}"),
        request_head_oid: format!("{:040x}", sequence + 100),
    }
}

fn seeded() -> Repository {
    let owner = UserAccount {
        id: "owner-id".to_string(),
        handle: "owner".to_string(),
        email: "owner@example.com".to_string(),
        email_verified: true,
    };
    let mut repo =
        Repository::new(&owner, "repo", ZoneId::parse("private").unwrap(), "inc").unwrap();
    repo.repo_config.files.rules = vec![RepoConfigFileRule {
        path: "/docs/**".to_string(),
        zone: ZoneId::parse("public").unwrap(),
    }];
    let config = repo.repo_config.clone();
    let mut seed = update(
        &config,
        1,
        repo.record.change_version,
        &[
            ("/docs/a.md", Some("a")),
            ("/docs/b.md", Some("b")),
            ("/src/c.rs", Some("c")),
            ("/src/d.rs", Some("d")),
        ],
    );
    seed.previous_config = None;
    apply_reviewed_update_to_repo(&mut repo, seed).unwrap();
    repo
}

fn tip_of(repo: &Repository) -> MainTip {
    let (policy, _) = repo
        .policy
        .clone()
        .split_rules(|candidate| repo.live_files.contains_key(candidate));
    MainTip::open(
        repo.record.clone(),
        repo.repo_config.clone(),
        policy,
        repo.git_head.clone(),
    )
}

fn learn_from(tip: &mut MainTip, repo: &Repository, at: &MainVersion, paths: &[ScopePath]) {
    let (_, rules) = repo
        .policy
        .clone()
        .split_rules(|candidate| paths.contains(candidate));
    let files = paths
        .iter()
        .filter_map(|candidate| {
            repo.live_files
                .get(candidate)
                .map(|content| (candidate.clone(), content.clone()))
        })
        .collect();
    tip.learn(at, paths, files, rules).unwrap();
}

const FIRST: &[(&str, Option<&str>)] = &[
    ("/docs/a.md", Some("a2")),
    ("/docs/new.md", Some("new")),
    ("/src/c.rs", None),
];
const SECOND: &[(&str, Option<&str>)] = &[("/docs/a.md", Some("a3")), ("/src/d.rs", Some("d2"))];

fn merged_twice() -> (Repository, Repository, MainTip) {
    let base = seeded();
    let mut full = base.clone();
    let mut tip = tip_of(&base);
    for (sequence, changes) in [(2, FIRST), (3, SECOND)] {
        let paths = changes
            .iter()
            .map(|(changed, _)| path(changed))
            .collect::<Vec<_>>();
        let at = tip.version();
        let unknown = tip.unknown_paths(&paths);
        learn_from(&mut tip, &full, &at, &unknown);
        let config = full.repo_config.clone();
        let full_update = update(&config, sequence, full.record.change_version, changes);
        apply_request_merge_to_repo(&mut full, full_update, origin(sequence)).unwrap();
        tip.accept_request_merge(
            update(&config, sequence, tip.record.change_version, changes),
            origin(sequence),
        )
        .unwrap();
    }
    (base, full, tip)
}

#[test]
fn merges_on_the_main_tip_match_merges_on_the_full_repository() {
    let (base, full, tip) = merged_twice();
    assert_eq!(tip.record, full.record);
    assert_eq!(tip.git_head, full.git_head);
    let appended = tip
        .appended
        .iter()
        .map(|appended| appended.commit.clone())
        .collect::<Vec<_>>();
    assert_eq!(appended, full.graph.commits[base.graph.commits.len()..]);
    for (known, content) in &tip.known {
        assert_eq!(content.as_ref(), full.live_files.get(known), "{known}");
        assert_eq!(
            tip.policy.label(known, full.repo_config.views()),
            full.policy.label(known, full.repo_config.views()),
            "{known}"
        );
    }
    assert_eq!(tip.known_paths(), 4);
}

#[test]
fn learning_fences_the_persisted_version_and_keeps_in_flight_paths() {
    let (base, _, mut tip) = merged_twice();
    let first = tip.appended[0].version.clone();
    let stale_a = (path("/docs/a.md"), blob("stale"));
    let stale_rule = LabelRule {
        path: path("/docs/a.md"),
        zone: ZoneId::parse("private").unwrap(),
    };
    let moved = MainVersion {
        content_version: first.content_version,
        head_oid: Some(head_oid(9)),
    };
    assert_eq!(
        tip.learn(&moved, &[path("/docs/b.md")], BTreeMap::new(), Vec::new()),
        Err(MainMoved)
    );
    tip.learn(
        &first,
        &[path("/docs/a.md"), path("/docs/b.md")],
        BTreeMap::from([stale_a, (path("/docs/b.md"), blob("b"))]),
        vec![stale_rule],
    )
    .unwrap();
    assert_eq!(tip.known[&path("/docs/a.md")], Some(blob("a3")));
    assert_eq!(tip.known[&path("/docs/b.md")], Some(blob("b")));
    assert_eq!(
        tip.policy
            .label(&path("/docs/a.md"), base.repo_config.views()),
        ZoneId::parse("public").unwrap()
    );
}

#[test]
fn a_merge_on_an_unloaded_path_is_refused() {
    let base = seeded();
    let mut tip = tip_of(&base);
    let config = base.repo_config;
    assert!(matches!(
        tip.accept_request_merge(
            update(&config, 2, tip.record.change_version, FIRST),
            origin(2)
        ),
        Err(ReviewedUpdateError::Conflict(_))
    ));
}

#[test]
fn the_full_graph_overlays_only_the_commits_persisted_history_lacks() {
    let (base, full, tip) = merged_twice();
    let opened = tip.opened.clone();
    let first = tip.appended[0].version.clone();
    assert_eq!(
        tip.graph_after(base.graph.clone(), &opened).unwrap(),
        full.graph
    );
    let mut landed_first = base.graph.clone();
    landed_first.commits.push(tip.appended[0].commit.clone());
    assert_eq!(tip.graph_after(landed_first, &first).unwrap(), full.graph);
    assert_eq!(tip.graph_after(base.graph.clone(), &first), Err(MainMoved));
    assert_eq!(
        tip.graph_after(
            base.graph,
            &MainVersion {
                content_version: 99,
                head_oid: None
            }
        ),
        Err(MainMoved)
    );
}

#[test]
fn projecting_after_a_cursor_continues_the_full_projection() {
    let (base, full, tip) = merged_twice();
    let views = full.repo_config.views().clone();
    let mut middle = base.graph.clone();
    middle.commits.push(tip.appended[0].commit.clone());
    let public = ViewId::parse("public").unwrap();
    for (view, rest_paths) in [
        (views.full().clone(), vec!["/docs/a.md", "/src/d.rs"]),
        (public, vec!["/docs/a.md"]),
    ] {
        let whole = project_graph(&full.graph, &[], &views, &view);
        for (graph, folded) in [(&base.graph, 0), (&middle, 1)] {
            let before = project_graph(graph, &[], &views, &view);
            let cursor = ProjectionCursor::start(views.clone()).advanced(&before, graph, &[]);
            let delta = tip.project_after(&cursor, folded, &view);
            let mut continued = before.commits;
            continued.extend(delta.projection.commits.clone());
            assert_eq!(continued, whole.commits, "{view} after {folded}");
            assert_eq!(
                delta.cursor,
                ProjectionCursor::start(views.clone()).advanced(&whole, &full.graph, &[]),
                "{view} after {folded}"
            );
            if folded == 1 {
                assert_eq!(
                    delta.paths,
                    rest_paths.iter().map(|value| path(value)).collect(),
                    "{view}"
                );
            }
        }
    }
}

#[test]
fn a_persisted_version_fences_reads_to_the_main_line_a_tip_covers() {
    let (_, _, tip) = merged_twice();
    let opened = tip.opened.clone();
    let first = tip.appended[0].version.clone();
    let second = tip.appended[1].version.clone();
    let elsewhere = MainVersion {
        content_version: first.content_version,
        head_oid: Some(head_oid(9)),
    };
    for (version, from, to, lies_between) in [
        (&opened, &opened, &opened, true),
        (&first, &opened, &first, true),
        (&first, &opened, &second, true),
        (&opened, &first, &second, false),
        (&second, &opened, &first, false),
        (&elsewhere, &opened, &second, false),
        (&first, &elsewhere, &second, false),
    ] {
        assert_eq!(
            tip.lies_between(version, from, to),
            lies_between,
            "{version:?} between {from:?} and {to:?}"
        );
    }
}
