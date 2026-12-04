use super::*;
use crate::db::{
    MetadataStore, RepositoryHistoryQuery, TestDatabaseTarget,
    entities::projection_read_model::Model as ReadModel,
};
use scope_domain::{
    account::UserAccount,
    content::SourceBlob,
    content_ref::ContentRef,
    history::{HistoryFeed, history_view},
    projection::{FileChange, LogicalCommit, LogicalCommitOrigin, project_graph},
    repository::{
        RepoLifecycleState, Repository,
        collaboration::{RepositoryMember, RepositoryMemberPermissions},
    },
    views::{ViewDefinition, ViewReaders, ViewZones, ViewsTransition, ZoneId},
    visibility_changes::{VisibilityChange, VisibilityChangeSet},
};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

fn view(id: &str) -> ViewId {
    ViewId::parse(id).unwrap()
}

fn zone(id: &str) -> ZoneId {
    ZoneId::parse(id).unwrap()
}

fn views_with(custom: &[(&str, &[&str])]) -> Views {
    let builtin = Views::builtin();
    let zones = builtin
        .zones()
        .iter()
        .cloned()
        .chain(custom.iter().map(|(id, _)| zone(id)))
        .collect();
    let definitions = builtin
        .iter()
        .cloned()
        .chain(custom.iter().map(|(id, reads)| ViewDefinition {
            id: view(id),
            name: id.to_uppercase(),
            zones: ViewZones::Some(reads.iter().chain([id]).map(|id| zone(id)).collect()),
            readers: ViewReaders::Assigned,
        }))
        .collect();
    Views::new(zones, definitions).unwrap()
}

fn blob(seed: u64) -> SourceBlob {
    SourceBlob {
        content_ref: ContentRef::git_bundle_sha256(format!("bundle-{seed}")),
        sha256: format!("hash-{seed}"),
        git_oid: format!("{seed:040x}"),
        git_file_mode: "100644".into(),
        size_bytes: 10,
    }
}

fn commit(id: &str, files: &[(&str, &str, Option<u64>, u64)]) -> LogicalCommit {
    LogicalCommit {
        occurred_at_unix: Some(1_700_000_000),
        id: id.into(),
        origin: LogicalCommitOrigin::CanonicalPush {
            source_head_oid: format!("{:040x}", files[0].3 + 1_000),
        },
        author_id: "views_owner".into(),
        message: format!("Commit {id}"),
        changes: files
            .iter()
            .map(|(path, label, old, new)| FileChange {
                path: ScopePath::parse(*path).unwrap(),
                old_content: old.map(blob),
                new_content: Some(blob(*new)),
                label: zone(label),
            })
            .collect(),
    }
}

fn views_change(
    id: &str,
    anchor: &str,
    before: Views,
    after: Views,
    changes: Vec<VisibilityChange>,
) -> VisibilityChangeSet {
    VisibilityChangeSet::new(
        id.into(),
        Some(anchor.into()),
        None,
        "views_owner".into(),
        changes,
        Some(ViewsTransition { before, after }),
    )
    .unwrap()
}

fn store_and_repo(member_view: &str) -> (MetadataStore, Repository) {
    let store =
        MetadataStore::connect_fresh_for_tests(&TestDatabaseTarget::required().unwrap()).unwrap();
    let owner = UserAccount {
        id: "views_owner".into(),
        handle: "owner".into(),
        email: "views@example.com".into(),
        email_verified: true,
    };
    let mut repo = Repository::new(&owner, "views", zone("private"), "repoi_views").unwrap();
    repo.record.lifecycle_state = RepoLifecycleState::Ready;
    repo.collaboration.members.push(RepositoryMember {
        repo_id: repo.record.id.clone(),
        user_id: "views_member".into(),
        permissions: RepositoryMemberPermissions {
            can_push: false,
            can_change_file_visibility: false,
            view: view(member_view),
        },
        created_at_unix: 1,
        updated_at_unix: 1,
    });
    (store, repo)
}

fn record(repo: &mut Repository, commits: Vec<LogicalCommit>, sets: Vec<VisibilityChangeSet>) {
    for commit in commits {
        for change in &commit.changes {
            match &change.new_content {
                Some(content) => repo.live_files.insert(change.path.clone(), content.clone()),
                None => repo.live_files.remove(&change.path),
            };
        }
        repo.graph.commits.push(commit);
    }
    for set in sets {
        if let Some(transition) = &set.views {
            repo.repo_config.views = transition.after.clone();
        }
        repo.visibility_change_sets.push(set);
    }
    repo.bump_content_version();
}

async fn fold(store: &MetadataStore, repo: &Repository) {
    fold_live_projection_read_models(
        store.db.as_ref(),
        &repo.record.id,
        repo.record.content_version,
    )
    .await
    .unwrap();
}

async fn read_model(store: &MetadataStore, repo: &Repository, id: &ViewId) -> Option<ReadModel> {
    live_projection_read_model(
        store.db.as_ref(),
        &repo.record.id,
        repo.record.content_version,
        id,
    )
    .await
    .unwrap()
}

async fn stored_views(store: &MetadataStore, repo: &Repository) -> Vec<String> {
    store
        .db
        .query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT DISTINCT audience FROM scope_repository_history_entries WHERE repo_id=$1 \
             UNION SELECT audience FROM scope_projection_read_models WHERE repo_id=$1 ORDER BY 1",
            [repo.record.id.clone().into()],
        ))
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.try_get::<String>("", "audience").unwrap())
        .collect()
}

#[tokio::test]
async fn an_include_change_folds_into_one_boundary_commit_on_top_of_the_resumed_read_models() {
    let (store, mut repo) = store_and_repo("agent");
    let agent_alone = views_with(&[("agent", &[])]);
    let agent_with_public = views_with(&[("agent", &["public"])]);
    record(
        &mut repo,
        vec![
            commit(
                "c0",
                &[
                    ("/README.md", "public", None, 1),
                    ("/src/main.rs", "private", None, 2),
                    ("/secret.md", "private", None, 3),
                ],
            ),
            commit("c1", &[("/README.md", "public", Some(1), 4)]),
        ],
        vec![views_change(
            "vchg_agent",
            "c0",
            Views::builtin(),
            agent_alone.clone(),
            vec![VisibilityChange {
                path: ScopePath::parse("/src/main.rs").unwrap(),
                old_label: zone("private"),
                new_label: zone("agent"),
                current_content: Some(blob(2)),
            }],
        )],
    );
    store
        .repositories()
        .replace_repository_for_tests(repo.clone())
        .await
        .unwrap();
    fold(&store, &repo).await;
    let folded = read_model(&store, &repo, &view("agent")).await.unwrap();

    record(
        &mut repo,
        vec![commit("c2", &[("/docs.md", "public", None, 5)])],
        vec![views_change(
            "vchg_include",
            "c1",
            agent_alone,
            agent_with_public.clone(),
            Vec::new(),
        )],
    );
    store
        .repositories()
        .replace_repository_for_tests(repo.clone())
        .await
        .unwrap();
    store
        .db
        .execute_unprepared("DELETE FROM scope_file_changes WHERE commit_id <> 'c2'")
        .await
        .unwrap();
    fold(&store, &repo).await;

    let agent = read_model(&store, &repo, &view("agent")).await.unwrap();
    assert_eq!(agent.projected_commits, folded.projected_commits + 2);
    for id in [view("private"), view("public"), view("agent")] {
        let projection = project_graph(
            &repo.graph,
            &repo.visibility_change_sets,
            &agent_with_public,
            &id,
        );
        let row = read_model(&store, &repo, &id).await.unwrap();
        assert_eq!(
            row.head_oid,
            scope_git::projection_head_oid(&projection).unwrap(),
            "{id}"
        );
        assert_eq!(row.projected_commits as usize, projection.commits.len());
        assert_eq!(
            serde_json::from_value::<Views>(row.views).unwrap(),
            agent_with_public
        );
        let page = store
            .repositories()
            .repository_history_page(RepositoryHistoryQuery {
                incarnation: &repo.incarnation(),
                change_version: repo.record.change_version,
                view: &id,
                feed: HistoryFeed::All,
                before: None,
                entry_source_id: None,
                search: None,
                limit: 50,
            })
            .await
            .unwrap();
        assert_eq!(
            page.view.entries,
            history_view(
                &repo.graph,
                &repo.visibility_change_sets,
                &agent_with_public,
                &id
            )
            .entries
        );
    }
    let boundaries = project_graph(
        &repo.graph,
        &repo.visibility_change_sets,
        &agent_with_public,
        &view("agent"),
    )
    .commits
    .into_iter()
    .filter(|commit| commit.visibility_change_set_id.as_deref() == Some("vchg_include"))
    .collect::<Vec<_>>();
    assert_eq!(boundaries.len(), 1);
    assert_eq!(
        boundaries[0]
            .changes
            .iter()
            .map(|change| change.path.as_str())
            .collect::<Vec<_>>(),
        ["/README.md"]
    );
    let files = load_live_projection_files_for_view(
        store.db.as_ref(),
        &repo.record.id,
        repo.record.content_version,
        &view("agent"),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<std::collections::BTreeSet<_>>(),
        ["/README.md", "/docs.md", "/src/main.rs"].into()
    );
}

#[tokio::test]
async fn an_open_requests_view_keeps_its_main_through_a_history_rebuild() {
    let (store, mut repo) = store_and_repo("private");
    let docs = view("docs");
    record(
        &mut repo,
        vec![commit(
            "c0",
            &[
                ("/README.md", "public", None, 1),
                ("/redacted.txt", "public", None, 2),
            ],
        )],
        vec![views_change(
            "vchg_docs",
            "c0",
            Views::builtin(),
            views_with(&[("docs", &["public"])]),
            Vec::new(),
        )],
    );
    store
        .repositories()
        .replace_repository_for_tests(repo.clone())
        .await
        .unwrap();
    store
        .repositories()
        .ensure_live_projection_read_models(&repo.incarnation(), &docs)
        .await
        .unwrap();
    let contained_main = read_model(&store, &repo, &docs)
        .await
        .unwrap()
        .head_oid
        .unwrap();
    store
        .requests()
        .start_request(scope_domain::requests::StartRequestInput {
            id: "req_docs".into(),
            repo_id: repo.record.id.clone(),
            name: "docs-change".into(),
            author_user_id: "views_owner".into(),
            title: None,
            author_role: scope_domain::requests::RequestActorRole::Owner,
            author_view: view("private"),
            view: docs.clone(),
            base: scope_domain::requests::RequestBase::Main {
                review_base_oid: contained_main.clone(),
            },
            main_ancestor_oid: contained_main.clone(),
            event_id: "event_docs".into(),
            now_unix: 2,
        })
        .await
        .unwrap();
    repo.graph.commits[0].changes[1].label = zone("private");
    record(
        &mut repo,
        vec![commit("c1", &[("/README.md", "public", Some(1), 3)])],
        Vec::new(),
    );
    store
        .repositories()
        .replace_repository_for_tests(repo.clone())
        .await
        .unwrap();
    let current_main = scope_git::projection_head_oid(&project_graph(
        &repo.graph,
        &repo.visibility_change_sets,
        &repo.initial_views(),
        &docs,
    ))
    .unwrap()
    .unwrap();
    assert_ne!(current_main, contained_main);
    let mains = store
        .requests()
        .request_view_mains(&repo.record.id)
        .await
        .unwrap();
    assert_eq!(
        mains.stack_status(
            &docs,
            &contained_main,
            scope_domain::requests::RequestStackStatus::Main,
            false,
        ),
        scope_domain::requests::RequestStackStatus::NeedsMainUpdate,
    );
}

#[tokio::test]
async fn unassigned_views_build_on_first_read_and_removed_views_lose_their_rows() {
    let (store, mut repo) = store_and_repo("private");
    let with_docs = views_with(&[("docs", &["public"])]);
    record(
        &mut repo,
        vec![commit(
            "c0",
            &[
                ("/README.md", "public", None, 1),
                ("/guide.md", "private", None, 2),
            ],
        )],
        vec![views_change(
            "vchg_docs",
            "c0",
            Views::builtin(),
            with_docs.clone(),
            Vec::new(),
        )],
    );
    store
        .repositories()
        .replace_repository_for_tests(repo.clone())
        .await
        .unwrap();
    fold(&store, &repo).await;
    assert_eq!(stored_views(&store, &repo).await, ["private", "public"]);

    store
        .repositories()
        .ensure_live_projection_read_models(&repo.incarnation(), &view("docs"))
        .await
        .unwrap();
    let docs = read_model(&store, &repo, &view("docs")).await.unwrap();
    assert_eq!(docs.file_count, 1);
    assert_eq!(
        stored_views(&store, &repo).await,
        ["docs", "private", "public"]
    );
    let missing = store
        .repositories()
        .ensure_live_projection_read_models(&repo.incarnation(), &view("absent"))
        .await
        .unwrap_err();
    assert_eq!(missing.message, "repository view not found");

    record(
        &mut repo,
        vec![commit("c1", &[("/guide.md", "private", Some(2), 3)])],
        vec![views_change(
            "vchg_drop_docs",
            "c1",
            with_docs,
            Views::builtin(),
            Vec::new(),
        )],
    );
    store
        .repositories()
        .replace_repository_for_tests(repo.clone())
        .await
        .unwrap();
    fold(&store, &repo).await;
    assert_eq!(stored_views(&store, &repo).await, ["private", "public"]);
    assert!(read_model(&store, &repo, &view("private")).await.is_some());
}

#[tokio::test]
async fn every_view_reads_the_repository_rules_whatever_their_label() {
    let (store, mut repo) = store_and_repo("agent");
    repo.repo_config.views = views_with(&[("agent", &["public"])]);
    record(
        &mut repo,
        vec![commit(
            "c0",
            &[
                ("/.scope/RULES.md", "private", None, 1),
                ("/.scope/config.json", "private", None, 2),
                ("/README.md", "public", None, 3),
                ("/notes.md", "private", None, 4),
            ],
        )],
        Vec::new(),
    );
    store
        .repositories()
        .replace_repository_for_tests(repo.clone())
        .await
        .unwrap();
    fold(&store, &repo).await;
    store
        .repositories()
        .ensure_live_projection_read_models(&repo.incarnation(), &view("agent"))
        .await
        .unwrap();

    for (id, expected) in [
        ("public", &["/.scope/RULES.md", "/README.md"][..]),
        ("agent", &["/.scope/RULES.md", "/README.md"][..]),
        (
            "private",
            &[
                "/.scope/RULES.md",
                "/.scope/config.json",
                "/README.md",
                "/notes.md",
            ][..],
        ),
    ] {
        let files = load_live_projection_files_for_view(
            store.db.as_ref(),
            &repo.record.id,
            repo.record.content_version,
            &view(id),
        )
        .await
        .unwrap()
        .unwrap_or_else(|| panic!("{id} read model should match its rows"));
        assert_eq!(
            files
                .iter()
                .map(|file| file.path.as_str())
                .collect::<std::collections::BTreeSet<_>>(),
            expected.iter().copied().collect(),
            "{id}"
        );
    }
}

type Snapshot = Vec<(String, String)>;

async fn snapshot<C: ConnectionTrait>(conn: &C, repo: &Repository) -> Snapshot {
    let mut rows = Vec::new();
    for (table, query) in [
        (
            "read model",
            "SELECT audience AS key, to_jsonb(m)::text AS value FROM scope_projection_read_models m \
             WHERE repo_id=$1",
        ),
        (
            "tree",
            "SELECT audience || ':' || path AS key, encode(entries, 'hex') AS value \
             FROM scope_projection_trees WHERE repo_id=$1",
        ),
        (
            "file",
            "SELECT path AS key, concat_ws(' ', oid, visibility, git_file_mode) AS value \
             FROM scope_projection_files WHERE repo_id=$1",
        ),
        (
            "history",
            "SELECT audience || ':' || position AS key, source_id || ' ' || payload_hash AS value \
             FROM scope_repository_history_entries WHERE repo_id=$1",
        ),
    ] {
        for row in conn
            .query_all_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                format!("{query} ORDER BY 1"),
                [repo.record.id.clone().into()],
            ))
            .await
            .unwrap()
        {
            rows.push((
                format!("{table} {}", row.try_get::<String>("", "key").unwrap()),
                row.try_get::<String>("", "value").unwrap(),
            ));
        }
    }
    rows
}

async fn projection_file_versions(store: &MetadataStore, repo: &Repository) -> Snapshot {
    store
        .db
        .query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT path, xmin::text AS version FROM scope_projection_files WHERE repo_id=$1 \
             ORDER BY path",
            [repo.record.id.clone().into()],
        ))
        .await
        .unwrap()
        .into_iter()
        .map(|row| {
            (
                row.try_get("", "path").unwrap(),
                row.try_get("", "version").unwrap(),
            )
        })
        .collect()
}

type Edit<'a> = (&'a str, &'a str, Option<(u64, &'a str)>);

fn edit(id: &str, changes: &[Edit<'_>]) -> LogicalCommit {
    LogicalCommit {
        changes: changes
            .iter()
            .map(|(path, label, content)| FileChange {
                path: ScopePath::parse(*path).unwrap(),
                old_content: None,
                new_content: content.map(|(seed, mode)| SourceBlob {
                    git_file_mode: mode.into(),
                    ..blob(seed)
                }),
                label: zone(label),
            })
            .collect(),
        ..commit(id, &[("/unused", "public", None, 0)])
    }
}

fn relabel(
    id: &str,
    anchor: &str,
    path: &str,
    from: &str,
    to: &str,
    seed: u64,
) -> VisibilityChangeSet {
    VisibilityChangeSet::new(
        id.into(),
        Some(anchor.into()),
        None,
        "views_owner".into(),
        vec![VisibilityChange {
            path: ScopePath::parse(path).unwrap(),
            old_label: zone(from),
            new_label: zone(to),
            current_content: Some(blob(seed)),
        }],
        None,
    )
    .unwrap()
}

#[tokio::test]
async fn incremental_folds_store_exactly_what_a_rebuild_from_scratch_stores() {
    let (store, mut repo) = store_and_repo("agent");
    let agent = views_with(&[("agent", &[])]);
    let agent_with_public = views_with(&[("agent", &["public"])]);
    let mut initial = (0..40)
        .map(|index| {
            (
                format!("/src/module-{}/nested/file-{index}.rs", index % 5),
                ["public", "private", "agent"][index % 3],
            )
        })
        .collect::<Vec<_>>();
    initial.push(("/.scope/RULES.md".into(), "private"));
    initial.push(("/docs/old/only.md".into(), "public"));
    initial.push(("/config".into(), "public"));
    let initial = initial
        .iter()
        .enumerate()
        .map(|(seed, (path, label))| (path.as_str(), *label, Some((seed as u64 + 1, "100644"))))
        .collect::<Vec<_>>();
    record(
        &mut repo,
        vec![edit("c0", &initial)],
        vec![views_change(
            "v0",
            "c0",
            Views::builtin(),
            agent.clone(),
            Vec::new(),
        )],
    );
    store
        .repositories()
        .replace_repository_for_tests(repo.clone())
        .await
        .unwrap();

    let steps: Vec<(&str, Vec<LogicalCommit>, Vec<VisibilityChangeSet>)> = vec![
        (
            "add, modify, and symlink",
            vec![edit(
                "c1",
                &[
                    (
                        "/src/module-1/nested/file-1.rs",
                        "public",
                        Some((101, "100644")),
                    ),
                    ("/src/new/deeper/tool.sh", "agent", Some((102, "100755"))),
                    ("/links/current", "public", Some((103, "120000"))),
                ],
            )],
            Vec::new(),
        ),
        (
            "delete and prune empty directories",
            vec![edit(
                "c2",
                &[
                    ("/docs/old/only.md", "public", None),
                    ("/src/new/deeper/tool.sh", "agent", None),
                ],
            )],
            Vec::new(),
        ),
        (
            "file to directory",
            vec![edit(
                "c3",
                &[
                    ("/config", "public", None),
                    ("/config/app.toml", "public", Some((104, "100644"))),
                ],
            )],
            Vec::new(),
        ),
        (
            "relabel a file into a narrower view",
            Vec::new(),
            vec![relabel(
                "r1",
                "c3",
                "/src/module-1/nested/file-1.rs",
                "public",
                "private",
                101,
            )],
        ),
        (
            "include public in a custom view",
            vec![edit(
                "c4",
                &[(
                    "/src/module-2/nested/file-2.rs",
                    "agent",
                    Some((105, "100644")),
                )],
            )],
            vec![views_change(
                "v1",
                "c4",
                agent,
                agent_with_public,
                Vec::new(),
            )],
        ),
    ];
    for (step, commits, sets) in steps {
        let touched = commits
            .iter()
            .flat_map(|commit| &commit.changes)
            .map(|change| change.path.as_str().to_string())
            .chain(
                sets.iter()
                    .flat_map(|set| &set.changes)
                    .map(|change| change.path.as_str().to_string()),
            )
            .collect::<std::collections::BTreeSet<_>>();
        let before = projection_file_versions(&store, &repo).await;
        record(&mut repo, commits, sets);
        store
            .repositories()
            .replace_repository_for_tests(repo.clone())
            .await
            .unwrap();
        let rewritten = projection_file_versions(&store, &repo)
            .await
            .into_iter()
            .filter(|row| !before.contains(row))
            .map(|(path, _)| path)
            .collect::<Vec<_>>();
        assert!(
            rewritten.iter().all(|path| touched.contains(path)),
            "{step} rewrote {rewritten:?}"
        );
        assert_rebuild_matches(&store, &repo, step).await;
    }

    store
        .db
        .execute_unprepared("DELETE FROM scope_projection_trees")
        .await
        .unwrap();
    record(
        &mut repo,
        vec![edit(
            "c5",
            &[("/README.md", "public", Some((106, "100644")))],
        )],
        Vec::new(),
    );
    store
        .repositories()
        .replace_repository_for_tests(repo.clone())
        .await
        .unwrap();
    assert_rebuild_matches(&store, &repo, "missing trees").await;

    let corrupted = store
        .db
        .execute_unprepared(
            "UPDATE scope_projection_trees SET entries = overlay(entries \
             PLACING '\\xffffffffffffffffffffffffffffffffffffffff'::bytea \
             FROM position('\\x524541444d452e6d6400'::bytea IN entries) + 10 FOR 20) \
             WHERE path = '' AND position('\\x524541444d452e6d6400'::bytea IN entries) > 0",
        )
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(corrupted, 3);
    record(
        &mut repo,
        vec![edit(
            "c6",
            &[(
                "/src/module-3/nested/file-3.rs",
                "public",
                Some((107, "100644")),
            )],
        )],
        Vec::new(),
    );
    store
        .repositories()
        .replace_repository_for_tests(repo.clone())
        .await
        .unwrap();
    assert_rebuild_matches(&store, &repo, "corrupt root tree").await;
}

async fn assert_rebuild_matches(store: &MetadataStore, repo: &Repository, step: &str) {
    use sea_orm::TransactionTrait;
    let incremental = snapshot(store.db.as_ref(), repo).await;
    assert!(
        incremental
            .iter()
            .filter(|(key, _)| key.starts_with("tree "))
            .count()
            > 3,
        "{step}"
    );
    let tx = store.db.begin().await.unwrap();
    reset_live_projection_read_models(&tx, &repo.record.id)
        .await
        .unwrap();
    fold_live_projection_read_models(&tx, &repo.record.id, repo.record.content_version)
        .await
        .unwrap();
    let rebuilt = snapshot(&tx, repo).await;
    tx.rollback().await.unwrap();
    assert_eq!(incremental, rebuilt, "{step}");
    for id in [
        ViewId::parse("private").unwrap(),
        ViewId::parse("public").unwrap(),
        view("agent"),
    ] {
        let row = read_model(store, repo, &id).await.unwrap();
        assert_eq!(
            row.head_oid,
            scope_git::projection_head_oid(&project_graph(
                &repo.graph,
                &repo.visibility_change_sets,
                repo.repo_config.views(),
                &id,
            ))
            .unwrap(),
            "{step} {id}"
        );
    }
}
