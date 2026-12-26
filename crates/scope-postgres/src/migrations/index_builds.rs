use super::MigrationLimits;
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, DbErr, RuntimeErr, Statement};
use sqlx::{AssertSqlSafe, Connection, PgConnection};
use std::time::Duration;

const IS_VALID: &str = "SELECT indisvalid FROM pg_index WHERE indexrelid = to_regclass($1)";
const ONE_BUILDER_AT_A_TIME: &str = "SELECT pg_try_advisory_lock(
    hashtextextended('scope:metadata-index-builds:' || current_schema(), 0)
)";

pub(super) struct NewIndex {
    pub name: &'static str,
    pub on: &'static str,
}

pub(super) async fn create_missing<C: ConnectionTrait>(
    db: &C,
    indexes: &[NewIndex],
) -> Result<(), DbErr> {
    for NewIndex { name, on } in indexes {
        let existing = db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                IS_VALID,
                [(*name).into()],
            ))
            .await?;
        let already_built = match existing {
            Some(row) => row.try_get::<bool>("", "indisvalid")?,
            None => false,
        };
        if !already_built {
            db.execute_unprepared(&format!("CREATE INDEX {name} ON {on}"))
                .await?;
        }
    }
    Ok(())
}

pub(super) async fn build_while_serving(
    db: &DatabaseConnection,
    limits: MigrationLimits,
    indexes: &[&NewIndex],
) -> Result<(), DbErr> {
    let [lock_timeout, statement_timeout] = limits.settings()?;
    let mut connection = db
        .get_postgres_connection_pool()
        .acquire()
        .await
        .map_err(database_error)?
        .detach();
    sqlx::query(
        "SELECT set_config('lock_timeout', $1, false), set_config('statement_timeout', $2, false)",
    )
    .bind(lock_timeout)
    .bind(statement_timeout)
    .execute(&mut connection)
    .await
    .map_err(database_error)?;
    wait_for_other_builders(&mut connection, limits).await?;
    for index in indexes {
        build(&mut connection, index)
            .await
            .map_err(database_error)?;
    }
    connection.close().await.map_err(database_error)
}

async fn wait_for_other_builders(
    connection: &mut PgConnection,
    limits: MigrationLimits,
) -> Result<(), DbErr> {
    let locked = async {
        while !sqlx::query_scalar::<_, bool>(ONE_BUILDER_AT_A_TIME)
            .fetch_one(&mut *connection)
            .await
            .map_err(database_error)?
        {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Ok(())
    };
    tokio::time::timeout(
        Duration::from_secs(limits.statement_timeout_seconds.into()),
        locked,
    )
    .await
    .map_err(|_| DbErr::Custom("another index build is still running".to_string()))?
}

async fn build(
    connection: &mut PgConnection,
    NewIndex { name, on }: &NewIndex,
) -> Result<(), sqlx::Error> {
    let valid = sqlx::query_scalar::<_, bool>(IS_VALID)
        .bind(*name)
        .fetch_optional(&mut *connection)
        .await?;
    if valid == Some(true) {
        return Ok(());
    }
    let left_by_an_interrupted_build = valid.is_some();
    if left_by_an_interrupted_build {
        sqlx::raw_sql(AssertSqlSafe(format!("DROP INDEX CONCURRENTLY {name}")))
            .execute(&mut *connection)
            .await?;
    }
    sqlx::raw_sql(AssertSqlSafe(format!(
        "CREATE INDEX CONCURRENTLY {name} ON {on}"
    )))
    .execute(connection)
    .await?;
    Ok(())
}

fn database_error(error: sqlx::Error) -> DbErr {
    DbErr::Exec(RuntimeErr::SqlxError(error.into()))
}
