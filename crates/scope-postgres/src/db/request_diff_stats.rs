use super::{
    RequestStore,
    integer_columns::{i64_to_u64, optional_i64_to_u64, optional_u64_to_i64, u64_to_i64},
    request_revision_rows::CURRENT_REVISIONS,
};
use crate::db::statement;
use crate::error::PostgresError;
use scope_domain::{
    policy::ScopePath,
    requests::{DiffStat, FileDiffStat, FileLineChanges, RenameSource, RevisionDiffStat},
};
use sea_orm::{ConnectionTrait, FromQueryResult, Value};
use std::collections::BTreeMap;

const FILE_INSERT_BATCH: usize = 1_000;

#[derive(FromQueryResult)]
struct DiffStatRow {
    request_id: String,
    revision_id: String,
    additions: i64,
    deletions: i64,
    changed_files: i64,
    files_listed: bool,
}

#[derive(FromQueryResult)]
struct DiffFileRow {
    revision_id: String,
    path: String,
    additions: Option<i64>,
    deletions: Option<i64>,
    renamed_from: Option<String>,
    old_file_deletions: Option<i64>,
    new_file_additions: Option<i64>,
}

impl RequestStore {
    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "current_request_diff_totals"))]
    pub async fn current_request_diff_totals(
        &self,
        request_ids: &[String],
    ) -> Result<BTreeMap<String, DiffStat>, PostgresError> {
        self.current_diff_stat_rows(request_ids)
            .await?
            .into_iter()
            .map(|row| {
                let totals = row_totals(&row)?;
                Ok((row.request_id, totals))
            })
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "current_request_diff_stats"))]
    pub async fn current_request_diff_stats(
        &self,
        request_ids: &[String],
    ) -> Result<BTreeMap<String, RevisionDiffStat>, PostgresError> {
        let rows = self.current_diff_stat_rows(request_ids).await?;
        let listed = rows
            .iter()
            .filter(|row| row.files_listed)
            .map(|row| row.revision_id.clone())
            .collect::<Vec<_>>();
        let mut files = BTreeMap::<String, Vec<FileDiffStat>>::new();
        if !listed.is_empty() {
            for row in DiffFileRow::find_by_statement(statement(
                "SELECT revision_id, path, additions, deletions,
                        renamed_from, old_file_deletions, new_file_additions
                 FROM scope_request_revision_diff_files WHERE revision_id = ANY($1::text[])",
                [listed.into()],
            ))
            .all(self.db.as_ref())
            .await?
            {
                files
                    .entry(row.revision_id.clone())
                    .or_default()
                    .push(file_from_row(row)?);
            }
        }
        rows.into_iter()
            .map(|row| {
                let listed_files = row
                    .files_listed
                    .then(|| files.remove(&row.revision_id).unwrap_or_default());
                let totals = row_totals(&row)?;
                Ok((
                    row.request_id,
                    RevisionDiffStat::recorded(totals, listed_files),
                ))
            })
            .collect()
    }

    async fn current_diff_stat_rows(
        &self,
        request_ids: &[String],
    ) -> Result<Vec<DiffStatRow>, PostgresError> {
        if request_ids.is_empty() {
            return Ok(Vec::new());
        }
        Ok(DiffStatRow::find_by_statement(statement(
            format!(
                "SELECT latest.request_id, stats.*
                FROM ({CURRENT_REVISIONS}) latest
                JOIN scope_request_revision_diff_stats stats ON stats.revision_id = latest.id"
            ),
            [request_ids.to_vec().into()],
        ))
        .all(self.db.as_ref())
        .await?)
    }
}

const FILE_COLUMNS: usize = 7;

pub(super) async fn insert_diff_stat<C: ConnectionTrait>(
    conn: &C,
    revision_id: &str,
    stat: &RevisionDiffStat,
) -> Result<bool, PostgresError> {
    let totals = stat.totals();
    let inserted = conn
        .execute_raw(statement(
            "INSERT INTO scope_request_revision_diff_stats
                 (revision_id, additions, deletions, changed_files, files_listed)
             SELECT id, $2, $3, $4, $5 FROM scope_request_revisions WHERE id = $1
             ON CONFLICT (revision_id) DO NOTHING",
            [
                revision_id.into(),
                u64_to_i64(totals.additions, "diff additions")?.into(),
                u64_to_i64(totals.deletions, "diff deletions")?.into(),
                u64_to_i64(totals.changed_files, "diff changed files")?.into(),
                stat.files().is_some().into(),
            ],
        ))
        .await?
        .rows_affected()
        == 1;
    if inserted {
        for files in stat.files().unwrap_or_default().chunks(FILE_INSERT_BATCH) {
            insert_files(conn, revision_id, files).await?;
        }
    }
    Ok(inserted)
}

async fn insert_files<C: ConnectionTrait>(
    conn: &C,
    revision_id: &str,
    files: &[FileDiffStat],
) -> Result<(), PostgresError> {
    let mut values = Vec::with_capacity(files.len() * FILE_COLUMNS);
    let mut rows = Vec::with_capacity(files.len());
    for (index, file) in files.iter().enumerate() {
        let (additions, deletions) = match file.lines {
            FileLineChanges::Text {
                additions,
                deletions,
            } => (Some(additions), Some(deletions)),
            FileLineChanges::Binary => (None, None),
        };
        let rename = file.renamed_from.as_ref();
        let old_file_deletions = rename.and_then(|source| match source.old_file {
            FileLineChanges::Text { deletions, .. } => Some(deletions),
            FileLineChanges::Binary => None,
        });
        let new_file_additions = rename.and_then(|source| match source.new_file {
            FileLineChanges::Text { additions, .. } => Some(additions),
            FileLineChanges::Binary => None,
        });
        let first = index * FILE_COLUMNS + 1;
        rows.push(format!(
            "({})",
            (first..first + FILE_COLUMNS)
                .map(|position| format!("${position}"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
        values.extend([
            Value::from(revision_id),
            Value::from(file.path.as_str()),
            optional_u64_to_i64(additions, "diff file additions")?.into(),
            optional_u64_to_i64(deletions, "diff file deletions")?.into(),
            Value::from(rename.map(|source| source.path.as_str().to_string())),
            optional_u64_to_i64(old_file_deletions, "renamed file deletions")?.into(),
            optional_u64_to_i64(new_file_additions, "renamed file additions")?.into(),
        ]);
    }
    conn.execute_raw(statement(
        format!(
            "INSERT INTO scope_request_revision_diff_files
                 (revision_id, path, additions, deletions,
                  renamed_from, old_file_deletions, new_file_additions)
             VALUES {}",
            rows.join(", ")
        ),
        values,
    ))
    .await?;
    Ok(())
}

fn row_totals(row: &DiffStatRow) -> Result<DiffStat, PostgresError> {
    Ok(DiffStat {
        additions: i64_to_u64(row.additions, "diff additions")?,
        deletions: i64_to_u64(row.deletions, "diff deletions")?,
        changed_files: i64_to_u64(row.changed_files, "diff changed files")?,
    })
}

fn file_from_row(row: DiffFileRow) -> Result<FileDiffStat, PostgresError> {
    let lines = match (
        optional_i64_to_u64(row.additions, "diff file additions")?,
        optional_i64_to_u64(row.deletions, "diff file deletions")?,
    ) {
        (Some(additions), Some(deletions)) => FileLineChanges::Text {
            additions,
            deletions,
        },
        (None, None) => FileLineChanges::Binary,
        _ => {
            return Err(PostgresError::internal_message(
                "diff file row has partial line counts",
            ));
        }
    };
    let whole_file = |lines: Option<u64>, text: fn(u64) -> FileLineChanges| {
        lines.map_or(FileLineChanges::Binary, text)
    };
    let renamed_from = row
        .renamed_from
        .map(|path| {
            Ok::<_, PostgresError>(RenameSource {
                path: ScopePath::parse(path).map_err(PostgresError::internal)?,
                old_file: whole_file(
                    optional_i64_to_u64(row.old_file_deletions, "renamed file deletions")?,
                    |deletions| FileLineChanges::Text {
                        additions: 0,
                        deletions,
                    },
                ),
                new_file: whole_file(
                    optional_i64_to_u64(row.new_file_additions, "renamed file additions")?,
                    |additions| FileLineChanges::Text {
                        additions,
                        deletions: 0,
                    },
                ),
            })
        })
        .transpose()?;
    Ok(FileDiffStat {
        path: ScopePath::parse(row.path).map_err(PostgresError::internal)?,
        lines,
        renamed_from,
    })
}
