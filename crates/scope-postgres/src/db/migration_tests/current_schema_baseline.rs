use super::*;

pub(super) async fn baseline_database(db: &DatabaseConnection) {
    migrations::Migrator::up(db, Some(1)).await.unwrap();
    db.execute_unprepared(
        "INSERT INTO scope_users (id, handle, email, email_verified)
         VALUES ('retained-user', 'retained', 'retained@scope.test', TRUE);
         INSERT INTO scope_auth_identities (provider, subject, user_id)
         VALUES ('clerk', 'retained-subject', 'retained-user');
         INSERT INTO scope_repositories (
             id, owner_handle, name, owner_user_id, publication_state,
             change_version, content_version, repo_config, policy, incarnation_id
         ) VALUES (
             'retained-repo', 'retained', 'repo', 'retained-user', 'Ready',
             7, 7, '{}'::jsonb, '{}'::jsonb, 'retained-incarnation'
         );
         SELECT setval('scope_run_creation_sequence', 41, TRUE);",
    )
    .await
    .unwrap();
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
        ("DROP INDEX idx_scope_runs_history", "indexes"),
        (
            "DROP INDEX idx_scope_run_attempts_expiring; CREATE INDEX idx_scope_run_attempts_expiring ON scope_run_attempts (lease_expires_at_unix, id) WHERE state = 'running'",
            "expressions",
        ),
        (
            "ALTER TABLE scope_repositories DROP CONSTRAINT scope_repositories_pkey CASCADE",
            "constraints",
        ),
        (
            "ALTER TABLE scope_git_heads DROP CONSTRAINT scope_git_head_values, ADD CONSTRAINT scope_git_head_values CHECK (push_sequence >= 5 AND change_version >= 0)",
            "expressions",
        ),
        (
            "ALTER SEQUENCE scope_run_creation_sequence INCREMENT BY 2",
            "sequences",
        ),
        (
            "ALTER SEQUENCE scope_run_creation_sequence OWNED BY NONE",
            "sequences",
        ),
        (
            "CREATE VIEW unknown_view AS SELECT id FROM scope_users",
            "relations",
        ),
        ("CREATE TABLE unknown_table (id text)", "relations"),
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
