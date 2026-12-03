use crate::{
    error::ApiError,
    git::{
        cache::{GitDerivedCacheNamespace, GitRepoHandle},
        command::git_command_output,
        content::source_content_bytes_from_repo,
    },
    state::AppState,
};
use scope_domain::{
    content_ref::ContentRef,
    projection::{Projection, ProjectionMaterialization},
    repository::RepositoryIncarnation,
    views::{ViewId, Views, ZoneId},
};
use scope_git::DEFAULT_GIT_BRANCH;
use sha1::{Digest, Sha1};
use std::{
    path::{Path as FsPath, PathBuf},
    process::Command,
    sync::atomic::AtomicU64,
};

mod build;
mod index;
mod preflight;
mod source_blobs;
pub(crate) use build::{
    ProjectionExtension, extend_projection_repo, projection_bare_repo_with_loader,
};
pub(crate) use preflight::VerifiedProjections;

const PROJECTION_CACHE_SEMANTICS_VERSION: &str = "shared-projection-labels-v5-head-oid-own-objects";
static PROJECTION_CACHE_ATTEMPT: AtomicU64 = AtomicU64::new(1);

pub(crate) async fn projection_bare_repo_for_state(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    views: &Views,
    projection: &Projection,
    git_head: Option<&scope_domain::repository::git::GitHead>,
) -> Result<GitRepoHandle, ApiError> {
    let canonical_repo = if let Some(head) = git_head {
        Some(
            state
                .repository_engine
                .materialize_repository(state, incarnation, head)
                .await?,
        )
    } else {
        if projection_requires_raw_source(projection) {
            return Err(ApiError::internal_message(
                "Git-backed projection requires a canonical Git head",
            ));
        }
        None
    };
    let cache_root = state.repository_engine.cache_root().to_path_buf();
    let labels = view_labels(views, &projection.view_key);
    let commit_oids = scope_git::projection_commit_oids(projection).map_err(ApiError::internal)?;
    let cache_key = projection_cache_key_for_head(
        incarnation,
        &projection.repo_id,
        &labels,
        commit_oids.last().map(String::as_str),
    );
    let repo_path = cache_root.join(format!("{cache_key}.git"));
    let repo_path_for_ready = repo_path.clone();
    let is_ready = move || projection_cache_is_ready(&repo_path_for_ready);
    let state_for_build = state.clone();
    let incarnation_for_build = incarnation.clone();
    let projection_for_build = projection.clone();
    let cache_root_for_build = cache_root.clone();
    state
        .repository_engine
        .materialize_derived(
            incarnation,
            GitDerivedCacheNamespace::Projection,
            cache_key,
            &repo_path,
            is_ready,
            move || async move {
                let permit = state_for_build
                    .runtime_budgets
                    .admit_git_materialization()
                    .await?;
                let state = state_for_build.clone();
                let parent_span = tracing::Span::current();
                tokio::task::spawn_blocking(move || {
                    let _entered = parent_span.enter();
                    let _permit = permit;
                    let projection = IdentifiedProjection {
                        projection: &projection_for_build,
                        commit_oids,
                    };
                    let prefix = cached_projection_prefix(
                        &state.repository_engine,
                        &incarnation_for_build,
                        &labels,
                        &projection,
                        None,
                    )?;
                    let canonical_path = canonical_repo.as_deref();
                    projection_bare_repo_with_loader(
                        &cache_root_for_build,
                        &incarnation_for_build,
                        &labels,
                        &projection,
                        canonical_path,
                        prefix,
                        |blob| source_content_bytes_from_repo(&state, blob, canonical_path),
                    )
                    .map(|_| ())
                })
                .await
                .map_err(|error| {
                    ApiError::internal_message(format!(
                        "Git projection materialization task failed: {error}"
                    ))
                })?
            },
        )
        .await
}

pub(crate) fn cached_projection_repo(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    views: &Views,
    view: &ViewId,
    head_oid: Option<&str>,
) -> Result<Option<GitRepoHandle>, ApiError> {
    let labels = view_labels(views, view);
    let key =
        projection_cache_key_for_head(incarnation, incarnation.repository_id(), &labels, head_oid);
    let path = state
        .repository_engine
        .cache_root()
        .join(format!("{key}.git"));
    if !projection_cache_is_ready(&path) {
        return Ok(None);
    }
    let repo = state.repository_engine.lease_derived(path)?;
    Ok(projection_cache_is_ready(&repo).then_some(repo))
}

pub(crate) async fn intact_projection_repo(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    views: &Views,
    view: &ViewId,
    head_oid: &str,
) -> Result<Option<GitRepoHandle>, ApiError> {
    let Some(repo) = cached_projection_repo(state, incarnation, views, view, Some(head_oid))?
    else {
        return Ok(None);
    };
    let path = repo.to_path_buf();
    let head_oid = head_oid.to_string();
    let intact = crate::git::blocking::run({
        let path = path.clone();
        move || Ok(projection_cache_holds(&path, &head_oid))
    })
    .await?;
    if intact {
        return Ok(Some(repo));
    }
    drop(repo);
    tracing::warn!(path = %path.display(), "evicting a projection cache whose main does not resolve");
    evict_projection_cache(state, path).await;
    Ok(None)
}

pub(crate) async fn evict_projection_cache(state: &AppState, path: PathBuf) {
    let engine = state.repository_engine.clone();
    let evicted = crate::git::blocking::run(move || engine.evict_derived(&path).map(|_| ())).await;
    if let Err(error) = evicted {
        tracing::warn!(error = %error.operator_diagnostic(), "failed to evict a damaged projection cache");
    }
}

pub(crate) struct IdentifiedProjection<'a> {
    pub(crate) projection: &'a Projection,
    pub(crate) commit_oids: Vec<String>,
}

impl<'a> IdentifiedProjection<'a> {
    pub(crate) fn of(projection: &'a Projection) -> Result<Self, ApiError> {
        Ok(Self {
            projection,
            commit_oids: scope_git::projection_commit_oids(projection)
                .map_err(ApiError::internal)?,
        })
    }

    pub(crate) fn head_oid(&self) -> Option<&str> {
        self.commit_oids.last().map(String::as_str)
    }
}

fn projection_requires_raw_source(projection: &Projection) -> bool {
    projection.commits.iter().any(|commit| {
        matches!(
            commit.materialization,
            ProjectionMaterialization::PreserveGitCommit { .. }
        ) || commit.changes.iter().any(|change| {
            change
                .new_content
                .as_ref()
                .is_some_and(|blob| matches!(blob.content_ref, ContentRef::GitBlob { .. }))
        })
    })
}

fn projection_cache_is_ready(repo_path: &FsPath) -> bool {
    repo_path
        .join("refs")
        .join("heads")
        .join(DEFAULT_GIT_BRANCH)
        .is_file()
}

fn projection_cache_holds(repo_path: &FsPath, head_oid: &str) -> bool {
    let main = format!("refs/heads/{DEFAULT_GIT_BRANCH}");
    let Ok(checked) = git_command_output(
        Command::new("git")
            .arg("--git-dir")
            .arg(repo_path)
            .args(["cat-file", "--batch-check=%(objectname) %(objecttype)"]),
        Some(format!("{main}^{{commit}}\n{main}^{{tree}}\n").as_bytes()),
    ) else {
        return false;
    };
    let checked = String::from_utf8_lossy(&checked);
    let mut objects = checked.lines();
    objects.next() == Some(&format!("{head_oid} commit"))
        && objects.next().is_some_and(|tree| tree.ends_with(" tree"))
}

fn view_labels(views: &Views, view: &ViewId) -> Vec<ZoneId> {
    views.view_zones(view).into_iter().collect()
}

#[derive(Debug, PartialEq, Eq)]
struct ProjectionCacheKeys {
    by_commit_count: Vec<String>,
    latest: String,
}

fn projection_cache_keys(
    incarnation: &RepositoryIncarnation,
    projection: &Projection,
    labels: &[ZoneId],
) -> Result<ProjectionCacheKeys, ApiError> {
    let commit_oids = scope_git::projection_commit_oids(projection).map_err(ApiError::internal)?;
    let key_for_head = |head_oid| {
        projection_cache_key_for_head(incarnation, &projection.repo_id, labels, head_oid)
    };
    Ok(ProjectionCacheKeys {
        latest: key_for_head(commit_oids.last().map(String::as_str)),
        by_commit_count: std::iter::once(None)
            .chain(commit_oids.iter().map(|oid| Some(oid.as_str())))
            .map(key_for_head)
            .collect(),
    })
}

pub(crate) fn projection_cache_key_for_head(
    incarnation: &RepositoryIncarnation,
    repo_id: &str,
    labels: &[ZoneId],
    head_oid: Option<&str>,
) -> String {
    let mut hasher = Sha1::new();
    hash_field(
        &mut hasher,
        b"semantics",
        PROJECTION_CACHE_SEMANTICS_VERSION.as_bytes(),
    );
    hash_field(
        &mut hasher,
        b"incarnation",
        incarnation.incarnation_id().as_bytes(),
    );
    hash_field(&mut hasher, b"repo", repo_id.as_bytes());
    let mut labels = labels
        .iter()
        .map(|label| label.as_str().as_bytes())
        .collect::<Vec<_>>();
    labels.sort_unstable();
    labels.dedup();
    for label in labels {
        hash_field(&mut hasher, b"label", label);
    }
    hash_field(
        &mut hasher,
        b"head",
        head_oid.unwrap_or_default().as_bytes(),
    );
    hex::encode(hasher.finalize())
}

pub(crate) struct ProjectionPrefix {
    repo: PathBuf,
    _lease: Option<GitRepoHandle>,
    commits: usize,
}

fn cached_projection_prefix(
    engine: &std::sync::Arc<crate::git::repository_engine::RepositoryEngine>,
    incarnation: &RepositoryIncarnation,
    labels: &[ZoneId],
    identified: &IdentifiedProjection<'_>,
    verified_root: Option<&FsPath>,
) -> Result<Option<ProjectionPrefix>, ApiError> {
    let IdentifiedProjection {
        projection,
        commit_oids,
    } = identified;
    for count in (1..projection.commits.len()).rev() {
        if matches!(
            projection.commits[count - 1].materialization,
            ProjectionMaterialization::PreserveGitCommit { .. }
        ) && projection.commits[count - 1].logical_commit_id
            == projection.commits[count].logical_commit_id
        {
            continue;
        }
        let Some(head_oid) = commit_oids.get(count - 1) else {
            continue;
        };
        let name = format!(
            "{}.git",
            projection_cache_key_for_head(
                incarnation,
                &projection.repo_id,
                labels,
                Some(head_oid.as_str()),
            )
        );
        if let Some(root) = verified_root
            && projection_cache_is_ready(&root.join(&name))
        {
            return Ok(Some(ProjectionPrefix {
                repo: root.join(name),
                _lease: None,
                commits: count,
            }));
        }
        let path = engine.cache_root().join(name);
        if !projection_cache_is_ready(&path) {
            continue;
        }
        let repo = engine.lease_derived(path)?;
        if projection_cache_is_ready(&repo) && projection_cache_holds(&repo, head_oid) {
            return Ok(Some(ProjectionPrefix {
                repo: repo.to_path_buf(),
                _lease: Some(repo),
                commits: count,
            }));
        }
    }
    Ok(None)
}

pub(crate) fn hash_field(hasher: &mut Sha1, label: &[u8], value: &[u8]) {
    hasher.update((label.len() as u64).to_be_bytes());
    hasher.update(label);
    hasher.update((value.len() as u64).to_be_bytes());
    hasher.update(value);
}

fn git_commit_tree(
    repo_path: &FsPath,
    tree: &str,
    parent: Option<&str>,
    message: &str,
) -> Result<String, ApiError> {
    let mut command = Command::new("git");
    command
        .arg("--git-dir")
        .arg(repo_path)
        .arg("commit-tree")
        .arg(tree)
        .env("GIT_AUTHOR_NAME", "Scope")
        .env("GIT_AUTHOR_EMAIL", "scope@example.invalid")
        .env("GIT_AUTHOR_DATE", "2000-01-01T00:00:00Z")
        .env("GIT_COMMITTER_NAME", "Scope")
        .env("GIT_COMMITTER_EMAIL", "scope@example.invalid")
        .env("GIT_COMMITTER_DATE", "2000-01-01T00:00:00Z");
    if let Some(parent) = parent {
        command.arg("-p").arg(parent.trim());
    }
    let output = git_command_output(&mut command, Some(message.as_bytes()))?;
    String::from_utf8(output).map_err(ApiError::bad_request)
}

fn git_index_command(
    command: &mut Command,
    index_path: &FsPath,
    stdin: Option<&[u8]>,
) -> Result<Vec<u8>, ApiError> {
    command.env("GIT_INDEX_FILE", index_path);
    git_command_output(command, stdin)
}

#[cfg(test)]
mod tests;
