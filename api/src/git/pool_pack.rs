use crate::{
    error::ApiError,
    git::import::{
        PackedRevisions, StagedGitPack, best_effort_delete_staged_git_segment, pack_revisions,
    },
    persistence_ids::generate_prefixed_id,
    state::AppState,
};
use scope_domain::repository::{
    RepositoryIncarnation,
    git::{GitPoolPack, GitPoolPackOwner, GitPoolPackStorage},
};
use std::{
    fs,
    path::{Path as FsPath, PathBuf},
    time::Instant,
};

const MAX_INLINE_POOL_PACK_BYTES: u64 = 1024 * 1024;

pub(crate) struct StagedPoolPack {
    pub(crate) pack: GitPoolPack,
    pub(crate) local: LocalPoolPack,
}

pub(crate) enum LocalPoolPack {
    File(PoolPackFile),
    Segment(StagedGitPack),
}

pub(crate) struct PoolPackFile {
    _directory: tempfile::TempDir,
    pub(crate) pack: PathBuf,
}

pub(crate) struct PoolPackRevision {
    pub(crate) owner: GitPoolPackOwner,
    pub(crate) head_oid: String,
    pub(crate) prerequisites: Vec<String>,
}

pub(crate) struct RetainedLocalPack {
    path: PathBuf,
    _verified: Option<scope_storage::VerifiedGitPack>,
}

impl RetainedLocalPack {
    pub(crate) fn path(&self) -> &FsPath {
        &self.path
    }
}

impl StagedPoolPack {
    pub(crate) async fn discard(self, state: &AppState, repository_id: &str) {
        if let LocalPoolPack::Segment(staged) = self.local {
            best_effort_delete_staged_git_segment(state, repository_id, &staged.staged_segment)
                .await;
        }
    }

    pub(crate) async fn retain_local(
        &self,
        state: &AppState,
        incarnation: &RepositoryIncarnation,
    ) -> RetainedLocalPack {
        match &self.local {
            LocalPoolPack::File(file) => RetainedLocalPack {
                path: file.pack.clone(),
                _verified: None,
            },
            LocalPoolPack::Segment(staged) => match state
                .git_segment_store
                .promote_verified_pack(incarnation, &staged.staged_segment)
                .await
            {
                Ok(verified) => RetainedLocalPack {
                    path: verified.path().to_path_buf(),
                    _verified: Some(verified),
                },
                Err(error) => {
                    tracing::warn!(
                        error = %error,
                        pack_id = self.pack.id,
                        "committed pool pack was not retained in the verified cache"
                    );
                    RetainedLocalPack {
                        path: staged.staged_segment.local_pack_path().to_path_buf(),
                        _verified: None,
                    }
                }
            },
        }
    }

    pub(crate) async fn finish(self, state: &AppState) {
        if let LocalPoolPack::Segment(staged) = &self.local
            && let Err(error) = state
                .git_segment_store
                .delete_local(&staged.staged_segment)
                .await
        {
            tracing::warn!(
                pack_id = self.pack.id,
                error = %error,
                "committed pool pack local staging cleanup failed"
            );
        }
    }
}

pub(crate) async fn stage_pool_pack(
    state: &AppState,
    repository_id: &str,
    staging_repo: &FsPath,
    revision: PoolPackRevision,
) -> Result<StagedPoolPack, ApiError> {
    let started = Instant::now();
    let revisions = std::iter::once(revision.head_oid.clone())
        .chain(revision.prerequisites.iter().map(|oid| format!("^{oid}")))
        .collect::<Vec<_>>();
    let packed = pack_revisions(
        state,
        repository_id,
        staging_repo,
        &revisions,
        MAX_INLINE_POOL_PACK_BYTES,
    )
    .await?;
    let (id, bytes, storage, local) = match packed {
        PackedRevisions::Inline(pack) => {
            let id = generate_prefixed_id("git_pool_pack")?;
            let bytes = pack.len() as u64;
            let (file, sealed) = {
                let store = state.git_segment_store.clone();
                let staging_repo = staging_repo.to_path_buf();
                let repository_id = repository_id.to_string();
                let id = id.clone();
                crate::git::blocking::run(move || {
                    let file = write_pool_pack_file(&staging_repo, &pack)?;
                    let sealed = store
                        .seal_inline_pack(&repository_id, &id, pack)
                        .map_err(|error| ApiError::internal_message(error.to_string()))?;
                    Ok((file, sealed))
                })
                .await?
            };
            (
                id,
                bytes,
                GitPoolPackStorage::Inline { sealed },
                LocalPoolPack::File(file),
            )
        }
        PackedRevisions::Segment(staged) => {
            let segment = staged.staged_segment.segment.clone();
            (
                segment.segment_id.clone(),
                segment.plaintext_bytes,
                GitPoolPackStorage::Segment(segment),
                LocalPoolPack::Segment(*staged),
            )
        }
    };
    tracing::info!(
        repository_id,
        bytes,
        main = matches!(revision.owner, GitPoolPackOwner::Main { .. }),
        inline = matches!(storage, GitPoolPackStorage::Inline { .. }),
        duration_ms = started.elapsed().as_millis(),
        "pool pack staged"
    );
    Ok(StagedPoolPack {
        pack: GitPoolPack {
            id,
            owner: revision.owner,
            head_oid: revision.head_oid,
            prerequisites: revision.prerequisites,
            storage,
        },
        local,
    })
}

fn write_pool_pack_file(staging_repo: &FsPath, pack: &[u8]) -> Result<PoolPackFile, ApiError> {
    let parent = staging_repo
        .parent()
        .ok_or_else(|| ApiError::internal_message("staging repository has no parent"))?;
    let directory = tempfile::Builder::new()
        .prefix(".pool-pack-")
        .tempdir_in(parent)
        .map_err(ApiError::internal)?;
    let pack_directory = directory.path().join("pack");
    fs::create_dir(&pack_directory).map_err(ApiError::internal)?;
    let path = pack_directory.join("pool.pack");
    fs::write(&path, pack).map_err(ApiError::internal)?;
    Ok(PoolPackFile {
        _directory: directory,
        pack: path,
    })
}
