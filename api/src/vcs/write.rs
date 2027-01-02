use super::{
    access::{NativeRepo, NativeWriter},
    compaction,
    objects::{self, Uploads},
    read, rebuild, storage,
};
use crate::{
    after_commit::{AfterCommit, Wakeup},
    error::ApiError,
    repo_events::{REQUEST_SUMMARY_REFRESH_VERSION, RepoChangeReason},
    state::AppState,
};
use scope_domain::{
    repo_config::RepoConfig,
    repository::RepositoryIncarnation,
    views::{ViewId, ZoneId},
};
use scope_postgres::{
    db::{
        GitHubMainClaim, GitHubMainLanding, NativeCommit, NativeGitCommit, NativeMainPosition,
        NativePushAttempt, NativeSlabWrite, NativeUploadTicket, NativeZoneCommit,
    },
    error::PostgresError,
};
use scope_vcs::{
    ApplyRequest, ApplyResponse, ChangeId, DeltaOp, PrepareRequest, PrepareResponse, WriteTarget,
    ZoneDelta, folders_beyond,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const TICKET_TTL_SECONDS: i64 = 15 * 60;
pub(crate) const MAX_MESSAGE_BYTES: usize = 64 * 1024;

pub(super) fn unix_now() -> Result<i64, ApiError> {
    i64::try_from(crate::persistence::unix_now()?).map_err(ApiError::internal)
}

pub(super) fn random_change_id() -> Result<ChangeId, ApiError> {
    ChangeId::random().map_err(|error| {
        ApiError::internal_message(format!("change id generation failed: {error}"))
    })
}

pub(super) fn validate_message(message: &str) -> Result<(), ApiError> {
    if message.trim().is_empty() || message.len() > MAX_MESSAGE_BYTES {
        return Err(ApiError::bad_request(format!(
            "a change message must be between 1 and {MAX_MESSAGE_BYTES} bytes"
        )));
    }
    Ok(())
}

pub(super) async fn notify_repo_change(
    state: &AppState,
    repo: &NativeRepo,
    reason: RepoChangeReason,
) {
    let Ok(incarnation) =
        RepositoryIncarnation::new(repo.repo_id.clone(), repo.incarnation_id.clone())
    else {
        return;
    };
    let version = match state
        .metadata
        .native_vcs()
        .repository_change_version(&repo.repo_id)
        .await
    {
        Ok(Some(version)) => version,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(repo_id = repo.repo_id, %error, "announcing a repository change without its version");
            REQUEST_SUMMARY_REFRESH_VERSION
        }
    };
    state.after_commit([
        AfterCommit::repo_change(&incarnation, version, reason),
        AfterCommit::Wake(Wakeup::GitHubPushes),
    ]);
    if let Ok(Some(record)) = state
        .metadata
        .repositories()
        .repository_record(&repo.repo_id)
        .await
    {
        crate::use_cases::request_checks::renew_stale_check_commits_in_background(
            state,
            &record.owner_handle,
            &record.name,
        );
    }
}

pub(super) async fn prepare(
    state: &AppState,
    writer: NativeWriter,
    request: PrepareRequest,
) -> Result<PrepareResponse, ApiError> {
    let repo = &writer.repo;
    if request
        .expected_incarnation_id
        .as_ref()
        .is_some_and(|expected| *expected != repo.incarnation_id)
    {
        return Err(ApiError::conflict(
            "repository was recreated; clone again with scope clone --native",
        ));
    }
    let zone_ops = writer.main_ops(&request.ops)?;
    let store = state.metadata.native_vcs();
    let touched = zone_ops.keys().cloned().collect::<Vec<_>>();
    rebuild::ensure_current_policy(state, repo).await?;
    let heads = store.zone_heads(&repo.repo_id, &touched).await?;
    let mut expected_zone_seqs = BTreeMap::new();
    for (zone, current) in heads {
        let head = current.head_seq;
        let expected = read::claimed_seq(&request.expected_zone_seqs, &zone, head);
        if expected > head {
            return Err(ApiError::conflict(format!(
                "zone {zone} is at sequence {head}, not {expected}; sync and retry"
            )));
        }
        read::ensure_after_floor(&zone, expected, &current)?;
        expected_zone_seqs.insert(zone, expected);
    }
    let references = objects::referenced(&zone_ops)?;
    let ids = references
        .values()
        .flat_map(|ids| ids.keys().copied())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let stored = store
        .published_objects_in(&repo.repo_id, &touched, &ids, None)
        .await?;
    let mut missing = BTreeSet::new();
    for (zone, ids) in &references {
        for (id, size_bytes) in ids {
            if !objects::is_stored(&stored, zone, id, *size_bytes)? {
                missing.insert(*id);
            }
        }
    }
    let missing = missing.into_iter().collect::<Vec<_>>();
    let now = unix_now()?;
    let ticket = NativeUploadTicket {
        ticket_id: format!("vcs_ticket_{}", random_change_id()?.to_hex()),
        repo_id: repo.repo_id.clone(),
        view: repo.view.clone(),
        author_id: writer.author_id.clone(),
        incarnation_id: repo.incarnation_id.clone(),
        policy_digest: repo.policy_digest.clone(),
        expected_zone_seqs,
        expires_at_unix: now + TICKET_TTL_SECONDS,
    };
    store.insert_upload_ticket(&ticket, now).await?;
    Ok(PrepareResponse {
        ticket_id: ticket.ticket_id,
        missing_object_ids: missing,
        expires_at_unix: ticket.expires_at_unix,
    })
}

pub(super) async fn apply(
    state: &AppState,
    writer: NativeWriter,
    request: ApplyRequest,
) -> Result<ApplyResponse, ApiError> {
    let repo = &writer.repo;
    validate_message(&request.message)?;
    let zone_ops = writer.main_ops(&request.ops)?;
    let uploads = Uploads::verify(request.uploaded_objects)?;
    let canonical = serde_json::to_vec(&(
        &request.message,
        &zone_ops,
        uploads.blobs().keys().collect::<Vec<_>>(),
    ))
    .map_err(ApiError::internal)?;
    let attempt = NativePushAttempt {
        ticket_id: &request.ticket_id,
        view: &repo.view,
        request_digest: hex::encode(Sha256::digest(canonical)),
    };
    let store = state.metadata.native_vcs();
    let ticket = store
        .upload_ticket(&request.ticket_id)
        .await?
        .filter(|ticket| {
            ticket.repo_id == repo.repo_id
                && ticket.incarnation_id == repo.incarnation_id
                && ticket.view == repo.view
                && ticket.author_id == writer.author_id
        });
    let now = unix_now()?;
    let ticket = match ticket {
        Some(ticket) if ticket.expires_at_unix >= now => ticket,
        missing_or_expired => {
            return store
                .push_receipt(
                    &attempt,
                    &repo.repo_id,
                    &repo.incarnation_id,
                    &writer.author_id,
                    &repo.policy_digest,
                )
                .await?
                .ok_or_else(|| match missing_or_expired {
                    Some(_) => ApiError::conflict("upload ticket expired; prepare again"),
                    None => ApiError::not_found("upload ticket not found"),
                });
        }
    };
    if ticket.policy_digest != repo.policy_digest {
        return Err(ApiError::conflict(
            "repository visibility policy changed since prepare; prepare again",
        ));
    }
    let to_store =
        objects::verify_possession(state, (&repo.repo_id, None), &zone_ops, &uploads).await?;
    let mut zones = Vec::with_capacity(zone_ops.len());
    for (zone, ops) in zone_ops {
        let expected_head = *ticket.expected_zone_seqs.get(&zone).ok_or_else(|| {
            ApiError::bad_request(format!("zone {zone} was not part of the prepared change"))
        })?;
        zones.push(NativeZoneCommit {
            zone,
            expected_head,
            history_base_seq: None,
            ops,
        });
    }
    commit_zones(
        state,
        &writer,
        (request.message, unix_now()?),
        (zones, to_store),
        (Some(attempt), None),
    )
    .await
}

pub(super) async fn commit_git_push(
    state: &AppState,
    writer: &NativeWriter,
    message: String,
    files: (Vec<DeltaOp>, Uploads),
    (expected_heads, git_commit): (&BTreeMap<ZoneId, u64>, Option<&NativeGitCommit>),
) -> Result<(), ApiError> {
    let content = main_zones(state, writer, &message, files, expected_heads).await?;
    let origin = (None, git_commit);
    commit_zones(state, writer, (message, unix_now()?), content, origin)
        .await
        .map(drop)
}

async fn main_zones(
    state: &AppState,
    writer: &NativeWriter,
    message: &str,
    (ops, uploads): (Vec<DeltaOp>, Uploads),
    expected_heads: &BTreeMap<ZoneId, u64>,
) -> Result<(Vec<NativeZoneCommit>, objects::ZoneObjects), ApiError> {
    validate_message(message)?;
    let zone_ops = writer.main_ops(&ops)?;
    let to_store =
        objects::verify_possession(state, (&writer.repo.repo_id, None), &zone_ops, &uploads)
            .await?;
    Ok((main_commits(zone_ops, expected_heads), to_store))
}

fn main_commits(
    zone_ops: ZoneOps,
    expected_heads: &BTreeMap<ZoneId, u64>,
) -> Vec<NativeZoneCommit> {
    zone_ops
        .into_iter()
        .map(|(zone, ops)| NativeZoneCommit {
            expected_head: expected_heads.get(&zone).copied().unwrap_or(0),
            zone,
            history_base_seq: None,
            ops,
        })
        .collect()
}

#[derive(Default)]
pub(super) struct GitHubFiles {
    ops: Vec<DeltaOp>,
    staged: storage::StagedObjects,
}

impl GitHubFiles {
    pub(super) async fn stage(
        &mut self,
        state: &AppState,
        writer: &NativeWriter,
        ops: Vec<DeltaOp>,
        uploads: Uploads,
    ) -> Result<(), ApiError> {
        let zones = writer.main_ops(&ops)?;
        let repo = &writer.repo;
        let objects =
            objects::verify_possession(state, (&repo.repo_id, None), &zones, &uploads).await?;
        let staged = storage::stage(state, repo.incarnation(), objects).await?;
        self.staged.slabs.extend(staged.slabs);
        self.staged.objects.extend(staged.objects);
        self.ops.extend(ops);
        Ok(())
    }

    pub(super) async fn discard(self, state: &AppState) {
        storage::discard(state, &self.staged.slabs).await;
    }
}

pub(super) async fn commit_github_main(
    state: &AppState,
    writer: &NativeWriter,
    message: String,
    files: GitHubFiles,
    (claim, expected, landing): (
        GitHubMainClaim<'_>,
        &BTreeMap<ZoneId, u64>,
        GitHubMainLanding<'_>,
    ),
) -> Result<Option<NativeMainPosition>, ApiError> {
    let repo = &writer.repo;
    let prepare = || -> Result<_, ApiError> {
        validate_message(&message)?;
        let zones = main_commits(writer.main_ops(&files.ops)?, expected);
        Ok((zones, random_change_id()?, unix_now()?))
    };
    let (zones, change_id, now) = match prepare() {
        Ok(prepared) => prepared,
        Err(error) => {
            files.discard(state).await;
            return Err(error);
        }
    };
    let store = state.metadata.native_vcs();
    let content = (zones, files.staged);
    let (landed, slabs) = save_staged(
        state,
        writer,
        (change_id, message, now),
        content,
        async |commit| {
            store
                .commit_github_main(claim, &commit, expected, landing)
                .await
        },
    )
    .await?;
    let Some(landed) = landed else {
        storage::discard(state, &slabs).await;
        return Ok(None);
    };
    notify_repo_change(state, repo, RepoChangeReason::PushReceived).await;
    compaction::schedule(state, repo, &landed.committed_zones);
    Ok(Some(landed.position))
}

async fn stage_commit<T>(
    state: &AppState,
    writer: &NativeWriter,
    (message, occurred_at_unix): (String, i64),
    (zones, to_store): (Vec<NativeZoneCommit>, objects::ZoneObjects),
    save: impl AsyncFnOnce(NativeCommit) -> Result<T, PostgresError>,
) -> Result<(T, Vec<NativeSlabWrite>), ApiError> {
    let repo = &writer.repo;
    let change_id = random_change_id()?;
    let staged = storage::stage(state, repo.incarnation(), to_store).await?;
    save_staged(
        state,
        writer,
        (change_id, message, occurred_at_unix),
        (zones, staged),
        save,
    )
    .await
}

async fn save_staged<T>(
    state: &AppState,
    writer: &NativeWriter,
    (change_id, message, occurred_at_unix): (ChangeId, String, i64),
    (zones, staged): (Vec<NativeZoneCommit>, storage::StagedObjects),
    save: impl AsyncFnOnce(NativeCommit) -> Result<T, PostgresError>,
) -> Result<(T, Vec<NativeSlabWrite>), ApiError> {
    let repo = &writer.repo;
    let slabs = staged.slabs.clone();
    let saved = save(NativeCommit {
        repo_id: repo.repo_id.clone(),
        incarnation_id: repo.incarnation_id.clone(),
        repo_config: repo.repo_config.clone(),
        change_id,
        author_id: writer.author_id.clone(),
        message,
        occurred_at_unix,
        policy_digest: repo.policy_digest.clone(),
        zones,
        slabs: staged.slabs,
        objects: staged.objects,
    })
    .await;
    match saved {
        Ok(saved) => Ok((saved, slabs)),
        Err(error) => {
            storage::discard_unless_ambiguous(state, &slabs, &error).await;
            Err(error.into())
        }
    }
}

async fn commit_zones(
    state: &AppState,
    writer: &NativeWriter,
    message: (String, i64),
    content: (Vec<NativeZoneCommit>, objects::ZoneObjects),
    (attempt, git_commit): (Option<NativePushAttempt<'_>>, Option<&NativeGitCommit>),
) -> Result<ApplyResponse, ApiError> {
    let repo = &writer.repo;
    let store = state.metadata.native_vcs();
    let (result, slabs) = stage_commit(state, writer, message, content, async |commit| {
        store.commit_push(commit, attempt, git_commit).await
    })
    .await?;
    if result.replayed {
        storage::discard(state, &slabs).await;
    } else {
        notify_repo_change(state, repo, RepoChangeReason::PushReceived).await;
        compaction::schedule(state, repo, &result.response.committed_zones);
    }
    Ok(result.response)
}

pub(crate) const MAX_OPS: usize = 100_000;
const MAX_FOLDERS: usize = 100_000;

pub(super) type ZoneOps = BTreeMap<ZoneId, Vec<DeltaOp>>;

impl NativeWriter {
    fn main_ops(&self, ops: &[DeltaOp]) -> Result<ZoneOps, ApiError> {
        group_ops(
            self.main_target,
            &self.repo.repo_config,
            &self.repo.view,
            ops,
        )
    }
}

pub(super) fn zone_ops(
    repo_config: &RepoConfig,
    view: &ViewId,
    ops: &[DeltaOp],
) -> Result<ZoneOps, ApiError> {
    group_ops(WriteTarget::Request, repo_config, view, ops)
}

fn group_ops(
    target: WriteTarget,
    repo_config: &RepoConfig,
    view: &ViewId,
    ops: &[DeltaOp],
) -> Result<ZoneOps, ApiError> {
    if ops.is_empty() {
        return Err(ApiError::bad_request(
            "a change needs at least one operation",
        ));
    }
    if ops.len() > MAX_OPS {
        return Err(ApiError::payload_too_large(format!(
            "a change can carry at most {MAX_OPS} operations"
        )));
    }
    let mut seen = BTreeSet::new();
    let mut grouped = ZoneOps::new();
    for op in ops {
        let zone = target
            .authorize_op(repo_config, view, op)
            .map_err(ApiError::bad_request)?;
        if !seen.insert(op.path()) {
            return Err(ApiError::bad_request(format!(
                "path {} appears more than once in this change",
                op.path()
            )));
        }
        grouped.entry(zone).or_default().push(op.clone());
    }
    let grouped = grouped
        .into_iter()
        .map(|(zone, ops)| (zone, ZoneDelta::sorted_ops(ops)))
        .collect::<ZoneOps>();
    if folders_written(&grouped) > MAX_FOLDERS {
        return Err(ApiError::payload_too_large(format!(
            "a change can add or edit files in at most {MAX_FOLDERS} folders; split it into smaller changes"
        )));
    }
    Ok(grouped)
}

fn folders_written(zones: &ZoneOps) -> usize {
    let mut folders = 0;
    for ops in zones.values() {
        let mut previous = "";
        for op in ops {
            if let DeltaOp::Upsert { path, .. } = op {
                folders += folders_beyond(previous, path.as_str()).count();
                previous = path.as_str();
            }
        }
    }
    folders
}
