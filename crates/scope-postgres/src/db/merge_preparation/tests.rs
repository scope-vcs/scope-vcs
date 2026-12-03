use super::*;
use crate::db::{
    MetadataStore, requests::tests::postgres_store, test_support::read_budget::round_trips,
};
use scope_domain::{
    content::DEFAULT_GIT_FILE_MODE,
    content_ref::ContentRef,
    repository::{
        Repository,
        git::{GitHead, GitPoolPack, GitPoolPackOwner, GitPoolPackStorage},
    },
    reviewed_updates::content::{
        ReviewedContentChange, ReviewedUpdateInput, apply_reviewed_update_to_repo,
    },
};
use sea_orm::{EntityTrait, TransactionTrait};

const FILES: usize = 120;
const COMMITS: u64 = 24;

fn blob(label: &str) -> SourceBlob {
    SourceBlob {
        content_ref: ContentRef::git_bundle_sha256(format!("sha256-{label}")),
        sha256: format!("sha256-{label}"),
        git_oid: scope_domain::content_ref::git_blob_oid(label.as_bytes()),
        git_file_mode: DEFAULT_GIT_FILE_MODE.to_string(),
        size_bytes: 1,
    }
}

fn file(index: usize) -> ScopePath {
    ScopePath::parse(format!(
        "/src/area-{}/module-{}/file-{index}.rs",
        index % 4,
        index % 12
    ))
    .unwrap()
}

fn update(
    repo: &Repository,
    sequence: u64,
    changes: Vec<(ScopePath, &str)>,
) -> ReviewedUpdateInput {
    let head = format!("{sequence:040x}");
    ReviewedUpdateInput {
        occurred_at_unix: None,
        branch: "refs/heads/main".to_string(),
        author_id: "user_owner".to_string(),
        message: format!("update {sequence}"),
        git_head: GitHead::new(head.clone(), sequence, repo.record.change_version + 1),
        main_pack: GitPoolPack {
            id: format!("main-pack-{sequence}"),
            owner: GitPoolPackOwner::Main {
                first_sequence: sequence,
                last_sequence: sequence,
            },
            head_oid: head,
            prerequisites: (sequence > 1)
                .then(|| format!("{:040x}", sequence - 1))
                .into_iter()
                .collect(),
            storage: GitPoolPackStorage::Inline {
                sealed: sequence.to_be_bytes().to_vec(),
            },
        },
        changes: changes
            .into_iter()
            .map(|(path, label)| ReviewedContentChange {
                path,
                content: Some(blob(label)),
            })
            .collect(),
        previous_config: Some(repo.repo_config.clone()),
        config: repo.repo_config.clone(),
        open_requests_by_view: Default::default(),
    }
}

async fn seeded() -> (MetadataStore, Repository) {
    let store = postgres_store();
    let mut repo = store
        .repositories()
        .repository_for_tests("owner/repo")
        .await
        .unwrap()
        .unwrap();
    let seed = update(
        &repo,
        1,
        (0..FILES)
            .map(|index| (file(index), "seed"))
            .chain([(ScopePath::parse("/.scope/RULES.md").unwrap(), "rules")])
            .collect(),
    );
    apply_reviewed_update_to_repo(&mut repo, seed).unwrap();
    for sequence in 2..=COMMITS {
        let index = usize::try_from(sequence).unwrap();
        let label = format!("edit-{sequence}");
        let edit = update(
            &repo,
            sequence,
            vec![
                (file(index), label.as_str()),
                (file(index + 40), label.as_str()),
                (file(index + 80), label.as_str()),
            ],
        );
        apply_reviewed_update_to_repo(&mut repo, edit).unwrap();
    }
    store
        .repositories()
        .replace_repository_for_tests(repo.clone())
        .await
        .unwrap();
    (store, repo)
}

async fn rows_read<C: ConnectionTrait>(conn: &C) -> BTreeMap<String, i64> {
    conn.query_all_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT relname::text AS name, coalesce(seq_tup_read, 0) + coalesce(idx_tup_fetch, 0) AS rows \
         FROM pg_stat_xact_user_tables WHERE relname LIKE 'scope_%'",
    ))
    .await
    .unwrap()
    .into_iter()
    .map(|row| {
        (
            row.try_get("", "name").unwrap(),
            row.try_get("", "rows").unwrap(),
        )
    })
    .filter(|(_, rows): &(String, i64)| *rows > 0)
    .collect()
}

async fn rows_read_by<F, Fut>(store: &MetadataStore, read: F) -> BTreeMap<String, i64>
where
    F: FnOnce(sea_orm::DatabaseTransaction) -> Fut,
    Fut: Future<Output = sea_orm::DatabaseTransaction>,
{
    let tx = store.db.begin().await.unwrap();
    tx.execute_unprepared("SET LOCAL enable_seqscan = off")
        .await
        .unwrap();
    let baseline = rows_read(&tx).await;
    let tx = read(tx).await;
    let read = rows_read(&tx)
        .await
        .into_iter()
        .map(|(table, rows)| {
            let before = baseline.get(&table).copied().unwrap_or(0);
            (table, rows - before)
        })
        .filter(|(_, rows)| *rows > 0)
        .collect();
    tx.rollback().await.unwrap();
    read
}

fn rows(read: &BTreeMap<String, i64>, table: &str) -> i64 {
    read.get(table).copied().unwrap_or(0)
}

#[tokio::test]
async fn merge_preparation_reads_only_the_rows_along_the_merged_paths() {
    let (store, repo) = seeded().await;
    let incarnation = repo.incarnation();
    let views = repo.repo_config.views().clone();
    let touched = vec![
        file(3),
        file(77),
        ScopePath::parse("/src/area-1/module-1/new.rs").unwrap(),
    ];
    let directories = scope_git::projection_tree_ancestors(&touched).unwrap();
    let audiences = [views.full().clone(), views.anyone().unwrap().clone()];

    let full_history = rows_read_by(&store, |tx| async {
        let row = entities::repository::Entity::find_by_id("owner/repo")
            .one(&tx)
            .await
            .unwrap()
            .unwrap();
        crate::db::repository_from_model(&tx, row).await.unwrap();
        tx
    })
    .await;
    assert!(rows(&full_history, "scope_logical_commits") >= i64::try_from(COMMITS).unwrap());
    assert!(rows(&full_history, "scope_live_files") > i64::try_from(FILES).unwrap());

    let targeted = rows_read_by(&store, |tx| async {
        let main = merge_main_tx(&tx, "owner/repo").await.unwrap().unwrap();
        assert_eq!(main.version().content_version, repo.record.content_version);
        let live = merge_live_files_tx(&tx, &incarnation, &touched)
            .await
            .unwrap();
        assert_eq!(live.main, main.version());
        assert_eq!(live.files.len(), 2);
        for view in &audiences {
            let projection = merge_projection_tx(&tx, &incarnation, view, &directories)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(projection.main, main.version());
            assert!(projection.head_oid.is_some());
            assert!(projection.trees.len() <= directories.len());
        }
        tx
    })
    .await;
    for history in [
        "scope_logical_commits",
        "scope_file_changes",
        "scope_visibility_change_sets",
        "scope_visibility_changes",
        "scope_projection_files",
    ] {
        assert_eq!(rows(&targeted, history), 0, "{history}: {targeted:?}");
    }
    assert!(
        rows(&targeted, "scope_live_files") <= i64::try_from(touched.len()).unwrap(),
        "{targeted:?}"
    );
    assert!(
        rows(&targeted, "scope_projection_trees")
            <= i64::try_from(directories.len() * audiences.len()).unwrap(),
        "{targeted:?}"
    );
    let rows_total = |read: &BTreeMap<String, i64>| read.values().sum::<i64>();
    tracing::info!(
        before = ?full_history,
        after = ?targeted,
        before_rows = rows_total(&full_history),
        after_rows = rows_total(&targeted),
        "merge preparation rows read"
    );
    println!(
        "merge preparation rows read: before {} {full_history:?}; after {} {targeted:?}",
        rows_total(&full_history),
        rows_total(&targeted)
    );

    let repositories = store.repositories();
    let (before, _) = round_trips(repositories.repository("owner", "repo")).await;
    let (main_trips, main) = round_trips(repositories.merge_main("owner", "repo")).await;
    let main = main.unwrap().unwrap();
    let (live_trips, _) = round_trips(repositories.merge_live_files(&incarnation, &touched)).await;
    let (projection_trips, projection) =
        round_trips(repositories.merge_projection(&incarnation, &audiences[1], &directories)).await;
    assert!(!projection.unwrap().unwrap().trees.is_empty());
    println!(
        "merge preparation round trips: before {before}; after main {main_trips}, live files {live_trips}, projection {projection_trips}"
    );
    assert_eq!((main_trips, live_trips, projection_trips), (1, 1, 1));
    assert!(before > main_trips + live_trips + 2 * projection_trips);
    assert_eq!(main.known_paths(), 0);
}

#[tokio::test]
async fn merge_reads_report_the_persisted_version_they_saw() {
    let (store, repo) = seeded().await;
    let incarnation = repo.incarnation();
    let recreated = RepositoryIncarnation::new("owner/repo", "other").unwrap();
    let error = store
        .repositories()
        .merge_live_files(&recreated, &[file(1)])
        .await
        .unwrap_err();
    assert_eq!(error.kind, crate::error::PostgresErrorKind::Conflict);
    let stale = store.db.begin().await.unwrap();
    stale
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE scope_projection_read_models SET repo_version = repo_version - 1 WHERE repo_id = $1",
            [Value::from("owner/repo")],
        ))
        .await
        .unwrap();
    stale.commit().await.unwrap();
    assert!(
        store
            .repositories()
            .merge_projection(
                &incarnation,
                repo.repo_config.views().full(),
                &BTreeSet::from([String::new()])
            )
            .await
            .unwrap()
            .is_none()
    );
    let live = store
        .repositories()
        .merge_live_files(&incarnation, &[file(1)])
        .await
        .unwrap();
    assert_eq!(
        live.main,
        MainVersion {
            content_version: repo.record.content_version,
            head_oid: Some(format!("{COMMITS:040x}")),
        }
    );
}

#[tokio::test]
async fn merge_reads_bind_more_paths_than_postgres_parameters() {
    let (store, repo) = seeded().await;
    let incarnation = repo.incarnation();
    let view = repo.repo_config.views().full();
    let paths = (0..70_000)
        .map(|index| ScopePath::parse(format!("/unmerged/dir-{index}/file.rs")).unwrap())
        .chain([file(3)])
        .collect::<Vec<_>>();
    let directories = scope_git::projection_tree_ancestors(&paths).unwrap();
    assert!(directories.len() > usize::from(u16::MAX));

    let live = store
        .repositories()
        .merge_live_files(&incarnation, &paths)
        .await
        .unwrap();
    assert_eq!(live.files.keys().collect::<Vec<_>>(), [&file(3)]);
    let projection = store
        .repositories()
        .merge_projection(&incarnation, view, &directories)
        .await
        .unwrap()
        .unwrap();
    let mut loaded = projection
        .trees
        .iter()
        .map(|tree| tree.path.as_str())
        .collect::<Vec<_>>();
    loaded.sort_unstable();
    assert_eq!(loaded, ["", "src", "src/area-3", "src/area-3/module-3"]);
}
