use super::{RequestStore, request_revision_rows::current_revision_ids};
use crate::db::{integer_columns::IntColExt, sql::PgConnExt};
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
            .map(|(request_id, row)| Ok((request_id, row_totals(&row)?)))
            .collect()
    }

    #[tracing::instrument(skip_all, fields(otel.kind = "client", db.system.name = "postgresql", db.operation.name = "current_request_diff_stats"))]
    pub async fn current_request_diff_stats(
        &self,
        request_ids: &[String],
    ) -> Result<BTreeMap<String, RevisionDiffStat>, PostgresError> {
        let rows = self.current_diff_stat_rows(request_ids).await?;
        let listed = rows
            .values()
            .filter(|row| row.files_listed)
            .map(|row| row.revision_id.clone())
            .collect::<Vec<_>>();
        let mut files = BTreeMap::<String, Vec<FileDiffStat>>::new();
        if !listed.is_empty() {
            for row in self
                .db
                .as_ref()
                .pg_model_all::<DiffFileRow>(
                    format!(
                        "SELECT revision_id, path, additions, deletions,
                            renamed_from, old_file_deletions, new_file_additions
                     FROM scope_request_revision_diff_files WHERE revision_id IN ({})",
                        placeholders(listed.len())
                    ),
                    listed.into_iter().map(Value::from),
                )
                .await?
            {
                files
                    .entry(row.revision_id.clone())
                    .or_default()
                    .push(file_from_row(row)?);
            }
        }
        rows.into_iter()
            .map(|(request_id, row)| {
                let listed_files = row
                    .files_listed
                    .then(|| files.remove(&row.revision_id).unwrap_or_default());
                Ok((
                    request_id,
                    RevisionDiffStat::recorded(row_totals(&row)?, listed_files),
                ))
            })
            .collect()
    }

    async fn current_diff_stat_rows(
        &self,
        request_ids: &[String],
    ) -> Result<BTreeMap<String, DiffStatRow>, PostgresError> {
        let current = current_revision_ids(self.db.as_ref(), request_ids).await?;
        if current.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut requests_by_revision = current
            .into_iter()
            .map(|(request_id, revision_id)| (revision_id, request_id))
            .collect::<BTreeMap<_, _>>();
        let revision_ids = requests_by_revision.keys().cloned().collect::<Vec<_>>();
        Ok(self
            .db
            .as_ref()
            .pg_model_all::<DiffStatRow>(
                format!(
                    "SELECT revision_id, additions, deletions, changed_files, files_listed
                 FROM scope_request_revision_diff_stats WHERE revision_id IN ({})",
                    placeholders(revision_ids.len())
                ),
                revision_ids.into_iter().map(Value::from),
            )
            .await?
            .into_iter()
            .filter_map(|row| Some((requests_by_revision.remove(&row.revision_id)?, row)))
            .collect())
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
        .pg_exec(
            "INSERT INTO scope_request_revision_diff_stats
                 (revision_id, additions, deletions, changed_files, files_listed)
             SELECT id, $2, $3, $4, $5 FROM scope_request_revisions WHERE id = $1
             ON CONFLICT (revision_id) DO NOTHING",
            [
                revision_id.into(),
                totals.additions.to_i64("diff additions")?.into(),
                totals.deletions.to_i64("diff deletions")?.into(),
                totals.changed_files.to_i64("diff changed files")?.into(),
                stat.files().is_some().into(),
            ],
        )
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
            additions.to_i64("diff file additions")?.into(),
            deletions.to_i64("diff file deletions")?.into(),
            Value::from(rename.map(|source| source.path.as_str().to_string())),
            old_file_deletions.to_i64("renamed file deletions")?.into(),
            new_file_additions.to_i64("renamed file additions")?.into(),
        ]);
    }
    conn.pg_run(
        format!(
            "INSERT INTO scope_request_revision_diff_files
                 (revision_id, path, additions, deletions,
                  renamed_from, old_file_deletions, new_file_additions)
             VALUES {}",
            rows.join(", ")
        ),
        values,
    )
    .await
}

fn row_totals(row: &DiffStatRow) -> Result<DiffStat, PostgresError> {
    Ok(DiffStat {
        additions: row.additions.to_u64("diff additions")?,
        deletions: row.deletions.to_u64("diff deletions")?,
        changed_files: row.changed_files.to_u64("diff changed files")?,
    })
}

fn file_from_row(row: DiffFileRow) -> Result<FileDiffStat, PostgresError> {
    let lines = match (
        row.additions.to_u64("diff file additions")?,
        row.deletions.to_u64("diff file deletions")?,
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
                    row.old_file_deletions.to_u64("renamed file deletions")?,
                    |deletions| FileLineChanges::Text {
                        additions: 0,
                        deletions,
                    },
                ),
                new_file: whole_file(
                    row.new_file_additions.to_u64("renamed file additions")?,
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

fn placeholders(count: usize) -> String {
    (1..=count)
        .map(|index| format!("${index}"))
        .collect::<Vec<_>>()
        .join(",")
}
