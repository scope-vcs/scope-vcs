use super::begin_metadata_read_snapshot;
use crate::error::PostgresError;
use scope_domain::requests::RequestSearch;
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction};

const PLAN_FOR_EACH_SEARCH_TEXT: &str = "SET LOCAL plan_cache_mode = force_custom_plan";

pub(super) async fn begin_request_search_snapshot(
    db: &DatabaseConnection,
    search: Option<&RequestSearch>,
) -> Result<DatabaseTransaction, PostgresError> {
    let snapshot = begin_metadata_read_snapshot(db).await?;
    if search.is_some() {
        snapshot
            .execute_unprepared(PLAN_FOR_EACH_SEARCH_TEXT)
            .await?;
    }
    Ok(snapshot)
}

fn escaped_search_pattern(value: &str) -> String {
    format!(
        "%{}%",
        value
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    )
}

pub(super) struct SearchValues {
    pub active: bool,
    pub text: Option<String>,
    pub ask_number: Option<i64>,
    pub github_issue_number: Option<i64>,
}

pub(super) fn search_values(search: Option<&RequestSearch>) -> SearchValues {
    let number = |number: Option<u64>| number.and_then(|number| i64::try_from(number).ok());
    SearchValues {
        active: search.is_some(),
        text: search
            .and_then(|search| search.text.as_deref())
            .map(escaped_search_pattern),
        ask_number: number(search.and_then(|search| search.ask_number)),
        github_issue_number: number(search.and_then(|search| search.github_issue_number)),
    }
}
