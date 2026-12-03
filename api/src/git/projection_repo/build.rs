use super::{
    IdentifiedProjection, PROJECTION_CACHE_ATTEMPT, ProjectionPrefix, git_commit_tree,
    index::ProjectionIndex, projection_cache_is_ready, projection_cache_key_for_head, source_blobs,
};
use crate::{
    error::ApiError,
    git::command::{
        git_command_output, git_contains_commit, git_is_ancestor, git_process_output,
        truncated_git_stderr,
    },
    runtime_budgets::RuntimeBudgets,
};
use scope_domain::{
    projection::{ProjectedCommit, ProjectionMaterialization},
    repository::RepositoryIncarnation,
    views::ZoneId,
};
use scope_git::DEFAULT_GIT_BRANCH;
use scope_git_process::ProcessLimits;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path as FsPath, PathBuf},
    process::Command,
    sync::atomic::Ordering,
};

struct ProjectionBuildArtifacts {
    repo: PathBuf,
    index: PathBuf,
}

impl Drop for ProjectionBuildArtifacts {
    fn drop(&mut self) {
        crate::git::storage::discard_dir(&self.repo);
        crate::git::storage::discard_file(&self.index);
    }
}

pub(crate) struct ProjectionExtension<'a> {
    pub(crate) repo_id: &'a str,
    pub(crate) base: Option<&'a FsPath>,
    pub(crate) reused: &'a [ProjectedCommit],
    pub(crate) appended: &'a [ProjectedCommit],
    pub(crate) expected_head: Option<String>,
}

pub(crate) fn projection_bare_repo_with_loader(
    cache_root: &FsPath,
    incarnation: &RepositoryIncarnation,
    labels: &[ZoneId],
    identified: &IdentifiedProjection<'_>,
    native_source_repo: Option<&FsPath>,
    prefix: Option<ProjectionPrefix>,
    load_content: impl Fn(&scope_domain::content::SourceBlob) -> Result<Vec<u8>, ApiError>,
) -> Result<PathBuf, ApiError> {
    let projection = identified.projection;
    let reused = prefix.as_ref().map_or(0, |prefix| prefix.commits);
    extend_projection_repo(
        cache_root,
        incarnation,
        labels,
        ProjectionExtension {
            repo_id: &projection.repo_id,
            base: prefix.as_ref().map(|prefix| prefix.repo.as_path()),
            reused: &projection.commits[..reused],
            appended: &projection.commits[reused..],
            expected_head: identified.head_oid().map(str::to_string),
        },
        native_source_repo,
        load_content,
    )
}

pub(crate) fn extend_projection_repo(
    cache_root: &FsPath,
    incarnation: &RepositoryIncarnation,
    labels: &[ZoneId],
    extension: ProjectionExtension<'_>,
    native_source_repo: Option<&FsPath>,
    load_content: impl Fn(&scope_domain::content::SourceBlob) -> Result<Vec<u8>, ApiError>,
) -> Result<PathBuf, ApiError> {
    let ProjectionExtension {
        repo_id,
        base,
        reused,
        appended,
        expected_head,
    } = extension;
    let cache_key =
        projection_cache_key_for_head(incarnation, repo_id, labels, expected_head.as_deref());
    let repo_path = cache_root.join(format!("{cache_key}.git"));
    if projection_cache_is_ready(&repo_path) {
        return Ok(repo_path);
    }

    let attempt = PROJECTION_CACHE_ATTEMPT.fetch_add(1, Ordering::Relaxed);
    let temp_path = cache_root.join(format!(
        "{cache_key}.{}.{}.tmp",
        std::process::id(),
        attempt
    ));
    let index_path = cache_root.join(format!(
        "{cache_key}.{}.{}.index",
        std::process::id(),
        attempt
    ));
    if temp_path.exists() {
        fs::remove_dir_all(&temp_path).map_err(ApiError::internal)?;
    }
    if index_path.exists() {
        fs::remove_file(&index_path).map_err(ApiError::internal)?;
    }
    let _artifacts = ProjectionBuildArtifacts {
        repo: temp_path.clone(),
        index: index_path.clone(),
    };

    let mut parent_commit = if let Some(base) = base {
        git_command_output(
            Command::new("git")
                .args(["clone", "--bare", "--local"])
                .arg(base)
                .arg(&temp_path),
            None,
        )?;
        Some(git_object_field(&temp_path, "HEAD", "%H")?)
    } else {
        git_command_output(
            Command::new("git").args(["init", "--bare"]).arg(&temp_path),
            None,
        )?;
        None
    };
    git_command_output(
        Command::new("git").arg("--git-dir").arg(&temp_path).args([
            "symbolic-ref",
            "HEAD",
            &format!("refs/heads/{DEFAULT_GIT_BRANCH}"),
        ]),
        None,
    )?;
    if let Some(source_repo) = native_source_repo {
        source_blobs::copy_generated_git_blobs(source_repo, &temp_path, appended)?;
    }
    let mut index = ProjectionIndex::new(&temp_path, &index_path, parent_commit.as_deref())?;
    index.remember_verified_blobs(
        reused
            .iter()
            .flat_map(|commit| &commit.changes)
            .filter_map(|change| change.new_content.as_ref()),
    );
    let mut native_range: Option<NativeRangeState> = None;
    if parent_commit.is_none() && appended.is_empty() {
        let tree = index.tree()?;
        parent_commit = Some(git_commit_tree(
            &temp_path,
            &tree,
            None,
            "Empty Scope projection\n",
        )?);
    }

    for projected in appended {
        if let Some(range) =
            native_range.take_if(|range| range.logical_commit_id != projected.logical_commit_id)
        {
            finish_native_range(&temp_path, &index, range)?;
        }

        index.apply(&projected.changes, &load_content)?;

        match &projected.materialization {
            ProjectionMaterialization::Generate => {
                if let Some(range) = native_range.take() {
                    finish_native_range(&temp_path, &index, range)?;
                }
                let tree = index.tree()?;
                let message = format!("{}\n", projected.message);
                parent_commit = Some(git_commit_tree(
                    &temp_path,
                    &tree,
                    parent_commit.as_deref(),
                    &message,
                )?);
            }
            ProjectionMaterialization::PreserveGitCommit {
                oid,
                parent_oids,
                tree_oid,
            } => {
                let source_repo = native_source_repo.ok_or_else(|| {
                    ApiError::internal_message(
                        "native public projection commit requires canonical Git storage",
                    )
                })?;
                if oid != &projected.projected_id {
                    return Err(ApiError::internal_message(
                        "native public projection identity does not match projected identity",
                    ));
                }
                let range = if let Some(range) = native_range.as_mut() {
                    range
                } else {
                    let base_oid = parent_commit
                        .as_deref()
                        .map(str::trim)
                        .ok_or_else(|| {
                            ApiError::internal_message(
                                "native public projection range requires an existing public base",
                            )
                        })?
                        .to_string();
                    native_range.insert(NativeRangeState {
                        logical_commit_id: projected.logical_commit_id.clone(),
                        base_oid,
                        seen_oids: BTreeSet::new(),
                        head_oid: oid.clone(),
                    })
                };
                copy_and_verify_native_commit(
                    source_repo,
                    &temp_path,
                    &range.base_oid,
                    &range.seen_oids,
                    oid,
                    parent_oids,
                    tree_oid,
                )?;
                range.seen_oids.insert(oid.clone());
                range.head_oid.clone_from(oid);
                parent_commit = Some(oid.clone());
            }
        }
    }

    if let Some(range) = native_range.take() {
        finish_native_range(&temp_path, &index, range)?;
    }

    let commit = parent_commit.ok_or_else(|| ApiError::internal_message("missing Git commit"))?;
    if let Some(expected_head) = expected_head
        && commit.trim() != expected_head
    {
        return Err(ApiError::internal_message(format!(
            "materialized projection head {} does not match canonical identity {expected_head}",
            commit.trim()
        )));
    }
    git_command_output(
        Command::new("git")
            .arg("--git-dir")
            .arg(&temp_path)
            .arg("update-ref")
            .arg(format!("refs/heads/{DEFAULT_GIT_BRANCH}"))
            .arg(commit.trim()),
        None,
    )?;

    tracing::info!(
        reused_commits = reused.len(),
        materialized_commits = appended.len(),
        blob_bytes_loaded = index.loaded_bytes,
        blobs_written = index.written_blobs_count,
        "Git projection build completed"
    );
    match fs::rename(&temp_path, &repo_path) {
        Ok(()) => Ok(repo_path),
        Err(error) if repo_path.exists() => {
            crate::git::storage::discard_dir(&temp_path);
            tracing::debug!(%error, path = %repo_path.display(), "using concurrently-created Git projection cache");
            Ok(repo_path)
        }
        Err(error) => Err(ApiError::internal(error)),
    }
}

struct NativeRangeState {
    logical_commit_id: String,
    base_oid: String,
    seen_oids: BTreeSet<String>,
    head_oid: String,
}

fn copy_and_verify_native_commit(
    source_repo: &FsPath,
    target_repo: &FsPath,
    range_base_oid: &str,
    seen_oids: &BTreeSet<String>,
    oid: &str,
    expected_parent_oids: &[String],
    expected_tree_oid: &str,
) -> Result<(), ApiError> {
    let actual_tree_oid = git_object_field(source_repo, oid, "%T")?;
    if actual_tree_oid != expected_tree_oid {
        return Err(ApiError::internal_message(format!(
            "native public commit {oid} tree does not match persisted provenance"
        )));
    }
    let actual_parent_oids = git_object_field(source_repo, oid, "%P")?
        .split_whitespace()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    if actual_parent_oids != expected_parent_oids {
        return Err(ApiError::internal_message(format!(
            "native public commit {oid} parents do not match persisted provenance"
        )));
    }
    for parent_oid in expected_parent_oids {
        if seen_oids.contains(parent_oid) {
            continue;
        }
        let parent_is_public = git_contains_commit(
            target_repo,
            parent_oid,
            range_base_oid,
            &format!("checking native parent {parent_oid} against public base {range_base_oid}"),
        )
        .map_err(|error| ApiError::internal_message(error.operator_diagnostic()))?;
        if parent_is_public {
            continue;
        }
        return Err(ApiError::internal_message(format!(
            "native public commit {oid} reaches a parent outside public history"
        )));
    }

    let mut revisions = format!("{oid}\n");
    for parent_oid in expected_parent_oids {
        revisions.push('^');
        revisions.push_str(parent_oid);
        revisions.push('\n');
    }
    let pack = git_process_output(
        Command::new("git").arg("--git-dir").arg(source_repo).args([
            "pack-objects",
            "--revs",
            "--stdout",
            "--thin",
        ]),
        Some(revisions.into_bytes()),
        ProcessLimits::new(RuntimeBudgets::default_git_pack_processing_timeout()),
    )?;
    if !pack.status.success() {
        return Err(ApiError::infrastructure_unavailable(format!(
            "packing native public commit {oid}: {}",
            truncated_git_stderr(&pack.stderr)
        )));
    }
    let indexed = git_process_output(
        Command::new("git").arg("--git-dir").arg(target_repo).args([
            "index-pack",
            "--stdin",
            "--fix-thin",
        ]),
        Some(pack.stdout),
        ProcessLimits::new(RuntimeBudgets::default_git_pack_processing_timeout()),
    )?;
    if !indexed.status.success() {
        return Err(ApiError::infrastructure_unavailable(format!(
            "indexing native public commit {oid}: {}",
            truncated_git_stderr(&indexed.stderr)
        )));
    }
    Ok(())
}

fn finish_native_range(
    repo_path: &FsPath,
    index: &ProjectionIndex,
    range: NativeRangeState,
) -> Result<(), ApiError> {
    if !git_is_ancestor(
        repo_path,
        &range.base_oid,
        &range.head_oid,
        "checking native public range ancestry",
    )? {
        return Err(ApiError::internal_message(format!(
            "native public range {} does not descend from current public main",
            range.logical_commit_id
        )));
    }
    let expected_tree_oid = index.tree()?;
    let actual_tree_oid = git_object_field(repo_path, &range.head_oid, "%T")?;
    if actual_tree_oid != expected_tree_oid {
        return Err(ApiError::internal_message(format!(
            "native public range {} does not match the projected public tree",
            range.logical_commit_id
        )));
    }
    Ok(())
}

pub(super) fn git_object_field(
    repo_path: &FsPath,
    oid: &str,
    format: &str,
) -> Result<String, ApiError> {
    let output = git_command_output(
        Command::new("git")
            .arg("--git-dir")
            .arg(repo_path)
            .arg("show")
            .arg("--no-patch")
            .arg(format!("--format={format}"))
            .arg(oid),
        None,
    )?;
    String::from_utf8(output)
        .map_err(ApiError::bad_request)
        .map(|value| value.trim().to_string())
}
