use super::{
    access::NativeRepo,
    objects::{self, Uploads},
    paths::{self, ZoneOps},
    revisions::{self, BaseSeqs, RevisionSide},
    storage,
};
use crate::{error::ApiError, state::AppState};
use scope_domain::{policy::ScopePath, repository::Repository, views::ViewId};
use scope_postgres::{
    db::{NativeCommit, NativeRequestUpload, NativeSlabWrite, NativeZoneCommit},
    error::PostgresError,
};
use scope_vcs::{ChangeId, DeltaOp, FileMode, UploadedObject, blob_id, native_revision_oid};
use sha2::{Digest, Sha256};

pub(crate) type SeedFiles<'a> = [(&'a str, &'a str)];

#[derive(Clone, Debug)]
pub(crate) struct SeedBase {
    pub(crate) seqs: BaseSeqs,
    pub(crate) main_oid: String,
}

pub(crate) struct SeedRevision {
    pub(crate) head_oid: String,
    pub(crate) upload: NativeRequestUpload,
}

pub(crate) struct SeedCommit<'a> {
    pub(crate) id: &'a str,
    pub(crate) message: &'a str,
    pub(crate) occurred_at_unix: i64,
}

pub(crate) fn seed_change_id(id: &str) -> ChangeId {
    let digest = Sha256::digest(format!("scope-dev-seed:{id}"));
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    ChangeId::from_bytes(bytes)
}

fn native_repo(repo: &Repository, view: &ViewId) -> NativeRepo {
    NativeRepo::new(
        repo.record.id.clone(),
        repo.record.incarnation_id.clone(),
        repo.repo_config.clone(),
        view,
    )
}

fn changes(files: &SeedFiles<'_>) -> Result<(Vec<DeltaOp>, Uploads), ApiError> {
    let mut ops = Vec::with_capacity(files.len());
    let mut uploads = Vec::with_capacity(files.len());
    for (path, content) in files {
        let bytes = content.as_bytes().to_vec();
        let object_id = blob_id(&bytes);
        ops.push(DeltaOp::Upsert {
            path: ScopePath::parse(*path).map_err(ApiError::internal)?,
            mode: FileMode::Regular,
            object_id,
            size_bytes: bytes.len() as u64,
        });
        uploads.push(UploadedObject { object_id, bytes });
    }
    Ok((ops, Uploads::verify(uploads)?))
}

async fn stage(
    state: &AppState,
    (native, request_id): (&NativeRepo, Option<&str>),
    zone_ops: &ZoneOps,
    uploads: &Uploads,
) -> Result<storage::StagedObjects, ApiError> {
    let owner = (native.repo_id.as_str(), request_id);
    let blobs = objects::verify_possession(state, owner, zone_ops, uploads).await?;
    storage::stage(state, native.incarnation(), blobs).await
}

async fn current_frontier(state: &AppState, repo: &NativeRepo) -> Result<BaseSeqs, ApiError> {
    Ok(state
        .metadata
        .native_vcs()
        .zone_heads(&repo.repo_id, &repo.zones)
        .await?
        .into_iter()
        .map(|(zone, head)| (zone, head.head_seq))
        .collect())
}

pub(crate) async fn commit_main(
    state: &AppState,
    repo: &Repository,
    commit: SeedCommit<'_>,
    files: &SeedFiles<'_>,
) -> Result<(), ApiError> {
    let native = native_repo(repo, repo.repo_config.views().full());
    let expected = current_frontier(state, &native).await?;
    let (ops, uploads) = changes(files)?;
    let zone_ops = paths::zone_ops(&native.repo_config, &native.view, &ops)?;
    let staged = stage(state, (&native, None), &zone_ops, &uploads).await?;
    let zones = zone_ops
        .into_iter()
        .map(|(zone, ops)| NativeZoneCommit {
            expected_head: expected.get(&zone).copied().unwrap_or(0),
            zone,
            history_base_seq: None,
            ops,
        })
        .collect();
    let slabs = staged.slabs.clone();
    let committed = state
        .metadata
        .native_vcs()
        .commit(NativeCommit {
            repo_id: native.repo_id,
            incarnation_id: native.incarnation_id,
            repo_config: native.repo_config,
            change_id: seed_change_id(commit.id),
            author_id: repo.record.owner_user_id.clone(),
            message: commit.message.to_string(),
            occurred_at_unix: commit.occurred_at_unix,
            policy_digest: native.policy_digest,
            zones,
            slabs: staged.slabs,
            objects: staged.objects,
        })
        .await;
    if let Err(error) = committed {
        storage::discard_unless_ambiguous(state, &slabs, &error).await;
        return Err(error.into());
    }
    Ok(())
}

pub(crate) async fn discard(state: &AppState, slabs: &[NativeSlabWrite], error: &PostgresError) {
    storage::discard_unless_ambiguous(state, slabs, error).await;
}

pub(crate) async fn main_base(
    state: &AppState,
    repo: &Repository,
    view: &ViewId,
) -> Result<SeedBase, ApiError> {
    let native = native_repo(repo, view);
    let main_oid = state
        .metadata
        .native_vcs()
        .main_oid(&native.repo_id, &native.zones)
        .await?
        .ok_or_else(|| ApiError::internal_message("seeded native main is empty"))?;
    Ok(SeedBase {
        seqs: current_frontier(state, &native).await?,
        main_oid,
    })
}

pub(crate) async fn request_revision(
    state: &AppState,
    repo: &Repository,
    (request_id, view): (&str, &ViewId),
    base: &BaseSeqs,
    (files, message): (&SeedFiles<'_>, &str),
) -> Result<SeedRevision, ApiError> {
    let native = native_repo(repo, view);
    let (ops, uploads) = changes(files)?;
    let zone_ops = paths::zone_ops(&native.repo_config, view, &ops)?;
    let side = |ops| RevisionSide {
        base,
        overlay: None,
        ops,
    };
    let touched = revisions::touched(&[&zone_ops]);
    let sides = (side(None), side(Some(&zone_ops)));
    let changed = revisions::changes(state, &native.repo_id, sides, &touched).await?;
    let diff_stat = revisions::diff_stat(state, &native, &changed, uploads.blobs()).await?;
    let staged = stage(state, (&native, Some(request_id)), &zone_ops, &uploads).await?;
    Ok(SeedRevision {
        head_oid: native_revision_oid(&native.incarnation_id, request_id, base, &ops, message),
        upload: NativeRequestUpload {
            incarnation_id: native.incarnation_id,
            repo_config: native.repo_config,
            base_zone_seqs: base.clone(),
            base_ops: Default::default(),
            zone_ops,
            message: message.to_string(),
            slabs: staged.slabs,
            objects: staged.objects,
            diff_stat,
        },
    })
}
