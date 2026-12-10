use super::*;

const IDENTITY_SEQUENCE: &str = "scope_github_workflow_job_reads_read_id_seq";

const RETIRED_TABLES: [&str; 6] = [
    "scope_git_heads",
    "scope_git_segment_uploads",
    "scope_live_files",
    "scope_object_references",
    "scope_orphan_object_jobs",
    "scope_repo_storage_cleanup_jobs",
];

pub(super) async fn baseline_database(db: &DatabaseConnection) {
    migrations::Migrator::up(db, Some(1)).await.unwrap();
    db.execute_unprepared(&format!(
        "INSERT INTO scope_users (id, handle, email, email_verified)
         VALUES ('retained-user', 'retained', 'retained@scope.test', TRUE);
         INSERT INTO scope_auth_identities (provider, subject, user_id)
         VALUES ('clerk', 'retained-subject', 'retained-user');
         INSERT INTO scope_repositories (
             id, owner_handle, name, owner_user_id, publication_state,
             change_version, content_version, repo_config, policy, incarnation_id
         ) VALUES (
             'retained-repo', 'retained', 'repo', 'retained-user', 'Ready',
             7, 7, '{{}}'::jsonb, '{{}}'::jsonb, 'retained-incarnation'
         );
         SELECT setval('{IDENTITY_SEQUENCE}', 41, TRUE);"
    ))
    .await
    .unwrap();
}

pub(super) async fn sequence_state(db: &DatabaseConnection) -> (i64, bool) {
    let row = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!("SELECT last_value, is_called FROM {IDENTITY_SEQUENCE}"),
        ))
        .await
        .unwrap()
        .unwrap();
    (
        row.try_get("", "last_value").unwrap(),
        row.try_get("", "is_called").unwrap(),
    )
}

#[tokio::test]
async fn the_baseline_installs_only_the_pure_native_schema() {
    let (_target, db, _lease) = isolated_database().await;
    baseline_database(&db).await;

    for table in RETIRED_TABLES {
        assert!(!relation_exists(&db, table).await, "{table}");
    }
    let backend = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT vcs_backend FROM scope_repositories WHERE id = 'retained-repo'",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<String>("", "vcs_backend")
        .unwrap();
    assert_eq!(backend, "native");
    let error = db
        .execute_unprepared("UPDATE scope_repositories SET vcs_backend = 'git'")
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("scope_repositories_vcs_backend"),
        "{error}"
    );
}

#[tokio::test]
async fn ledgers_outside_the_canonical_prefix_are_rejected_without_changes() {
    let bridged = BRIDGED_LEDGER.lines().collect::<Vec<_>>();
    for ledger in [
        vec!["m0001_initial_schema", "m0042_request_media"],
        vec![LATEST_MIGRATIONS[0], "m9999_unknown"],
        vec!["m0084_current_schema_baseline"],
        bridged[..bridged.len() - 1].to_vec(),
        [bridged.as_slice(), &[LATEST_MIGRATIONS[0]]].concat(),
    ] {
        let (_target, db, _lease) = isolated_database().await;
        baseline_database(&db).await;
        replace_ledger(&db, &ledger).await;
        let before = representative_business_snapshot(&db).await;
        let sequence = sequence_state(&db).await;

        for error in [
            migrations::plan(db.as_ref()).await.unwrap_err(),
            migrations::preflight(&db, Default::default())
                .await
                .unwrap_err(),
            migrations::apply_in_maintenance(db.as_ref(), Default::default())
                .await
                .unwrap_err(),
        ] {
            assert!(
                error
                    .to_string()
                    .contains(&format!("found [{}]", ledger.join(", "))),
                "{ledger:?}: {error}"
            );
            assert!(
                error.to_string().contains("original-chain revision"),
                "{ledger:?}: {error}"
            );
        }
        assert_eq!(applied_versions(&db).await, ledger);
        assert_eq!(representative_business_snapshot(&db).await, before);
        assert_eq!(sequence_state(&db).await, sequence);
    }
}

#[tokio::test]
async fn preflight_refuses_baseline_schema_drift_without_changing_the_ledger() {
    let (_target, db, _lease) = isolated_database().await;
    baseline_database(&db).await;
    let drift = "ALTER TABLE scope_users ALTER COLUMN handle DROP NOT NULL";
    db.execute_unprepared(drift).await.unwrap();
    let ledger = applied_versions(&db).await;
    let before = representative_business_snapshot(&db).await;

    let error = migrations::preflight(&db, Default::default())
        .await
        .unwrap_err();

    assert!(
        error.to_string().contains("schema drift"),
        "{drift}: {error}"
    );
    assert_eq!(applied_versions(&db).await, ledger);
    assert_eq!(representative_business_snapshot(&db).await, before);
}

#[tokio::test]
async fn the_baseline_schema_inventory_detects_each_kind_of_drift() {
    let (_target, db, _lease) = isolated_database().await;
    baseline_database(&db).await;
    let baseline = inventory_after(&db, "").await;

    for (drift, category) in [
        (
            "ALTER TABLE scope_users ALTER COLUMN handle DROP NOT NULL",
            "columns",
        ),
        (
            "ALTER TABLE scope_repositories ALTER COLUMN vcs_backend SET DEFAULT 'git'",
            "columns",
        ),
        (
            "ALTER TABLE scope_users ALTER COLUMN handle SET (n_distinct = 5)",
            "columns",
        ),
        ("DROP INDEX idx_scope_repositories_owner_name", "indexes"),
        (
            "DROP INDEX idx_scope_repository_invite_emails_due; CREATE INDEX idx_scope_repository_invite_emails_due ON scope_repository_invite_emails (next_attempt_at_unix, created_at_unix, id) WHERE state = 'Sent'",
            "expressions",
        ),
        (
            "ALTER TABLE scope_repositories DROP CONSTRAINT scope_repositories_pkey CASCADE",
            "constraints",
        ),
        (
            "ALTER TABLE scope_repositories DROP CONSTRAINT scope_repositories_vcs_backend",
            "constraints",
        ),
        (
            "ALTER TABLE scope_vcs_objects DROP CONSTRAINT scope_vcs_objects_size, ADD CONSTRAINT scope_vcs_objects_size CHECK (size_bytes >= 1)",
            "expressions",
        ),
        (
            "ALTER SEQUENCE scope_github_workflow_job_reads_read_id_seq INCREMENT BY 2",
            "sequences",
        ),
        (
            "CREATE VIEW unknown_view AS SELECT id FROM scope_users",
            "relations",
        ),
        ("CREATE TABLE scope_git_heads (repo_id text)", "relations"),
        (
            "CREATE FUNCTION unknown_function() RETURNS int LANGUAGE SQL AS 'SELECT 1'",
            "functions",
        ),
    ] {
        let drifted = inventory_after(&db, drift).await;
        assert_ne!(drifted[category], baseline[category], "{drift}");
    }
    assert_eq!(inventory_after(&db, "").await, baseline);
}

async fn inventory_after(
    db: &DatabaseConnection,
    drift: &str,
) -> serde_json::Map<String, serde_json::Value> {
    use sea_orm::TransactionTrait;

    let tx = db.begin().await.unwrap();
    tx.execute_unprepared(drift).await.unwrap();
    let inventory = migrations::schema_inventory(&tx).await.unwrap();
    tx.rollback().await.unwrap();
    inventory
}
