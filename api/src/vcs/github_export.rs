use super::{
    access::NativeRepo,
    git_export::{self, Anchor, Anchors, ExportedRepo, MainAnchor, RequestTip},
    merge, rebuild, storage,
};
use crate::{error::ApiError, state::AppState};
use scope_domain::{
    repo_config::RepoConfig,
    repository::RepoRecord,
    requests::{
        CheckCommitBase, GitHubBranch, GitHubCheckTarget, GitHubTestedCommit, Request, RequestBase,
        RequestCheckEvaluation, check_commit_message,
    },
    views::Views,
};
use scope_postgres::db::{
    NativeGitHubCommit, NativeGitHubTarget, NativeMainState, NativeRequestRevision,
    native_state_key,
};
use scope_vcs::FileMode;

const WORKFLOWS: &str = "/.github/workflows/";
const MAX_WORKFLOW_BUDGET: u64 = 8 * 1024 * 1024;

pub(crate) enum ExportedTested {
    Exported(ExportedRepo, String),
    Untestable,
    MainMoved,
}

async fn repo_config(state: &AppState, record: &RepoRecord) -> Result<RepoConfig, ApiError> {
    let repositories = state.metadata.repositories();
    let context = repositories
        .repository_access(&record.owner_handle, &record.name, None)
        .await?
        .filter(|context| context.record.incarnation_id == record.incarnation_id)
        .ok_or_else(|| ApiError::conflict("repository changed while exporting it to GitHub"))?;
    Ok(repositories
        .repository_policy_config(&context)
        .await?
        .repo_config)
}

fn target(record: &RepoRecord, github_repository_id: u64) -> NativeGitHubTarget<'_> {
    NativeGitHubTarget {
        repo_id: &record.id,
        incarnation_id: &record.incarnation_id,
        github_repository_id,
    }
}

fn anchor(commit: NativeGitHubCommit) -> Anchor {
    Anchor {
        oid: commit.git_oid,
        object: commit.commit_object,
    }
}

async fn export(
    state: &AppState,
    (record, github_repository_id): (&RepoRecord, u64),
    config: RepoConfig,
    tips: &[RequestTip],
) -> Result<ExportedRepo, ApiError> {
    let bases = tips
        .iter()
        .map(|tip| tip.base().clone())
        .collect::<Vec<_>>();
    let (latest, exact) = state
        .metadata
        .native_vcs()
        .github_commits(target(record, github_repository_id), &bases)
        .await?;
    let anchors = Anchors {
        main: latest.map(|commit| MainAnchor {
            seqs: commit.zone_seqs.clone(),
            repo_seq: commit.repo_seq,
            commit: anchor(commit),
        }),
        exact: exact
            .into_iter()
            .map(|commit| (native_state_key(&commit.zone_seqs), anchor(commit)))
            .collect(),
    };
    let full = config.views().full().clone();
    let ids = (record.id.clone(), record.incarnation_id.clone());
    git_export::export(state, ids, config, &full, (tips, &anchors)).await
}

pub(crate) async fn export_main(
    state: &AppState,
    record: &RepoRecord,
    github_repository_id: u64,
) -> Result<ExportedRepo, ApiError> {
    let config = repo_config(state, record).await?;
    export(state, (record, github_repository_id), config, &[]).await
}

pub(crate) async fn record_published(
    state: &AppState,
    record: &RepoRecord,
    github_repository_id: u64,
    exported: ExportedRepo,
) -> Result<(), ApiError> {
    let commits = crate::git::blocking::run(move || {
        let states = &exported.main_states;
        let oids = states
            .iter()
            .map(|(.., oid)| oid.as_str())
            .collect::<Vec<_>>();
        let objects = exported.commit_objects(&oids)?;
        Ok(states
            .iter()
            .zip(objects)
            .map(
                |((zone_seqs, repo_seq, oid), commit_object)| NativeGitHubCommit {
                    zone_seqs: zone_seqs.clone(),
                    repo_seq: *repo_seq,
                    git_oid: oid.clone(),
                    commit_object,
                },
            )
            .collect::<Vec<_>>())
    })
    .await?;
    Ok(state
        .metadata
        .native_vcs()
        .record_github_commits(target(record, github_repository_id), &commits)
        .await?)
}

pub(crate) async fn published_main_oids(
    state: &AppState,
    record: &RepoRecord,
    github_repository_id: u64,
    main_oids: &[String],
) -> Result<Vec<String>, ApiError> {
    Ok(state
        .metadata
        .native_vcs()
        .published_main_oids(target(record, github_repository_id), main_oids)
        .await?)
}

fn full_repo(record: &RepoRecord, config: &RepoConfig) -> NativeRepo {
    NativeRepo::new(
        record.id.clone(),
        record.incarnation_id.clone(),
        config.clone(),
        config.views().full(),
    )
}

async fn current_main(
    state: &AppState,
    repo: &NativeRepo,
) -> Result<Option<NativeMainState>, ApiError> {
    rebuild::ensure_current_policy(state, repo).await?;
    Ok(state
        .metadata
        .native_vcs()
        .main_state(&repo.repo_id)
        .await?)
}

async fn native_revision(
    state: &AppState,
    request: &Request,
    revision_id: &str,
) -> Result<NativeRequestRevision, ApiError> {
    state
        .metadata
        .native_vcs()
        .request_revision(&request.id, revision_id)
        .await?
        .ok_or_else(|| ApiError::conflict("request revision has no native revision"))
}

async fn tested_tip(
    state: &AppState,
    repo: &NativeRepo,
    (request, revision): (&Request, NativeRequestRevision),
    main: Option<&NativeMainState>,
) -> Result<Option<RequestTip>, ApiError> {
    let git_ref = GitHubBranch::Request(request.id.clone()).git_ref();
    let author = request.author_user_id.clone().unwrap_or_default();
    let Some(main) = main else {
        return RequestTip::new(git_ref, author, revision)
            .map(Some)
            .ok_or_else(|| ApiError::conflict("request id is not a valid Git ref"));
    };
    let (ops, overlay) = match &request.change()?.base {
        RequestBase::Main { .. } => (revision.zone_ops.clone(), Some(&revision.base_ops)),
        RequestBase::Request { .. } => (revision.tree_ops(), None),
    };
    let onto = (&ops, &revision.base_zone_seqs, overlay);
    let Ok((zone_ops, blobs)) = merge::merge_onto(state, repo, onto, &main.zone_seqs).await? else {
        return Ok(None);
    };
    let check = NativeRequestRevision {
        base_zone_seqs: main.zone_seqs.clone(),
        base_ops: Default::default(),
        zone_ops,
        message: check_commit_message(&request.id, &revision.head_oid),
        ..revision
    };
    RequestTip::new(git_ref, author, check)
        .map(|tip| Some(tip.with_blobs(blobs)))
        .ok_or_else(|| ApiError::conflict("request id is not a valid Git ref"))
}

async fn export_tip(
    state: &AppState,
    (record, github_repository_id): (&RepoRecord, u64),
    config: RepoConfig,
    tip: RequestTip,
) -> Result<(ExportedRepo, String), ApiError> {
    let git_ref = tip.git_ref().to_string();
    let exported = export(state, (record, github_repository_id), config, &[tip]).await?;
    let oid = exported
        .ref_heads
        .get(&git_ref)
        .cloned()
        .ok_or_else(|| ApiError::conflict("the request could not be exported to Git"))?;
    Ok((exported, oid))
}

pub(crate) async fn tested_commit(
    state: &AppState,
    record: &RepoRecord,
    views: &Views,
    (request, revision_id): (&Request, &str),
) -> Result<GitHubTestedCommit, ApiError> {
    let connection = state
        .metadata
        .repositories()
        .github_connection(&record.id)
        .await?
        .ok_or_else(|| ApiError::conflict("repository is not connected to GitHub"))?;
    let config = repo_config(state, record).await?;
    let repo = full_repo(record, &config);
    let main = match GitHubCheckTarget::for_request(request, views) {
        GitHubCheckTarget::Head => None,
        GitHubCheckTarget::CheckCommit => Some(
            current_main(state, &repo)
                .await?
                .ok_or_else(|| ApiError::conflict("native main is empty"))?,
        ),
    };
    let revision = native_revision(state, request, revision_id).await?;
    let Some(tip) = tested_tip(state, &repo, (request, revision), main.as_ref()).await? else {
        return Ok(GitHubTestedCommit::Conflict);
    };
    let exporting = (record, connection.github_repository_id);
    let (_, oid) = export_tip(state, exporting, config, tip).await?;
    Ok(match main {
        None => GitHubTestedCommit::Export { oid },
        Some(main) => GitHubTestedCommit::CheckCommit {
            oid,
            base: CheckCommitBase::new(main.main_oid, request.change()?.base.review_base_oid())?,
        },
    })
}

pub(crate) async fn export_tested(
    state: &AppState,
    (record, github_repository_id): (&RepoRecord, u64),
    request: &Request,
    evaluation: &RequestCheckEvaluation,
) -> Result<ExportedTested, ApiError> {
    let config = repo_config(state, record).await?;
    let repo = full_repo(record, &config);
    let main = match &evaluation.check_commit_base {
        None if &request.view != config.views().full() => return Ok(ExportedTested::Untestable),
        None => None,
        Some(base) => match current_main(state, &repo).await? {
            Some(main) if main.main_oid == base.canonical_main_oid => Some(main),
            _ => return Ok(ExportedTested::MainMoved),
        },
    };
    let revision = native_revision(state, request, &evaluation.revision_id).await?;
    let Some(tip) = tested_tip(state, &repo, (request, revision), main.as_ref()).await? else {
        return Ok(ExportedTested::Untestable);
    };
    let exporting = (record, github_repository_id);
    let (exported, oid) = export_tip(state, exporting, config, tip).await?;
    Ok(ExportedTested::Exported(exported, oid))
}

pub(crate) async fn main_workflow_files(
    state: &AppState,
    record: &RepoRecord,
    max_bytes: u64,
) -> Result<Vec<(String, Result<Vec<u8>, u64>)>, ApiError> {
    let config = repo_config(state, record).await?;
    let repo = full_repo(record, &config);
    let Some(main) = current_main(state, &repo).await? else {
        return Ok(Vec::new());
    };
    let store = state.metadata.native_vcs();
    let mut files = Vec::new();
    for zone in &repo.zones {
        let Some(seq) = main.zone_seqs.get(zone).filter(|seq| **seq > 0) else {
            continue;
        };
        for entry in store.zone_entries_at(&record.id, zone, *seq).await? {
            let Some(name) = entry.path.as_str().strip_prefix(WORKFLOWS) else {
                continue;
            };
            let workflow = name.ends_with(".yml") || name.ends_with(".yaml");
            if workflow && !name.contains('/') && entry.mode != FileMode::Symlink {
                files.push(entry);
            }
        }
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    let mut budget = MAX_WORKFLOW_BUDGET;
    files.retain(|entry| {
        let size = (entry.size_bytes <= max_bytes).then_some(entry.size_bytes);
        let size = size.unwrap_or_default();
        let kept = size <= budget;
        budget = budget.saturating_sub(size);
        kept
    });
    let small = files
        .iter()
        .filter(|entry| entry.size_bytes <= max_bytes)
        .map(|entry| entry.object_id)
        .collect::<Vec<_>>();
    let blobs = storage::load_objects(state, &repo, &small, MAX_WORKFLOW_BUDGET, true).await?;
    files
        .into_iter()
        .map(|entry| {
            let path = entry.path.as_str().trim_start_matches('/').to_string();
            let content = match blobs.get(&entry.object_id) {
                Some(bytes) => Ok(bytes.clone()),
                None if entry.size_bytes > max_bytes => Err(entry.size_bytes),
                None => {
                    return Err(ApiError::internal_message(format!(
                        "native object {} is missing from storage",
                        entry.object_id
                    )));
                }
            };
            Ok((path, content))
        })
        .collect()
}
