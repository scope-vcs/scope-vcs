use super::*;
use crate::db::{
    MetadataStore, TestDatabaseTarget, entities::projection_read_model::Model as ReadModel,
};
use scope_domain::{
    account::UserAccount,
    content::SourceBlob,
    content_ref::ContentRef,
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
            crate::db::projection_read_models::identity::projection_head_oid(&project_graph(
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
