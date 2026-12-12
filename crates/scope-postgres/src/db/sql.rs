use crate::db::entities::{self, decode_enum};
use crate::error::PostgresError;
use scope_domain::repository::collaboration::RepositoryMemberPermissions;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, ExecResult, FromQueryResult, IdenStatic, Iterable,
    QueryResult, Statement, TryGetable, Value,
};
use serde::{Serialize, de::DeserializeOwned};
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

pub(super) fn encode_json<T: Serialize>(value: &T) -> Result<serde_json::Value, PostgresError> {
    serde_json::to_value(value).map_err(PostgresError::internal)
}

pub(super) fn decode_json<T: DeserializeOwned>(
    value: serde_json::Value,
) -> Result<T, PostgresError> {
    serde_json::from_value(value).map_err(PostgresError::internal)
}

pub(super) fn joined(row: &QueryResult, column: &str) -> Result<bool, PostgresError> {
    Ok(row.col::<Option<String>>(column)?.is_some())
}

pub(super) fn prefixed_columns<C: Iterable + IdenStatic>(table: &str, prefix: &str) -> String {
    C::iter()
        .map(|column| format!("{table}.\"{0}\" AS \"{prefix}{0}\"", column.as_str()))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn repo_columns(columns: &[entities::repository::Column]) -> String {
    columns
        .iter()
        .map(|column| format!("repo.\"{0}\" AS \"r_{0}\"", column.as_str()))
        .chain([prefixed_columns::<entities::repository_member::Column>(
            "member", "m_",
        )])
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn joined_member_permissions(
    row: &QueryResult,
) -> Result<Option<RepositoryMemberPermissions>, PostgresError> {
    if !joined(row, "m_repo_id")? {
        return Ok(None);
    }
    let member = entities::repository_member::Model::from_query_result(row, "m_")?;
    Ok(Some(member.try_into_domain()?.permissions))
}

pub(crate) trait IntColExt: Sized {
    type Int;
    type Map<U>;

    fn try_map<U>(
        self,
        convert: impl FnOnce(Self::Int) -> Result<U, PostgresError>,
    ) -> Result<Self::Map<U>, PostgresError>;

    fn to_i64(self, field: &str) -> Result<Self::Map<i64>, PostgresError>
    where
        i64: TryFrom<Self::Int>,
    {
        self.try_map(|value| i64::try_from(value).map_err(|_| out_of_range(field, "bigint")))
    }

    fn to_i32(self, field: &str) -> Result<Self::Map<i32>, PostgresError>
    where
        i32: TryFrom<Self::Int>,
    {
        self.try_map(|value| i32::try_from(value).map_err(|_| out_of_range(field, "integer")))
    }

    fn to_u64(self, field: &str) -> Result<Self::Map<u64>, PostgresError>
    where
        u64: TryFrom<Self::Int>,
    {
        self.try_map(|value| u64::try_from(value).map_err(|_| negative(field)))
    }

    fn to_u32(self, field: &str) -> Result<Self::Map<u32>, PostgresError>
    where
        u32: TryFrom<Self::Int>,
    {
        self.try_map(|value| u32::try_from(value).map_err(|_| negative(field)))
    }
}

fn out_of_range(field: &str, column: &str) -> PostgresError {
    PostgresError::internal_message(format!("{field} exceeds PostgreSQL {column} range"))
}

fn negative(field: &str) -> PostgresError {
    PostgresError::internal_message(format!("{field} cannot be negative"))
}

macro_rules! int_columns {
    ($($int:ty),+) => {$(
        impl IntColExt for $int {
            type Int = $int;
            type Map<U> = U;

            fn try_map<U>(
                self,
                convert: impl FnOnce($int) -> Result<U, PostgresError>,
            ) -> Result<U, PostgresError> {
                convert(self)
            }
        }
    )+};
}

int_columns!(i32, i64, u32, u64);

impl<T: IntColExt> IntColExt for Option<T> {
    type Int = T::Int;
    type Map<U> = Option<T::Map<U>>;

    fn try_map<U>(
        self,
        convert: impl FnOnce(T::Int) -> Result<U, PostgresError>,
    ) -> Result<Option<T::Map<U>>, PostgresError> {
        self.map(|value| value.try_map(convert)).transpose()
    }
}
