use super::{
    objects::ZoneObjects,
    storage::{self, Incarnation, StagedObjects},
    write::{random_change_id, unix_now},
};
use crate::{
    after_commit::AfterCommit,
    error::ApiError,
    git::{
        command::git_command_output_with_timeout, content::source_content_bytes,
        repository_git::RepositoryGit,
    },
    repo_events::RepoChangeReason,
    state::AppState,
};
use scope_domain::{
    content::{SYMLINK_GIT_FILE_MODE, SourceBlob},
    github::connection::GitHubConnectionStatus,
    policy::ScopePath,
    repository::{RepoLifecycleState, Repository, VcsBackend},
    requests::GitHubPushState,
    views::ZoneId,
};
use scope_postgres::db::{NativeAnchorSeed, NativeCommit, NativeGitImport, NativeZoneCommit};
use scope_vcs::{
    DeltaOp, FileMode, ObjectId, blob_id, is_canonical_file_path, is_reserved_workspace_path,
    policy_digest,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

const BACKFILL_MESSAGE: &str = "Import main from Git";
const BACKFILL_BATCH_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Default, Serialize)]
pub struct BackfillReport {
    pub repository: String,
    pub dry_run: bool,
    pub already_native: bool,
    pub files: usize,
    pub bytes: u64,
    pub zones: BTreeMap<String, usize>,
    pub change_id: Option<String>,
}

fn file_mode(path: &ScopePath, blob: &SourceBlob) -> Result<FileMode, ApiError> {
    match blob.git_file_mode.as_str() {
        "100644" => Ok(FileMode::Regular),
        "100755" => Ok(FileMode::Executable),
        SYMLINK_GIT_FILE_MODE => Ok(FileMode::Symlink),
        other => Err(ApiError::conflict(format!(
            "{path} has Git mode {other}, which native Scope VCS cannot store"
        ))),
    }
}

struct Import<'a> {
    state: &'a AppState,
    repo: &'a Repository,
    dry_run: bool,
    ops: BTreeMap<ZoneId, Vec<DeltaOp>>,
    batch: ZoneObjects,
    batch_bytes: u64,
    staged: StagedObjects,
    staged_ids: BTreeSet<(ZoneId, ObjectId)>,
}

impl Import<'_> {
    fn incarnation(&self) -> Incarnation<'_> {
        Incarnation {
            repo_id: &self.repo.record.id,
            incarnation_id: &self.repo.record.incarnation_id,
        }
    }

    async fn read(&self, blob: &SourceBlob) -> Result<Vec<u8>, ApiError> {
        let head = self
            .repo
            .git_head
            .as_ref()
            .map(|head| (self.repo.incarnation(), head));
        source_content_bytes(self.state, blob, head).await
    }

    async fn add(&mut self, path: &ScopePath, blob: &SourceBlob) -> Result<(), ApiError> {
        if !is_canonical_file_path(path) || is_reserved_workspace_path(path) {
            return Err(ApiError::conflict(format!(
                "{path} is not a path native Scope VCS can store"
            )));
        }
        let mode = file_mode(path, blob)?;
        let bytes = self.read(blob).await?;
        if bytes.len() as u64 != blob.size_bytes {
            return Err(ApiError::internal_message(format!(
                "{path} read back {} bytes but main records {}",
                bytes.len(),
                blob.size_bytes
            )));
        }
        let zone = self.repo.repo_config.label_for_path(path);
        let object_id = blob_id(&bytes);
        self.ops
            .entry(zone.clone())
            .or_default()
            .push(DeltaOp::Upsert {
                path: path.clone(),
                mode,
                object_id,
                size_bytes: blob.size_bytes,
            });
        if self.dry_run || !self.staged_ids.insert((zone.clone(), object_id)) {
            return Ok(());
        }
        self.batch_bytes = self.batch_bytes.saturating_add(blob.size_bytes);
        self.batch.entry(zone).or_default().insert(object_id, bytes);
        if self.batch_bytes >= BACKFILL_BATCH_BYTES {
            self.flush().await?;
        }
        Ok(())
    }

    async fn flush(&mut self) -> Result<(), ApiError> {
        if self.batch.is_empty() {
            return Ok(());
        }
        let batch = std::mem::take(&mut self.batch);
        self.batch_bytes = 0;
        let staged = storage::stage(self.state, self.incarnation(), batch).await?;
        self.staged.slabs.extend(staged.slabs);
        self.staged.objects.extend(staged.objects);
        Ok(())
    }

    async fn stage_all(&mut self) -> Result<(), ApiError> {
        for (path, blob) in &self.repo.live_files {
            self.add(path, blob).await?;
        }
        self.flush().await
    }

    fn commit(&mut self) -> Result<NativeCommit, ApiError> {
        let repo = self.repo;
        Ok(NativeCommit {
            repo_id: repo.record.id.clone(),
            incarnation_id: repo.record.incarnation_id.clone(),
            repo_config: repo.repo_config.clone(),
            change_id: random_change_id()?,
            author_id: repo.record.owner_user_id.clone(),
            message: BACKFILL_MESSAGE.to_string(),
            occurred_at_unix: unix_now()?,
            policy_digest: policy_digest(&repo.repo_config),
            zones: std::mem::take(&mut self.ops)
                .into_iter()
                .map(|(zone, ops)| NativeZoneCommit {
                    zone,
                    expected_head: 0,
                    history_base_seq: None,
                    ops,
                })
                .collect(),
            slabs: std::mem::take(&mut self.staged.slabs),
            objects: std::mem::take(&mut self.staged.objects),
            consume_ticket: None,
        })
    }
}

async fn github_main_at(
    state: &AppState,
    repo: &Repository,
    head_oid: &str,
) -> Result<Option<u64>, ApiError> {
    let repositories = state.metadata.repositories();
    let Some(connection) = repositories
        .github_connection(&repo.record.id)
        .await?
        .filter(|connection| connection.status == GitHubConnectionStatus::Connected)
    else {
        return Ok(None);
    };
    let id = connection.github_repository_id;
    let published = repositories
        .latest_github_main_push(&repo.record.id)
        .await?
        .is_some_and(|push| {
            push.state == GitHubPushState::Succeeded
                && push.target_oid.as_deref() == Some(head_oid)
                && push.destination.github_repository_id == id
        });
    Ok(published.then_some(id))
}

async fn read_commit(
    state: &AppState,
    repo: impl AsRef<std::path::Path> + Send + 'static,
    oid: String,
) -> Result<Option<String>, ApiError> {
    let timeout = state.runtime_budgets.git_command_timeout();
    crate::git::blocking::run(move || {
        let mut command = std::process::Command::new("git");
        command.arg("-C").arg(repo.as_ref());
        command.args(["cat-file", "commit", oid.as_str()]);
        let output = git_command_output_with_timeout(&mut command, None, timeout)
            .map_err(|_| ApiError::internal_message(format!("Git commit {oid} is unreadable")))?;
        Ok(String::from_utf8(output).ok())
    })
    .await
}

async fn anchor_seeds(
    state: &AppState,
    repo: &Repository,
) -> Result<Vec<NativeAnchorSeed>, ApiError> {
    let Some(head) = repo.git_head.as_ref() else {
        return Ok(Vec::new());
    };
    let git = RepositoryGit {
        incarnation: repo.incarnation(),
        content_version: repo.record.content_version,
        git_head: Some(head.clone()),
    };
    let views = repo.repo_config.views();
    let github = github_main_at(state, repo, &head.head_oid).await?;
    let mut seeds = Vec::new();
    for view in views.iter().map(|definition| &definition.id) {
        let full = views.is_full(view);
        let (source, oid) = if full {
            let engine = &state.repository_engine;
            let source = engine.materialize_repository(state, &git.incarnation, head);
            (source.await?, head.head_oid.clone())
        } else if let Some(oid) = git.view_head(state, view).await? {
            (git.view_repo_at(state, views, view, Some(&oid)).await?, oid)
        } else {
            continue;
        };
        let Some(commit_object) = read_commit(state, source, oid.clone()).await? else {
            tracing::warn!(view = %view, oid, "not anchoring a Git commit that is not UTF-8");
            continue;
        };
        seeds.push(NativeAnchorSeed {
            view_id: view.as_str().to_string(),
            zones: views.view_zones(view).into_iter().collect(),
            github_repository_id: github.filter(|_| full),
            git_oid: oid,
            commit_object,
        });
    }
    Ok(seeds)
}

pub async fn backfill_native(
    state: &AppState,
    owner: &str,
    name: &str,
    dry_run: bool,
) -> anyhow::Result<BackfillReport> {
    backfill(state, owner, name, dry_run)
        .await
        .map_err(|error| anyhow::anyhow!("{}", error.operator_diagnostic()))
}

pub(crate) async fn backfill(
    state: &AppState,
    owner: &str,
    name: &str,
    dry_run: bool,
) -> Result<BackfillReport, ApiError> {
    if !dry_run && !state.native_vcs_enabled {
        return Err(ApiError::bad_request(
            "native Scope VCS is not enabled on this server",
        ));
    }
    let repo = state
        .metadata
        .repositories()
        .repository(owner, name)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("repo {owner}/{name} not found")))?;
    let mut report = BackfillReport {
        repository: repo.record.id.clone(),
        dry_run,
        ..BackfillReport::default()
    };
    if repo.record.vcs_backend == VcsBackend::Native {
        report.already_native = true;
        return Ok(report);
    }
    if repo.record.lifecycle_state != RepoLifecycleState::Ready {
        return Err(ApiError::conflict(format!(
            "{} must be ready before it moves to native Scope VCS",
            repo.record.id
        )));
    }
    state
        .metadata
        .native_vcs()
        .check_git_import(&repo.record.id)
        .await?;
    let anchors = match dry_run {
        true => Vec::new(),
        false => anchor_seeds(state, &repo).await?,
    };
    let mut import = Import {
        state,
        repo: &repo,
        dry_run,
        ops: BTreeMap::new(),
        batch: ZoneObjects::new(),
        batch_bytes: 0,
        staged: StagedObjects::default(),
        staged_ids: BTreeSet::new(),
    };
    if let Err(error) = import.stage_all().await {
        storage::discard(state, &import.staged.slabs).await;
        return Err(error);
    }
    for (zone, ops) in &import.ops {
        report.zones.insert(zone.to_string(), ops.len());
        report.files += ops.len();
    }
    report.bytes = repo.live_files.values().map(|blob| blob.size_bytes).sum();
    if dry_run {
        return Ok(report);
    }
    let commit = import.commit()?;
    let change_id = commit.change_id;
    let slabs = commit.slabs.clone();
    let imported = state
        .metadata
        .native_vcs()
        .import_git_main(NativeGitImport {
            commit,
            git_head_oid: repo.git_head.as_ref().map(|head| head.head_oid.clone()),
            content_version: repo.record.content_version,
            anchors,
        })
        .await;
    let heads = match imported {
        Ok(heads) => heads,
        Err(error) => {
            storage::discard_unless_ambiguous(state, &slabs, &error).await;
            return Err(error.into());
        }
    };
    if let Ok(Some(version)) = state
        .metadata
        .native_vcs()
        .repository_change_version(&repo.record.id)
        .await
    {
        state.after_commit([AfterCommit::repo_change(
            &repo.incarnation(),
            version,
            RepoChangeReason::ConfigApplied,
        )]);
    }
    if !heads.is_empty() {
        report.change_id = Some(change_id.to_hex());
    }
    Ok(report)
}
