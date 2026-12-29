use super::{
    access::{self, NativeRepo, request_actor_can_edit_ref},
    git_export::{self, Held, RequestTip},
    objects::Uploads,
    rebuild::read_unchanged,
    requests, write,
};
use crate::{
    error::ApiError,
    git::{
        fetch_timing::{self, Phase},
        git_read_scope_user,
        upload::direct::{PlainFetch, RefListing},
    },
    state::AppState,
    use_cases::request_base_publication::RequestBasePublicationHeaders,
};
use axum::http::{HeaderMap, header::AUTHORIZATION};
use scope_domain::{
    repository::{RepoLifecycleState, access::RepositoryAccess},
    requests::{GitFetchCandidates, Request, RequestState, RequestViewer, request_readable_in_git},
    views::ViewId,
};
use scope_postgres::db::{GitReadSource, NativeGitCommit, NativeRequestRevision};
use scope_product_analytics::EventSource;
use scope_vcs::{DeltaOp, NativeRequestRevisionRequest, ObjectId, UploadedObject};
use std::collections::{BTreeMap, BTreeSet};

mod answers;
mod received;

pub(crate) use super::{write::MAX_MESSAGE_BYTES, write::MAX_OPS};
pub(crate) use answers::{GitAnswer, answer_read};
use git_export::History;
pub(crate) use git_export::{
    DirectPack, ExportedRepo, MAIN_GIT_REF, MainNegotiation, PushListing, PushedTree,
    RECENT_COMMITS, REQUEST_GIT_REF_PREFIX, ReceivedPush, SentPush, ZoneSeqs, prepare_first_copy,
    pushed_tree,
};
pub(crate) use received::{DirectPush, RequestPush, read_push};

const UNBUILDABLE_PARENT: &str =
    "the parent request has no revision this view can build on; push the parent first";

pub(crate) struct NativeGitReader {
    repo: NativeRepo,
    access: RepositoryAccess,
    viewer_user_id: Option<String>,
}

impl NativeGitReader {
    pub(crate) fn new(
        source: GitReadSource,
        viewer_user_id: Option<String>,
        view: &ViewId,
    ) -> Self {
        let record = &source.context.record;
        Self {
            repo: NativeRepo::from_record(record, source.repo_config, view),
            access: source.context.access,
            viewer_user_id,
        }
    }
}

pub(crate) struct NativeGitPusher {
    pub(super) repo: NativeRepo,
    access: RepositoryAccess,
    user_id: String,
    owner: String,
    repo_name: String,
    event_source: EventSource,
    awaits_first_push: bool,
}

impl NativeGitPusher {
    pub(crate) fn user_id(&self) -> &str {
        &self.user_id
    }

    pub(crate) fn awaits_first_push(&self) -> bool {
        self.awaits_first_push
    }

    pub(crate) fn repo_id(&self) -> &str {
        &self.repo.repo_id
    }
}

pub(crate) struct GitPushChange {
    pub(crate) ops: Vec<DeltaOp>,
    pub(crate) uploads: Vec<UploadedObject>,
    pub(crate) git_blobs: BTreeMap<ObjectId, String>,
    pub(crate) message: String,
}

pub(crate) async fn pusher(
    state: &AppState,
    headers: &HeaderMap,
    owner: &str,
    repo_name: &str,
    view: &ViewId,
) -> Result<NativeGitPusher, ApiError> {
    let user = if headers.contains_key(AUTHORIZATION) {
        git_read_scope_user(state, headers).await?
    } else {
        return Err(ApiError::unauthorized("Git push credentials required"));
    };
    let Some(source) = state
        .metadata
        .repositories()
        .git_read_source(owner, repo_name, Some(user.id.as_str()))
        .await?
    else {
        return Err(ApiError::not_found(format!(
            "repo {owner}/{repo_name} not found"
        )));
    };
    let access = source.context.access.clone();
    let lifecycle_state = source.context.record.lifecycle_state;
    let repo =
        access::native_repo_for_source(state, source, view, (owner, repo_name, false)).await?;
    let views = repo.repo_config.views();
    if !access::may_push_main(&access, lifecycle_state, views, view)
        && editable_requests(state, &repo, &access, &user.id)
            .await?
            .is_empty()
    {
        return Err(ApiError::forbidden(format!(
            "this account cannot push through the {} view",
            views.display_name(view)
        )));
    }
    Ok(NativeGitPusher {
        repo,
        access,
        user_id: user.id,
        owner: owner.to_string(),
        repo_name: repo_name.to_string(),
        event_source: crate::auth::scope::caller_event_source(headers),
        awaits_first_push: lifecycle_state == RepoLifecycleState::AwaitingFirstPush,
    })
}

async fn editable_requests(
    state: &AppState,
    repo: &NativeRepo,
    access: &RepositoryAccess,
    user_id: &str,
) -> Result<Vec<Request>, ApiError> {
    let candidates = state
        .metadata
        .requests()
        .branch_mutable_requests_with_invitee_status(&repo.repo_id, user_id)
        .await?;
    Ok(candidates
        .into_iter()
        .filter(|(request, is_invitee)| {
            request.view == repo.view
                && request_actor_can_edit_ref(
                    request,
                    user_id,
                    access.clone(),
                    *is_invitee,
                    repo.repo_config.views(),
                    &repo.view,
                )
        })
        .map(|(request, _)| request)
        .collect())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RequestRefs {
    Skip,
    Every,
    Editable { also: BTreeSet<String> },
    Prefixed(BTreeSet<String>),
    Named(BTreeSet<String>),
}

impl RequestRefs {
    pub(crate) fn listed(mut prefixes: BTreeSet<String>) -> Self {
        if prefixes.is_empty() {
            return Self::Every;
        }
        prefixes.retain(|prefix| {
            REQUEST_GIT_REF_PREFIX.starts_with(prefix.as_str())
                || prefix.starts_with(REQUEST_GIT_REF_PREFIX)
        });
        if prefixes.is_empty() {
            Self::Skip
        } else {
            Self::Prefixed(prefixes)
        }
    }

    pub(crate) fn pushed<'a>(refnames: impl IntoIterator<Item = &'a str>) -> Self {
        let branches = refnames
            .into_iter()
            .filter_map(|refname| refname.strip_prefix(REQUEST_GIT_REF_PREFIX))
            .map(str::to_string)
            .collect::<BTreeSet<_>>();
        if branches.is_empty() {
            Self::Skip
        } else {
            Self::Named(branches)
        }
    }

    pub(crate) async fn including_selected(
        self,
        state: &AppState,
        pusher: &NativeGitPusher,
        selection: Option<&RequestBasePublicationHeaders>,
    ) -> Result<Self, ApiError> {
        let Some(parent_id) = selection.and_then(|selection| selection.base.parent_request_id())
        else {
            return Ok(self);
        };
        let parent = readable_parent(state, pusher, parent_id).await?;
        let branch = parent.and_then(|parent| parent.change.map(|change| change.branch_name));
        Ok(match (self, branch) {
            (Self::Named(mut branches), Some(branch)) => {
                branches.insert(branch);
                Self::Named(branches)
            }
            (refs, _) => refs,
        })
    }

    pub(crate) fn with_editable(self) -> Self {
        let also = match self {
            Self::Named(branches) => branches,
            Self::Skip | Self::Every | Self::Editable { .. } | Self::Prefixed(_) => BTreeSet::new(),
        };
        Self::Editable { also }
    }

    fn selects(&self, request: &Request, editable: &BTreeSet<String>) -> bool {
        let Some(change) = request.change.as_ref() else {
            return false;
        };
        let branch = change.branch_name.as_str();
        match self {
            Self::Skip => false,
            Self::Every => true,
            Self::Editable { also } => editable.contains(&request.id) || also.contains(branch),
            Self::Prefixed(prefixes) => {
                let git_ref = format!("{REQUEST_GIT_REF_PREFIX}{branch}");
                prefixes
                    .iter()
                    .any(|prefix| git_ref.starts_with(prefix.as_str()))
            }
            Self::Named(branches) => branches.contains(branch),
        }
    }
}

async fn readable_requests(
    state: &AppState,
    repo: &NativeRepo,
    access: &RepositoryAccess,
    user_id: Option<&str>,
) -> Result<Vec<Request>, ApiError> {
    let views = repo.repo_config.views();
    Ok(state
        .metadata
        .requests()
        .git_fetch_requests(&repo.repo_id, user_id, &GitFetchCandidates::Every, &[])
        .await?
        .into_iter()
        .filter(|(request, invitee)| {
            let viewer = RequestViewer::new(access.clone(), user_id, *invitee);
            request.view == repo.view && request_readable_in_git(request, viewer, views, &repo.view)
        })
        .map(|(request, _)| request)
        .collect())
}

fn with_parents(readable: Vec<Request>, selected: impl Fn(&Request) -> bool) -> Vec<Request> {
    let mut chosen = readable
        .iter()
        .filter(|request| selected(request))
        .map(|request| request.id.clone())
        .collect::<BTreeSet<_>>();
    let mut pending = chosen.iter().cloned().collect::<Vec<_>>();
    while let Some(id) = pending.pop() {
        let parent = readable
            .iter()
            .find(|request| request.id == id)
            .and_then(|request| request.change.as_ref()?.base.parent_request_id());
        if let Some(parent) = parent
            && readable.iter().any(|request| request.id == parent)
            && chosen.insert(parent.to_string())
        {
            pending.push(parent.to_string());
        }
    }
    readable
        .into_iter()
        .filter(|request| chosen.contains(&request.id))
        .collect()
}

fn stacked_parent(
    request: &Request,
    revision: &NativeRequestRevision,
    latest: &[(Request, NativeRequestRevision)],
) -> Option<String> {
    let parent_id = request.change.as_ref()?.base.parent_request_id()?;
    let (_, parent) = latest.iter().find(|(parent, _)| parent.id == parent_id)?;
    (parent.base_zone_seqs == revision.base_zone_seqs && parent.tree_ops() == revision.base_ops)
        .then(|| parent_id.to_string())
}

async fn request_tips(
    state: &AppState,
    repo: &NativeRepo,
    (access, user_id): (&RepositoryAccess, Option<&str>),
    refs: &RequestRefs,
) -> Result<Vec<RequestTip>, ApiError> {
    if *refs == RequestRefs::Skip {
        return Ok(Vec::new());
    }
    let editable = match (refs, user_id) {
        (RequestRefs::Editable { .. }, Some(user_id)) => {
            editable_requests(state, repo, access, user_id)
                .await?
                .into_iter()
                .map(|request| request.id)
                .collect()
        }
        _ => BTreeSet::new(),
    };
    let readable = readable_requests(state, repo, access, user_id).await?;
    let chosen = with_parents(readable, |request| refs.selects(request, &editable));
    let ids = chosen
        .iter()
        .map(|request| request.id.clone())
        .collect::<Vec<_>>();
    let mut revisions = state
        .metadata
        .native_vcs()
        .latest_request_revisions(&ids)
        .await?;
    let latest = chosen
        .into_iter()
        .filter_map(|request| {
            let revision = revisions.remove(&request.id)?;
            Some((request, revision))
        })
        .collect::<Vec<_>>();
    let mut tips = Vec::new();
    for (request, revision) in &latest {
        let parent = stacked_parent(request, revision, &latest);
        let author_id = request.author_user_id.clone().unwrap_or_default();
        let branch = request.change()?.branch_name.as_str();
        match RequestTip::for_branch(branch, author_id, revision.clone()) {
            Some(tip) => tips.push(tip.stacked_on(parent)),
            None => tracing::warn!(
                request_id = %request.id,
                "skipping a request whose branch is not a valid Git ref"
            ),
        }
    }
    Ok(tips)
}

async fn export_with_requests(
    state: &AppState,
    repo: &NativeRepo,
    viewer: (&RepositoryAccess, Option<&str>),
    (refs, haves): (&RequestRefs, Option<&[String]>),
) -> Result<ExportedRepo, ApiError> {
    fetch_timing::phase(Phase::Metadata);
    let tips = request_tips(state, repo, viewer, refs).await?;
    match haves {
        None => git_export::list_refs(state, repo, tips).await,
        Some(haves) => {
            let tips = tips
                .into_iter()
                .map(RequestTip::with_room_alone)
                .collect::<Vec<_>>();
            git_export::export_for_push(state, repo, &tips, haves).await
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HistoryReach {
    Recent,
    RecentFirst,
    Full,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum GitRead {
    List(RequestRefs, Option<RefListing>),
    Fetch {
        wants: BTreeSet<String>,
        anchor_hints: Vec<String>,
        fetched: Vec<String>,
        negotiation: Option<MainNegotiation>,
        plain: Option<PlainFetch>,
        reach: HistoryReach,
    },
}

impl GitRead {
    pub(crate) fn reach(&self) -> HistoryReach {
        match self {
            Self::List(..) => HistoryReach::Recent,
            Self::Fetch { reach, .. } => *reach,
        }
    }
}

pub(crate) async fn export_for_read(
    state: &AppState,
    reader: &NativeGitReader,
    wanted: GitRead,
) -> Result<ExportedRepo, ApiError> {
    read_unchanged(state, &reader.repo, exported_read(state, reader, wanted)).await
}

async fn exported_read(
    state: &AppState,
    reader: &NativeGitReader,
    wanted: GitRead,
) -> Result<ExportedRepo, ApiError> {
    let viewer = (&reader.access, reader.viewer_user_id.as_deref());
    let repo = &reader.repo;
    let (wants, fetched, haves, reach) = match wanted {
        GitRead::List(refs, _) => {
            return export_with_requests(state, repo, viewer, (&refs, None)).await;
        }
        GitRead::Fetch {
            wants,
            anchor_hints,
            fetched,
            negotiation,
            reach,
            ..
        } => {
            if git_export::only_knows_retired_main(state, repo, &fetched, &anchor_hints).await? {
                let every = request_tips(state, repo, viewer, &RequestRefs::Every).await?;
                git_export::refuse_retired_main(state, repo, &every, &anchor_hints).await?;
            }
            if let Some(round) = negotiation
                && let Some(exported) =
                    git_export::negotiate_main(state, repo, &round, &anchor_hints).await?
            {
                let every = request_tips(state, repo, viewer, &RequestRefs::Every).await?;
                if !git_export::holds_request(state, repo, &every, &anchor_hints).await? {
                    return Ok(exported);
                }
            }
            (wants, fetched, anchor_hints, reach)
        }
    };
    fetch_timing::phase(Phase::Metadata);
    let suffices = git_export::main_suffices(state, repo, &wants, (&fetched, &haves)).await?;
    let (tips, held) = if suffices {
        (Vec::new(), Held::nothing(haves))
    } else {
        let every = request_tips(state, repo, viewer, &RequestRefs::Every).await?;
        git_export::narrowed(state, repo, every, (&wants, &haves)).await?
    };
    let haves = &held.haves;
    let exported = if reach == HistoryReach::Full {
        git_export::export_full_history(state, repo, &tips, haves).await?
    } else {
        let history = match (reach, fetched.is_empty()) {
            (HistoryReach::RecentFirst, _) => History::Listed(&wants),
            (_, true) => History::Recent(haves),
            (_, false) => History::Since(haves),
        };
        git_export::export_recorded(state, repo, &tips, history).await?
    };
    git_export::forget_unfetchable(state, repo, &wants, &exported).await;
    held.add_to(exported).await
}

pub(crate) async fn list_for_push(
    state: &AppState,
    pusher: &NativeGitPusher,
) -> Result<PushListing, ApiError> {
    fetch_timing::phase(Phase::Metadata);
    let viewer = (&pusher.access, Some(pusher.user_id.as_str()));
    read_unchanged(state, &pusher.repo, async {
        let tips = request_tips(
            state,
            &pusher.repo,
            viewer,
            &RequestRefs::Skip.with_editable(),
        )
        .await?;
        git_export::list_for_push(state, &pusher.repo, tips).await
    })
    .await
}

pub(crate) async fn export_for_push(
    state: &AppState,
    pusher: &NativeGitPusher,
    wanted: (&RequestRefs, Option<&[String]>),
) -> Result<ExportedRepo, ApiError> {
    let viewer = (&pusher.access, Some(pusher.user_id.as_str()));
    let exported = export_with_requests(state, &pusher.repo, viewer, wanted);
    read_unchanged(state, &pusher.repo, exported).await
}

pub(crate) async fn push_main(
    state: &AppState,
    pusher: &NativeGitPusher,
    heads: &ZoneSeqs,
    (change, first_commit): (GitPushChange, Option<NativeGitCommit>),
) -> Result<(), ApiError> {
    let writer = access::writer_for_user(
        state,
        pusher.user_id.clone(),
        &pusher.owner,
        &pusher.repo_name,
        &pusher.repo.view,
    )
    .await?;
    if writer.repo.policy_digest != pusher.repo.policy_digest {
        return Err(ApiError::conflict(
            "repository visibility policy changed during the push; fetch and push again",
        ));
    }
    let uploads = Uploads::verify(change.uploads)?;
    write::commit_git_push(
        state,
        &writer,
        change.message,
        (change.ops, uploads),
        (heads, first_commit.as_ref()),
    )
    .await
}

pub(crate) async fn editable_request(
    state: &AppState,
    pusher: &NativeGitPusher,
    branch: &str,
) -> Result<Request, ApiError> {
    editable_requests(state, &pusher.repo, &pusher.access, &pusher.user_id)
        .await?
        .into_iter()
        .find(|request| {
            request
                .change
                .as_ref()
                .is_some_and(|change| change.branch_name == branch)
        })
        .ok_or_else(|| {
            ApiError::not_found(format!(
                "no open request named {branch} accepts pushes from this account through this view"
            ))
        })
}

async fn readable_parent(
    state: &AppState,
    pusher: &NativeGitPusher,
    parent_id: &str,
) -> Result<Option<Request>, ApiError> {
    let requests = state.metadata.requests();
    let Some(parent) = requests.request_by_id(parent_id).await? else {
        return Ok(None);
    };
    if parent.repo_id != pusher.repo.repo_id || parent.view != pusher.repo.view {
        return Ok(None);
    }
    let invitee = requests
        .request_is_invitee(parent_id, &pusher.user_id)
        .await?;
    let viewer = RequestViewer::new(pusher.access.clone(), Some(&pusher.user_id), invitee);
    let views = pusher.repo.repo_config.views();
    Ok(request_readable_in_git(&parent, viewer, views, &pusher.repo.view).then_some(parent))
}

pub(crate) async fn unbuildable_parent(
    state: &AppState,
    pusher: &NativeGitPusher,
    parent_id: &str,
) -> ApiError {
    let parent = match readable_parent(state, pusher, parent_id).await {
        Ok(parent) => parent,
        Err(error) => return error,
    };
    ApiError::conflict(match parent.map(|parent| parent.state()) {
        Some(RequestState::Closed) => format!(
            "the parent request {parent_id} is closed, so this stacked request cannot take new revisions; reopen the parent, then push again"
        ),
        Some(RequestState::Merged) => format!(
            "the parent request {parent_id} was merged without the revision this request builds on; open a new request from main for this work"
        ),
        _ => UNBUILDABLE_PARENT.to_string(),
    })
}

pub(crate) async fn push_request(
    state: &AppState,
    pusher: &NativeGitPusher,
    (request, exported_revision_id): (&Request, Option<&str>),
    ((base_zone_seqs, base_revision_id), change, kept_old_tree): (
        (ZoneSeqs, Option<String>),
        GitPushChange,
        bool,
    ),
    selection: Option<&RequestBasePublicationHeaders>,
) -> Result<String, ApiError> {
    if let Some(selection) = selection {
        let parent_version = match selection.base.parent_request_id() {
            Some(parent_id) => {
                let parent = readable_parent(state, pusher, parent_id)
                    .await?
                    .ok_or_else(|| ApiError::conflict(UNBUILDABLE_PARENT))?;
                Some(parent.change()?.base_version)
            }
            None => None,
        };
        if request.change()?.base_version != selection.expected_base_version
            || parent_version != selection.expected_parent_base_version
        {
            return Err(ApiError::conflict(
                "the request or its selected base changed; sync and restack again",
            ));
        }
    }
    let author = access::request_author_for_user(
        state,
        pusher.user_id.clone(),
        (&pusher.owner, &pusher.repo_name, &pusher.repo.view),
        &request.id,
    )
    .await?;
    let current = state
        .metadata
        .native_vcs()
        .latest_request_revision(&request.id)
        .await?;
    if current.as_ref().map(|current| current.revision_id.as_str()) != exported_revision_id {
        return Err(ApiError::conflict(
            "the request has a newer revision than this push expected; fetch, then push again",
        ));
    }
    let body = NativeRequestRevisionRequest {
        base_zone_seqs,
        ops: change.ops,
        uploaded_objects: change.uploads,
        message: change.message,
        expected_incarnation_id: Some(pusher.repo.incarnation_id.clone()),
        expected_base_version: selection.map(|selection| selection.expected_base_version),
        base_revision_id,
        expected_head_oid: None,
    };
    let selected = selection.map(|selection| selection.base.clone());
    let upload = (body, selected, kept_old_tree);
    let stored = requests::upload_revision(state, author, upload, pusher.event_source).await?;
    Ok(stored.revision_id)
}

pub(crate) struct PushedCommit {
    pub(crate) revision_id: String,
    pub(crate) parent_oid: String,
    pub(crate) stacked_on: Option<String>,
    pub(crate) tree: PushedTree,
}

pub(crate) async fn remember_request_push(
    state: &AppState,
    pusher: &NativeGitPusher,
    request: &Request,
    pushed: PushedCommit,
) -> Result<(), ApiError> {
    let revision = state
        .metadata
        .native_vcs()
        .request_revision(&request.id, &pushed.revision_id)
        .await?;
    let author_id = request.author_user_id.clone().unwrap_or_default();
    let branch = request.change()?.branch_name.as_str();
    let Some(tip) =
        revision.and_then(|revision| RequestTip::for_branch(branch, author_id, revision))
    else {
        return Ok(());
    };
    git_export::remember_pushed(
        state,
        &pusher.repo,
        &tip.stacked_on(pushed.stacked_on),
        (&pushed.parent_oid, pushed.tree),
    )
    .await
}
