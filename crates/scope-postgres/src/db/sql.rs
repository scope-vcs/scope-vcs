use crate::{
    db::{decode_json, entities::decode_enum, integer_columns::IntColExt},
    error::PostgresError,
};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, ExecResult, FromQueryResult, QueryResult, Statement,
    TryGetable, Value,
};
use serde::de::DeserializeOwned;
use std::future::Future;

pub(crate) fn pg_statement(
    sql: impl Into<String>,
    values: impl IntoIterator<Item = Value>,
) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

pub(crate) trait PgConnExt: ConnectionTrait {
    fn pg_exec(
        &self,
        sql: impl Into<String>,
        values: impl IntoIterator<Item = Value>,
    ) -> impl Future<Output = Result<ExecResult, PostgresError>> + Send {
        let statement = pg_statement(sql, values);
        async move { Ok(self.execute_raw(statement).await?) }
    }

    fn pg_run(
        &self,
        sql: impl Into<String>,
        values: impl IntoIterator<Item = Value>,
    ) -> impl Future<Output = Result<(), PostgresError>> + Send {
        let statement = pg_statement(sql, values);
        async move {
            self.execute_raw(statement).await?;
            Ok(())
        }
    }

    fn pg_one(
        &self,
        sql: impl Into<String>,
        values: impl IntoIterator<Item = Value>,
    ) -> impl Future<Output = Result<Option<QueryResult>, PostgresError>> + Send {
        let statement = pg_statement(sql, values);
        async move { Ok(self.query_one_raw(statement).await?) }
    }

    fn pg_all(
        &self,
        sql: impl Into<String>,
        values: impl IntoIterator<Item = Value>,
    ) -> impl Future<Output = Result<Vec<QueryResult>, PostgresError>> + Send {
        let statement = pg_statement(sql, values);
        async move { Ok(self.query_all_raw(statement).await?) }
    }

    fn pg_scalar<T: TryGetable>(
        &self,
        sql: impl Into<String>,
        values: impl IntoIterator<Item = Value>,
    ) -> impl Future<Output = Result<Option<T>, PostgresError>> + Send {
        let statement = pg_statement(sql, values);
        async move {
            Ok(self
                .query_one_raw(statement)
                .await?
                .map(|row| row.try_get_by_index::<T>(0))
                .transpose()?)
        }
    }

    fn pg_model_one<M: FromQueryResult>(
        &self,
        sql: impl Into<String>,
        values: impl IntoIterator<Item = Value>,
    ) -> impl Future<Output = Result<Option<M>, PostgresError>> + Send {
        let statement = pg_statement(sql, values);
        async move {
            Ok(self
                .query_one_raw(statement)
                .await?
                .map(|row| M::from_query_result(&row, ""))
                .transpose()?)
        }
    }

    fn pg_model_all<M: FromQueryResult>(
        &self,
        sql: impl Into<String>,
        values: impl IntoIterator<Item = Value>,
    ) -> impl Future<Output = Result<Vec<M>, PostgresError>> + Send {
        let statement = pg_statement(sql, values);
        async move {
            Ok(self
                .query_all_raw(statement)
                .await?
                .into_iter()
                .map(|row| M::from_query_result(&row, ""))
                .collect::<Result<_, _>>()?)
        }
    }
}

impl<C: ConnectionTrait + ?Sized> PgConnExt for C {}

pub(crate) trait RowExt {
    fn col<T: TryGetable>(&self, column: &str) -> Result<T, PostgresError>;

    fn u64(&self, column: &str, field: &str) -> Result<u64, PostgresError> {
        self.col::<i64>(column)?.to_u64(field)
    }

    fn opt_u64(&self, column: &str, field: &str) -> Result<Option<u64>, PostgresError> {
        self.col::<Option<i64>>(column)?.to_u64(field)
    }

    fn json<T: DeserializeOwned>(&self, column: &str) -> Result<T, PostgresError> {
        decode_json(self.col(column)?)
    }

    fn enum_col<T: DeserializeOwned>(&self, column: &str) -> Result<T, PostgresError> {
        decode_enum(self.col(column)?)
    }
}

impl RowExt for QueryResult {
    fn col<T: TryGetable>(&self, column: &str) -> Result<T, PostgresError> {
        Ok(self.try_get("", column)?)
    }
}
