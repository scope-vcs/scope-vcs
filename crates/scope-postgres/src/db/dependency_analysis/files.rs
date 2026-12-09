use super::{
    DependencySnapshotFile, database_u64, database_value, enqueue_dependency_analysis_target,
};
use crate::{db::native_vcs::live_entries, error::PostgresError};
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
    SELECT state.main_oid AS head_oid FROM scope_vcs_main_states state
    WHERE state.repo_id = repository.id
    ORDER BY state.repo_seq DESC LIMIT 1
) head ON TRUE"#;

fn native_identity(entry: &ZoneEntry) -> (String, String) {
    (entry.object_id.to_hex(), format!("{:o}", entry.mode.bits()))
}

impl DependencySnapshotFile {
    pub fn native(zone: ZoneId, entry: ZoneEntry) -> Self {
        let (git_oid, git_file_mode) = native_identity(&entry);
        Self {
            blob: SourceBlob {
                content_ref: ContentRef::blob_sha256(String::new()),
                sha256: String::new(),
                git_oid,
                git_file_mode,
                size_bytes: entry.size_bytes,
            },
            path: entry.path,
            native: Some((zone, entry.object_id)),
        }
    }
}

pub fn native_snapshot_files(
    entries: impl IntoIterator<Item = (ZoneId, ZoneEntry)>,
) -> Vec<DependencySnapshotFile> {
    let mut files = entries
        .into_iter()
        .map(|(zone, entry)| DependencySnapshotFile::native(zone, entry))
        .collect::<Vec<_>>();
    files.sort_by(|left, right| left.path.cmp(&right.path));
    files
}

pub(super) async fn live_snapshot_files<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
) -> Result<Vec<DependencySnapshotFile>, PostgresError> {
    Ok(native_snapshot_files(live_entries(conn, repo_id).await?))
}

pub(super) async fn live_file_exists<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    path: &ScopePath,
) -> Result<bool, PostgresError> {
    Ok(conn
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT 1 FROM scope_vcs_path_versions
             WHERE repo_id = $1 AND path = $2 AND is_latest AND NOT deleted LIMIT 1",
            [repo_id.into(), path.as_str().into()],
        ))
        .await?
        .is_some())
}

pub(super) async fn current_view_manifest_hash<C: ConnectionTrait>(
    conn: &C,
    repo_id: &str,
    config: &RepoConfig,
    view_id: &ViewId,
) -> Result<String, PostgresError> {
    let files = live_entries(conn, repo_id)
        .await?
        .into_iter()
        .map(|(_, entry)| {
            let (git_oid, git_file_mode) = native_identity(&entry);
            (entry.path, git_oid, git_file_mode)
        })
        .collect::<Vec<_>>();
    let entries = view_manifest_entries(
        config,
        view_id,
        files
            .iter()
            .map(|(path, git_oid, git_file_mode)| ViewManifestFile {
                path,
                git_oid,
                git_file_mode,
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
