use super::{
    access::NativeRepo,
    git_export::{self, ExportedRepo, RequestTip},
    merge, rebuild, storage,
};
use crate::{error::ApiError, state::AppState};
use scope_domain::{
    repo_config::RepoConfig,
    repository::RepoRecord,
    requests::{
        CheckCommitBase, GitHubBranch, GitHubCheckTarget, GitHubTestedCommit,
        REQUEST_STACK_MAX_ANCESTORS, Request, RequestBase, RequestCheckEvaluation,
        check_commit_message,
    },
    views::Views,
};
use scope_postgres::db::{
    NativeAnchorQuery, NativeAnchorScope, NativeAnchorTarget, NativeMainState,
    NativeRequestRevision,
};
use scope_vcs::FileMode;

const WORKFLOWS: &str = "/.github/workflows/";
const MAX_WORKFLOW_BUDGET: u64 = 4 * 1024 * 1024;
const MAX_WORKFLOW_FILES: usize = 500;

pub(crate) enum ExportedTested {
    Exported(Box<ExportedRepo>, String),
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

fn target(record: &RepoRecord, github_repository_id: u64) -> NativeAnchorTarget<'_> {
    NativeAnchorTarget {
        repo_id: &record.id,
        incarnation_id: &record.incarnation_id,
        scope: NativeAnchorScope::GitHub(github_repository_id),
    }
}

async fn export(
    state: &AppState,
    (record, github_repository_id): (&RepoRecord, u64),
    config: RepoConfig,
    tips: &[RequestTip],
) -> Result<ExportedRepo, ApiError> {
    let full = config.views().full().clone();
    let target = target(record, github_repository_id);
    git_export::export_anchored(
        state,
        target,
        (config, &full),
        tips,
        git_export::History::Recent(&[]),
    )
    .await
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
    git_export::record_anchors(state, target(record, github_repository_id), &exported)
        .await
        .map(drop)
}

pub(crate) async fn newest_known_github_main(
    state: &AppState,
    record: &RepoRecord,
    github_repository_id: u64,
) -> Result<Option<String>, ApiError> {
    let store = state.metadata.native_vcs();
    let repo = (record.id.as_str(), record.incarnation_id.as_str());
    let merged = store
        .unpublished_github_merge(repo, github_repository_id)
        .await?;
    if merged.is_some() {
        return Ok(merged);
    }
    let target = target(record, github_repository_id);
    let anchors = store
        .git_anchors(target, NativeAnchorQuery::default())
        .await?;
    Ok(anchors
        .chain
        .into_iter()
        .next()
        .map(|anchor| anchor.git_oid))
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
    NativeRepo::from_record(record, config.clone(), config.views().full())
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

fn github_tip(
    author: Option<String>,
    revision: NativeRequestRevision,
) -> Result<RequestTip, ApiError> {
    let git_ref = GitHubBranch::Request(revision.request_id.clone()).git_ref();
    RequestTip::new(git_ref, author.unwrap_or_default(), revision)
        .ok_or_else(|| ApiError::conflict("request id is not a valid Git ref"))
}

async fn pinned_carrier_tips(
    state: &AppState,
    repo: &NativeRepo,
    request: &Request,
    mut revision: NativeRequestRevision,
) -> Result<Vec<RequestTip>, ApiError> {
    let requests = state.metadata.requests();
    let mut author = request.author_user_id.clone();
    let mut tips = Vec::new();
    loop {
        let pinned = requests
            .request_revision(&revision.request_id, &revision.revision_id)
            .await?
            .ok_or_else(|| ApiError::conflict("request revision is unavailable"))?;
        let parent = pinned.base.parent_request_id().map(str::to_owned);
        tips.push(github_tip(author, revision)?.stacked_on(parent));
        let RequestBase::Request {
            request_id,
            revision_id,
            head_oid,
        } = pinned.base
        else {
            return Ok(tips);
        };
        if tips.len() > REQUEST_STACK_MAX_ANCESTORS as usize {
            return Err(ApiError::conflict(
                "request stack exceeds the ancestor limit",
            ));
        }
        let parent = requests
            .request_by_id(&request_id)
            .await?
            .filter(|parent| parent.repo_id == repo.repo_id && parent.view == request.view)
            .ok_or_else(|| ApiError::conflict("request parent is unavailable"))?;
        revision = native_revision(state, &parent, &revision_id).await?;
        if revision.head_oid != head_oid || !revision.authorized(&repo.repo_config, &request.view) {
            return Err(ApiError::conflict(
                "request parent revision no longer matches its pin or view",
            ));
        }
        author = parent.author_user_id;
    }
}

async fn check_tip(
    state: &AppState,
    repo: &NativeRepo,
    request: &Request,
    revision: NativeRequestRevision,
    main: &NativeMainState,
) -> Result<Option<RequestTip>, ApiError> {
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
    Ok(Some(
        github_tip(request.author_user_id.clone(), check)?.with_blobs(blobs),
    ))
}

async fn project_request(
    state: &AppState,
    destination: (&RepoRecord, u64),
    repo: NativeRepo,
    (request, revision_id): (&Request, &str),
    main: Option<&NativeMainState>,
) -> Result<Option<(ExportedRepo, String)>, ApiError> {
    let revision = native_revision(state, request, revision_id).await?;
    let tips = match main {
        None => pinned_carrier_tips(state, &repo, request, revision).await?,
        Some(main) => match check_tip(state, &repo, request, revision, main).await? {
            Some(tip) => vec![tip],
            None => return Ok(None),
        },
    };
    let exported = export(state, destination, repo.repo_config, &tips).await?;
    let oid = exported
        .request_tips
        .get(&request.id)
        .filter(|_| exported.request_tips.len() == tips.len())
        .ok_or_else(|| ApiError::conflict("the request stack could not be exported to Git"))?
        .oid
        .clone();
    Ok(Some((exported, oid)))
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
    let destination = (record, connection.github_repository_id);
    let target = (request, revision_id);
    let Some((_, oid)) = project_request(state, destination, repo, target, main.as_ref()).await?
    else {
        return Ok(GitHubTestedCommit::Conflict);
    };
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
    let target = (request, evaluation.revision_id.as_str());
    let destination = (record, github_repository_id);
    let tested = project_request(state, destination, repo, target, main.as_ref()).await?;
    Ok(match tested {
        Some((exported, oid)) => ExportedTested::Exported(Box::new(exported), oid),
        None => ExportedTested::Untestable,
    })
}

#[derive(Default)]
pub(crate) struct MainWorkflowFiles {
    pub(crate) read: Vec<(String, Result<Vec<u8>, u64>)>,
    pub(crate) left_out: bool,
}

pub(crate) async fn main_workflow_files(
    state: &AppState,
    record: &RepoRecord,
    max_bytes: u64,
) -> Result<MainWorkflowFiles, ApiError> {
    let config = repo_config(state, record).await?;
    let repo = full_repo(record, &config);
    let Some(main) = current_main(state, &repo).await? else {
        return Ok(MainWorkflowFiles::default());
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
    let on_main = files.len();
    files.truncate(MAX_WORKFLOW_FILES);
    let mut budget = MAX_WORKFLOW_BUDGET;
    files.retain(|entry| {
        let size = (entry.size_bytes <= max_bytes).then_some(entry.size_bytes);
        let size = size.unwrap_or_default();
        let kept = size <= budget;
        budget = budget.saturating_sub(size);
        kept
    });
    let left_out = files.len() < on_main;
    let small = files
        .iter()
        .filter(|entry| entry.size_bytes <= max_bytes)
        .map(|entry| entry.object_id)
        .collect::<Vec<_>>();
    let blobs = storage::load_objects(state, &repo, &small, MAX_WORKFLOW_BUDGET, true).await?;
    let read = files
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
        .collect::<Result<_, ApiError>>()?;
    Ok(MainWorkflowFiles { read, left_out })
}
