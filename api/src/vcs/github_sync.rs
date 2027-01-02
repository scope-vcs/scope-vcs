use super::{
    access::{self, NativeWriter},
    git_bridge::GitPushChange,
    git_export::{ExportedRepo, ZoneSeqs},
    github_export,
    objects::Uploads,
    requests, write,
};
use crate::{
    error::ApiError,
    git::github_main::{GitHubCommit, GitHubMainRepo, TreeMerge},
    github::push::{GITHUB_MAIN_REF, GitHubFetchFailure, GitHubPushRemote, MAX_MAIN_FETCH_BYTES},
    runtime_budgets::GitHubMainSyncTurn,
    state::AppState,
};
use scope_domain::{
    github::{
        connection::GitHubConnection,
        main_sync::{
            GITHUB_MAIN_COMMIT_UNREADABLE_MESSAGE, GITHUB_MAIN_DELETED_MESSAGE,
            GITHUB_MAIN_IMPORT_CHANGE, GITHUB_MAIN_LFS_MESSAGE, GITHUB_MAIN_MERGE_CHANGE,
            GITHUB_MAIN_MISSING_MESSAGE, GITHUB_MAIN_REWRITTEN_MESSAGE,
            GITHUB_MAIN_UNRELATED_MESSAGE, github_change_author, github_unmergeable_message,
        },
    },
    repository::RepoRecord,
};
use scope_postgres::db::{
    GitHubMainClaim, GitHubMainLanding, NativeAnchorQuery, NativeAnchorScope, NativeGitAnchor,
    NativeMainPosition,
};
use scope_product_analytics::EventSource;
use scope_vcs::{NativeRequestRevisionRequest, WriteTarget};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

mod import;
mod protected_files;

const MAX_CHANGES_PER_TURN: usize = 100;

pub(crate) enum MainSyncStop {
    Paused(String),
    ClaimLost,
    Failed(ApiError),
}

impl From<ApiError> for MainSyncStop {
    fn from(error: ApiError) -> Self {
        Self::Failed(error)
    }
}

impl From<scope_postgres::error::PostgresError> for MainSyncStop {
    fn from(error: scope_postgres::error::PostgresError) -> Self {
        Self::Failed(error.into())
    }
}

pub(crate) enum MainSyncOutcome {
    Settled,
    MoreToBringIn,
    Conflicted(Box<GitHubConflict>),
}

pub(crate) struct GitHubConflict {
    pub(crate) git_oid: String,
    pub(crate) paths: Vec<String>,
    base: ZoneSeqs,
    change: GitPushChange,
}

struct Fetched {
    exported: ExportedRepo,
    github: String,
}

struct Known {
    position: NativeMainPosition,
    oid: String,
}

impl From<&NativeGitAnchor> for Known {
    fn from(anchor: &NativeGitAnchor) -> Self {
        Self {
            position: NativeMainPosition {
                zone_seqs: anchor.zone_seqs.clone(),
                repo_seq: anchor.repo_seq,
            },
            oid: anchor.git_oid.clone(),
        }
    }
}

enum Step {
    Settled,
    Link,
    Import,
    Replay { from: String, commits: Vec<String> },
    AlreadyMerged,
    Merge { head: String, tree: String },
    Conflict(Box<GitHubConflict>),
}

struct Comparison {
    repo: PathBuf,
    timeout: std::time::Duration,
    lfs_search_timeout: std::time::Duration,
    anchor: Option<Known>,
    states: Vec<Known>,
    head: Option<String>,
    unpublished_merge: Option<String>,
    floors: ZoneSeqs,
    github: String,
}

impl Comparison {
    fn git(&self) -> GitHubMainRepo<'_> {
        GitHubMainRepo {
            path: &self.repo,
            timeout: self.timeout,
        }
    }

    fn step(self) -> Result<Step, MainSyncStop> {
        let git = self.git();
        let github_tree = git.tree(&self.github)?;
        let scope_uses_lfs = match &self.head {
            Some(head) => git.uses_lfs(head, self.lfs_search_timeout)?,
            None => false,
        };
        if !scope_uses_lfs && git.uses_lfs(&self.github, self.lfs_search_timeout)? {
            return Err(MainSyncStop::Paused(GITHUB_MAIN_LFS_MESSAGE.to_string()));
        }
        let Some(head) = &self.head else {
            return Ok(Step::Import);
        };
        let anchor = match &self.anchor {
            Some(anchor)
                if git.contains(&self.github, &anchor.oid)?
                    && git.keeps(&self.github, self.unpublished_merge.as_deref())? =>
            {
                anchor
            }
            unshared => {
                if git.tree(head)? == github_tree {
                    return Ok(Step::Link);
                }
                return Err(MainSyncStop::Paused(String::from(match unshared {
                    Some(_) => GITHUB_MAIN_REWRITTEN_MESSAGE,
                    None => GITHUB_MAIN_UNRELATED_MESSAGE,
                })));
            }
        };
        let on_github = git.commits(&anchor.oid, &self.github)?;
        let shared = self
            .states
            .iter()
            .rfind(|state| on_github.contains(&state.oid))
            .unwrap_or(anchor);
        if git.contains(head, &self.github)? {
            return Ok(Step::Settled);
        }
        if *head == shared.oid {
            return Ok(Step::Replay {
                from: shared.oid.clone(),
                commits: git.first_parent_commits(&shared.oid, &self.github)?,
            });
        }
        let TreeMerge { tree, conflicts } = git.merge(head, &self.github)?;
        if conflicts.is_empty() {
            return Ok(match git.tree(head)? == tree {
                true => Step::AlreadyMerged,
                false => Step::Merge {
                    head: head.clone(),
                    tree,
                },
            });
        }
        let (base, change) = self
            .github_version(shared, head, &conflicts)?
            .ok_or_else(|| MainSyncStop::Paused(github_unmergeable_message(&conflicts)))?;
        let change = self.without_settled_protected_files(head, change)?;
        if change.ops.is_empty() {
            return Err(MainSyncStop::Paused(github_unmergeable_message(&conflicts)));
        }
        Ok(Step::Conflict(Box::new(GitHubConflict {
            git_oid: self.github.clone(),
            paths: conflicts,
            base,
            change,
        })))
    }

    fn github_version(
        &self,
        shared: &Known,
        head: &str,
        conflicts: &[String],
    ) -> Result<Option<(ZoneSeqs, GitPushChange)>, ApiError> {
        let git = self.git();
        let merge_base = git.merge_base(head, &self.github)?;
        if merge_base != shared.oid
            && let Some(state) = self.first_state_with(&merge_base)?
            && let Some(base) = self.unpruned(&state.position)
        {
            let merged = git.merge(&state.oid, &self.github)?;
            if merged.conflicts.is_empty() {
                let message = GITHUB_MAIN_MERGE_CHANGE.to_string();
                let change = git.change(Some(&state.oid), &merged.tree, message)?;
                return Ok(Some((base, change)));
            }
        }
        let Some(base) = self.unpruned(&shared.position) else {
            return Ok(None);
        };
        let message = GITHUB_MAIN_MERGE_CHANGE.to_string();
        let change = git.change(Some(&shared.oid), &self.github, message)?;
        let changed = change
            .ops
            .iter()
            .map(|op| op.path().as_str().trim_start_matches('/'))
            .collect::<BTreeSet<_>>();
        let missing = git
            .changed_paths(&merge_base, &self.github)?
            .iter()
            .chain(conflicts)
            .any(|path| !changed.contains(path.as_str()));
        Ok((!missing).then_some((base, change)))
    }

    fn first_state_with(&self, commit: &str) -> Result<Option<&Known>, ApiError> {
        for state in &self.states {
            if self.git().contains(&state.oid, commit)? {
                return Ok(Some(state));
            }
        }
        Ok(None)
    }

    fn unpruned(&self, position: &NativeMainPosition) -> Option<ZoneSeqs> {
        self.floors
            .iter()
            .map(|(zone, floor)| {
                let seq = position.zone_seqs.get(zone).copied().unwrap_or(0);
                (*floor == 0 || seq > *floor).then(|| (zone.clone(), seq))
            })
            .collect()
    }
}

pub(crate) struct GitHubMainSyncer<'a> {
    state: &'a AppState,
    record: &'a RepoRecord,
    connection: &'a GitHubConnection,
    claim_token: &'a str,
    writer: NativeWriter,
    can_import_tools: bool,
}

impl<'a> GitHubMainSyncer<'a> {
    pub(crate) async fn new(
        state: &'a AppState,
        record: &'a RepoRecord,
        connection: &'a GitHubConnection,
        (claim_token, sync): (&'a str, &scope_domain::github::main_sync::GitHubMainSync),
    ) -> Result<Self, ApiError> {
        let views = state
            .metadata
            .repositories()
            .current_repository_views(&record.id)
            .await?;
        let mut writer = access::writer_for_user(
            state,
            sync.enabled_by.clone(),
            &record.owner_handle,
            &record.name,
            views.full(),
        )
        .await?;
        if writer.main_target == WriteTarget::OwnerMain {
            writer.main_target = WriteTarget::Main;
        }
        let can_import_tools = writer.main_target == WriteTarget::FirstMain
            && sync.ends_after_import
            && sync.enabled_by == record.owner_user_id
            && connection.connected_by.as_ref() == Some(&sync.enabled_by)
            && connection.is_connected_to(sync.github_repository_id)
            && writer.repo.repo_config.files.default == *views.full_only_zone()
            && writer.repo.repo_config.files.rules.is_empty();
        if can_import_tools && sync.preserve_agent_tools {
            writer.main_target = WriteTarget::FirstPrivateImport;
        }
        Ok(Self {
            state,
            record,
            connection,
            claim_token,
            writer,
            can_import_tools,
        })
    }

    fn claim(&self) -> GitHubMainClaim<'_> {
        GitHubMainClaim {
            repo_id: &self.record.id,
            incarnation_id: &self.record.incarnation_id,
            github_repository_id: self.connection.github_repository_id,
            claim_token: self.claim_token,
        }
    }

    pub(crate) async fn run(
        &self,
        remote: GitHubPushRemote,
        turn: &mut GitHubMainSyncTurn,
    ) -> Result<MainSyncOutcome, MainSyncStop> {
        let github_id = self.connection.github_repository_id;
        let target = self.claim().target(NativeAnchorScope::GitHub(github_id));
        let anchor = self
            .state
            .metadata
            .native_vcs()
            .git_anchors(target, NativeAnchorQuery::default())
            .await?
            .chain
            .first()
            .map(Known::from);
        let exported = github_export::export_main(self.state, self.record, github_id).await?;
        let scope_is_empty = exported.main_oid().is_none();
        let fetched = self.fetch(exported, anchor.as_ref(), remote);
        let Some(fetched) = turn.lend_during(fetched).await? else {
            return match (anchor, scope_is_empty) {
                (Some(_), _) => Err(MainSyncStop::Paused(
                    GITHUB_MAIN_DELETED_MESSAGE.to_string(),
                )),
                (None, true) => Err(MainSyncStop::Paused(
                    GITHUB_MAIN_MISSING_MESSAGE.to_string(),
                )),
                (None, false) => Ok(MainSyncOutcome::Settled),
            };
        };
        let store = self.state.metadata.native_vcs();
        let repo = (self.record.id.as_str(), self.record.incarnation_id.as_str());
        let unpublished_merge = store.unpublished_github_merge(repo, github_id).await?;
        if unpublished_merge.is_none()
            && anchor
                .as_ref()
                .is_some_and(|anchor| anchor.oid == fetched.github)
        {
            return Ok(MainSyncOutcome::Settled);
        }
        let head = NativeMainPosition {
            zone_seqs: fetched.exported.zone_heads.clone(),
            repo_seq: fetched.exported.head_repo_seq,
        };
        let step = self.compare(&fetched, anchor, unpublished_merge).await?;
        let repo = fetched.exported.as_ref();
        self.apply(repo, step, head, &fetched.github).await
    }

    async fn fetch(
        &self,
        mut exported: ExportedRepo,
        anchor: Option<&Known>,
        remote: GitHubPushRemote,
    ) -> Result<Option<Fetched>, ApiError> {
        let through = exported.main_states.last().map(|(_, seq, _)| *seq);
        let mut parents = self
            .state
            .metadata
            .native_vcs()
            .github_merge_parents(
                (&self.record.id, &self.record.incarnation_id),
                self.connection.github_repository_id,
                self.writer.repo.view.as_str(),
                through,
            )
            .await?;
        let timeout = self.state.runtime_budgets.git_command_timeout();
        let shared = anchor.map(|anchor| anchor.oid.clone());
        crate::git::run_blocking(move || {
            let unavailable = |error: String| {
                ApiError::upstream_unavailable("Scope could not read GitHub main.", error)
            };
            let found =
                remote.fetch_main(exported.as_ref(), shared.as_deref(), MAX_MAIN_FETCH_BYTES);
            if !found.map_err(|failure| match failure {
                GitHubFetchFailure::TooLarge(message) => ApiError::payload_too_large(message),
                GitHubFetchFailure::Failed(error) => unavailable(error),
            })? {
                return Ok(None);
            }
            if !parents.is_empty() {
                remote
                    .fetch_merge_parents(exported.as_ref(), &mut parents)
                    .map_err(unavailable)?;
                exported.attach_merge_parents(&parents, timeout)?;
            }
            let git = GitHubMainRepo {
                path: exported.as_ref(),
                timeout,
            };
            let github = git.commit_oid(GITHUB_MAIN_REF)?;
            Ok(Some(Fetched { exported, github }))
        })
        .await
    }

    async fn compare(
        &self,
        fetched: &Fetched,
        anchor: Option<Known>,
        unpublished_merge: Option<String>,
    ) -> Result<Step, MainSyncStop> {
        let exported = &fetched.exported;
        let floors = self
            .state
            .metadata
            .native_vcs()
            .zone_heads(&self.record.id, &self.writer.repo.zones)
            .await?
            .into_iter()
            .map(|(zone, head)| (zone, head.history_floor_seq))
            .collect();
        let comparison = Comparison {
            repo: exported.as_ref().to_path_buf(),
            timeout: self.state.runtime_budgets.git_command_timeout(),
            lfs_search_timeout: self.state.runtime_budgets.lfs_search_timeout(),
            anchor,
            states: exported
                .main_states
                .iter()
                .map(|(zone_seqs, repo_seq, oid)| Known {
                    position: NativeMainPosition {
                        zone_seqs: zone_seqs.clone(),
                        repo_seq: *repo_seq,
                    },
                    oid: oid.clone(),
                })
                .collect(),
            head: exported.main_oid().cloned(),
            unpublished_merge,
            floors,
            github: fetched.github.clone(),
        };
        crate::git::run_blocking(move || Ok(comparison.step())).await?
    }

    async fn apply(
        &self,
        repo: &Path,
        step: Step,
        head: NativeMainPosition,
        github: &str,
    ) -> Result<MainSyncOutcome, MainSyncStop> {
        let merge_parent = GitHubMainLanding::MergeParent { git_oid: github };
        match step {
            Step::Settled => {}
            Step::Conflict(conflict) => return Ok(MainSyncOutcome::Conflicted(conflict)),
            Step::AlreadyMerged => self.link(&head, merge_parent).await?,
            Step::Link => {
                let commit = self.readable_commit(repo, github).await?;
                let landing = GitHubMainLanding::Anchor {
                    git_oid: github,
                    commit_object: &commit.object,
                    full_view: None,
                    history_rewritten: true,
                };
                self.link(&head, landing).await?;
            }
            Step::Import => {
                let commit = self.readable_commit(repo, github).await?;
                let files = self.import_files(repo, github).await?;
                let landing = GitHubMainLanding::Anchor {
                    git_oid: github,
                    commit_object: &commit.object,
                    full_view: Some(self.writer.repo.view.as_str()),
                    history_rewritten: false,
                };
                let destination = (self.claim(), &head.zone_seqs, landing);
                write::commit_github_main(
                    self.state,
                    &self.writer,
                    GITHUB_MAIN_IMPORT_CHANGE.to_string(),
                    files,
                    destination,
                )
                .await?
                .ok_or(MainSyncStop::ClaimLost)?;
            }
            Step::Merge {
                head: head_oid,
                tree,
            } => {
                let message = GITHUB_MAIN_MERGE_CHANGE.to_string();
                let change = self.read(repo, Some(head_oid), &tree, message).await?;
                let author = self.writer.author_id.clone();
                self.commit(author, change, &head, merge_parent).await?;
            }
            Step::Replay { from, mut commits } => {
                let more = commits.len() > MAX_CHANGES_PER_TURN;
                commits.truncate(MAX_CHANGES_PER_TURN);
                let landed = self.replay(repo, from.clone(), commits, head).await?;
                if landed == from || (!more && landed != github) {
                    return Err(MainSyncStop::Paused(
                        GITHUB_MAIN_COMMIT_UNREADABLE_MESSAGE.to_string(),
                    ));
                }
                if more {
                    return Ok(MainSyncOutcome::MoreToBringIn);
                }
            }
        }
        Ok(MainSyncOutcome::Settled)
    }

    async fn replay(
        &self,
        repo: &Path,
        mut from: String,
        commits: Vec<String>,
        mut head: NativeMainPosition,
    ) -> Result<String, MainSyncStop> {
        for oid in commits {
            let Some(commit) = self.read_commit(repo, &oid).await? else {
                continue;
            };
            let change = self.read(repo, Some(from), &oid, commit.message).await?;
            let landing = GitHubMainLanding::Anchor {
                git_oid: &oid,
                commit_object: &commit.object,
                full_view: None,
                history_rewritten: false,
            };
            if change.ops.is_empty() {
                self.link(&head, landing).await?;
            } else {
                let author = github_change_author(&commit.author);
                head = self.commit(author, change, &head, landing).await?;
            }
            from = oid;
        }
        Ok(from)
    }

    async fn read_commit(&self, repo: &Path, oid: &str) -> Result<Option<GitHubCommit>, ApiError> {
        let (repo, oid) = (repo.to_path_buf(), oid.to_string());
        let timeout = self.state.runtime_budgets.git_command_timeout();
        crate::git::run_blocking(move || {
            GitHubMainRepo {
                path: &repo,
                timeout,
            }
            .commit(&oid)
        })
        .await
    }

    async fn readable_commit(&self, repo: &Path, oid: &str) -> Result<GitHubCommit, MainSyncStop> {
        self.read_commit(repo, oid)
            .await?
            .ok_or(MainSyncStop::Paused(
                GITHUB_MAIN_COMMIT_UNREADABLE_MESSAGE.to_string(),
            ))
    }

    async fn read(
        &self,
        repo: &Path,
        old: Option<String>,
        new: &str,
        message: String,
    ) -> Result<GitPushChange, ApiError> {
        let (repo, new) = (repo.to_path_buf(), new.to_string());
        let timeout = self.state.runtime_budgets.git_command_timeout();
        crate::git::run_blocking(move || {
            GitHubMainRepo {
                path: &repo,
                timeout,
            }
            .change(old.as_deref(), &new, message)
        })
        .await
    }

    async fn commit(
        &self,
        author_id: String,
        change: GitPushChange,
        expected: &NativeMainPosition,
        landing: GitHubMainLanding<'_>,
    ) -> Result<NativeMainPosition, MainSyncStop> {
        if let Some(refusal) = self.file_refusal(self.writer.main_target, &change.ops) {
            return Err(MainSyncStop::Paused(refusal));
        }
        let writer = NativeWriter {
            repo: self.writer.repo.clone(),
            author_id,
            main_target: self.writer.main_target,
        };
        let mut files = write::GitHubFiles::default();
        files
            .stage(
                self.state,
                &writer,
                change.ops,
                Uploads::verify(change.uploads)?,
            )
            .await?;
        let destination = (self.claim(), &expected.zone_seqs, landing);
        write::commit_github_main(self.state, &writer, change.message, files, destination)
            .await?
            .ok_or(MainSyncStop::ClaimLost)
    }

    async fn link(
        &self,
        at: &NativeMainPosition,
        landing: GitHubMainLanding<'_>,
    ) -> Result<(), MainSyncStop> {
        let now = crate::persistence::unix_now()?;
        let store = self.state.metadata.native_vcs();
        match store
            .link_github_main(self.claim(), at, landing, now)
            .await?
        {
            true => Ok(()),
            false => Err(MainSyncStop::ClaimLost),
        }
    }

    pub(crate) fn conflict_refusal(&self, conflict: &GitHubConflict) -> Option<String> {
        let repo = &self.writer.repo;
        self.file_refusal(WriteTarget::Request, &conflict.change.ops)
            .or_else(|| {
                write::zone_ops(&repo.repo_config, &repo.view, &conflict.change.ops)
                    .err()
                    .map(ApiError::into_public_message)
            })
    }

    pub(crate) async fn upload_conflict(
        &self,
        request_id: &str,
        conflict: GitHubConflict,
    ) -> Result<(), ApiError> {
        let repo = &self.writer.repo;
        let author = access::request_author_for_user(
            self.state,
            self.writer.author_id.clone(),
            (&self.record.owner_handle, &self.record.name, &repo.view),
            request_id,
        )
        .await?;
        let body = NativeRequestRevisionRequest {
            base_zone_seqs: conflict.base,
            ops: conflict.change.ops,
            uploaded_objects: conflict.change.uploads,
            message: conflict.change.message,
            expected_incarnation_id: Some(repo.incarnation_id.clone()),
            expected_base_version: None,
            base_revision_id: None,
            expected_head_oid: None,
        };
        requests::upload_revision(self.state, author, (body, None, true), EventSource::Api)
            .await
            .map(drop)
    }
}
