use crate::{db::requests::tests::postgres_store, error::PostgresErrorKind};

#[tokio::test]
async fn deadlocks_and_serialization_failures_are_told_apart() {
    let store = postgres_store();
    for (sqlstate, kind) in [
        ("40P01", PostgresErrorKind::Deadlock),
        ("40001", PostgresErrorKind::SerializationFailure),
        ("22012", PostgresErrorKind::Internal),
    ] {
        let error = store
            .admin()
            .execute_for_tests(&format!(
                "DO $$ BEGIN RAISE EXCEPTION 'failure' USING ERRCODE = '{sqlstate}'; END $$"
            ))
            .await
            .unwrap_err();
        assert_eq!(error.kind, kind);
    }
}
