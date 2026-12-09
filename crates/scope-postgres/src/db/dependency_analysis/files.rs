use super::{
    DependencySnapshotFile, database_u64, database_value, enqueue_dependency_analysis_target,
};
use crate::{
    db::{decode_json, native_vcs::live_entries},
    error::PostgresError,
};
use scope_domain::{
    content::SourceBlob,
    content_ref::ContentRef,
    dependency_analysis::{
        DEPENDENCY_ANALYZER_VERSION, ViewManifestFile, view_manifest_entries, view_manifest_hash,
    },
    policy::ScopePath,
    repo_config::RepoConfig,
    repository::RepositoryIncarnation,
    views::{ViewId, ZoneId},
};
use scope_vcs::ZoneEntry;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

pub(super) const HEAD_LATERAL: &str = r#"LATERAL (
    SELECT git_head.head_oid FROM scope_git_heads git_head
    WHERE git_head.repo_id = repository.id AND repository.vcs_backend <> 'native'
    UNION ALL (
        SELECT state.main_oid FROM scope_vcs_main_states state
        WHERE state.repo_id = repository.id AND repository.vcs_backend = 'native'
        ORDER BY state.repo_seq DESC LIMIT 1
    )
) head ON TRUE"#;

impl DependencySnapshotFile {
    pub fn native(zone: ZoneId, entry: ZoneEntry) -> Self {
        Self {
            blob: SourceBlob {
                content_ref: ContentRef::blob_sha256(String::new()),
                sha256: String::new(),
                git_oid: entry.object_id.to_hex(),
                git_file_mode: format!("{:o}", entry.mode.bits()),
                size_bytes: entry.size_bytes,
            },
            path: entry.path,
            native: Some((zone, entry.object_id)),
        }
    }
}

pub fn native_snapshot_files(
    config: &RepoConfig,
    entries: impl IntoIterator<Item = (ZoneId, ZoneEntry)>,
) -> Vec<DependencySnapshotFile> {
    let mut files = entries
        .into_iter()
        .filter(|(zone, entry)| config.label_for_path(&entry.path) == *zone)
        .map(|(zone, entry)| DependencySnapshotFile::native(zone, entry))
        .collect::<Vec<_>>();
    files.sort_by(|left, right| left.path.cmp(&right.path));
    files
}

pub(super) async fn live_snapshot_files<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    native: Option<&RepoConfig>,
) -> Result<Vec<DependencySnapshotFile>, PostgresError> {
    if let Some(config) = native {
        return Ok(native_snapshot_files(
            config,
            live_entries(conn, repo_id, None).await?,
        ));
    }
    conn.query_all_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT path, content FROM scope_live_files WHERE repo_id = $1 ORDER BY path",
        [repo_id.into()],
    ))
    .await?
    .iter()
    .map(|row| {
        Ok(DependencySnapshotFile {
            path: ScopePath::parse(database_value::<String>(row, "path")?)
                .map_err(PostgresError::internal)?,
            blob: decode_json(database_value(row, "content")?)?,
            native: None,
        })
    })
    .collect()
}

pub(super) async fn live_file_exists<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    path: &ScopePath,
    native: Option<&RepoConfig>,
) -> Result<bool, PostgresError> {
    if let Some(config) = native {
        let entries = live_entries(conn, repo_id, Some(path)).await?;
        return Ok(!native_snapshot_files(config, entries).is_empty());
    }
    Ok(conn
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT 1 FROM scope_live_files WHERE repo_id = $1 AND path = $2",
            [repo_id.into(), path.as_str().into()],
        ))
        .await?
        .is_some())
}

pub(super) async fn current_view_manifest_hash<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    (config, native): (&RepoConfig, bool),
    view_id: &ViewId,
) -> Result<String, PostgresError> {
    let files = if native {
        live_snapshot_files(conn, repo_id, Some(config)).await?
    } else {
        conn.query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT path, content->>'git_oid' AS git_oid,
                    content->>'git_file_mode' AS git_file_mode
             FROM scope_live_files WHERE repo_id = $1",
            [repo_id.into()],
        ))
        .await?
        .iter()
        .map(|row| {
            Ok(DependencySnapshotFile {
                path: ScopePath::parse(database_value::<String>(row, "path")?)
                    .map_err(PostgresError::internal)?,
                blob: SourceBlob {
                    content_ref: ContentRef::blob_sha256(String::new()),
                    sha256: String::new(),
                    git_oid: database_value(row, "git_oid")?,
                    git_file_mode: database_value(row, "git_file_mode")?,
                    size_bytes: 0,
                },
                native: None,
            })
        })
        .collect::<Result<Vec<_>, PostgresError>>()?
    };
    let entries = view_manifest_entries(
        config,
        view_id,
        files.iter().map(|file| ViewManifestFile {
            path: &file.path,
            git_oid: &file.blob.git_oid,
            git_file_mode: &file.blob.git_file_mode,
        }),
    );
    Ok(view_manifest_hash(view_id, &entries))
}

pub(in crate::db) async fn enqueue_current_dependency_analysis<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    now_unix: u64,
) -> Result<(), PostgresError> {
    let Some(row) = conn
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            format!(
                "SELECT repository.incarnation_id, repository.content_version, head.head_oid
                 FROM scope_repositories repository JOIN {HEAD_LATERAL}
                 WHERE repository.id = $1"
            ),
            [repo_id.into()],
        ))
        .await?
    else {
        return Ok(());
    };
    enqueue_dependency_analysis_target(
        conn,
        &RepositoryIncarnation::new(repo_id, database_value::<String>(&row, "incarnation_id")?)
            .map_err(PostgresError::internal)?,
        database_u64(&row, "content_version", "repository content version")?,
        &database_value::<String>(&row, "head_oid")?,
        DEPENDENCY_ANALYZER_VERSION,
        now_unix,
    )
    .await
}
