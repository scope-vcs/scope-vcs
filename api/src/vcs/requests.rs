use super::{
    access::{NativeRepo, NativeRequestAuthor},
    objects::{self, Uploads},
    read, rebuild,
    revisions::{self, BaseSeqs, RevisionSide},
    storage, write,
};
use crate::{
    after_commit::{AfterCommit, Wakeup},
    error::ApiError,
    git::fetch_timing::{self, Phase},
    operation_analytics::request_stack_depth,
    repo_events::RepoChangeReason,
    state::AppState,
};
use scope_domain::{
    repository::{RepositoryIncarnation, access::RepositoryAccessContext},
    requests::{RecordRequestRevisionInput, Request, RequestBase, RequestRevisionGitFacts},
};
use scope_postgres::db::{
    NativeRequestRevision, NativeRequestUpload, NativeZoneOps, RepositoryReadPolicy,
    RequestBasePublicationFacts, RequestParentPublicationFacts, RequestStackChildFacts,
    compose_ops,
};
use scope_product_analytics::{EventSource, ProductEvent, RequestRevisionKind};
use scope_vcs::{NativeRequestRevisionRequest, NativeRequestRevisionResponse, native_revision_oid};

const MAX_REVISION_MESSAGE_BYTES: usize = 64 * 1024;

async fn parent_revision(
    state: &AppState,
    base: &RequestBase,
) -> Result<Option<NativeRequestRevision>, ApiError> {
    let RequestBase::Request { request_id, .. } = base else {
        return Ok(None);
    };
    Ok(state
        .metadata
        .native_vcs()
        .latest_request_revision(request_id)
        .await?)
}

async fn lineage_contains(
    state: &AppState,
    base: &RequestBase,
    latest_revision_id: Option<&str>,
) -> Result<bool, ApiError> {
    let RequestBase::Request {
        request_id,
        revision_id,
        ..
    } = base
    else {
        return Ok(false);
    };
    if latest_revision_id == Some(revision_id.as_str()) {
        return Ok(true);
    }
    Ok(state
        .metadata
        .native_vcs()
        .request_lineage_contains(request_id, revision_id)
        .await?)
}

async fn repo_change_version(state: &AppState, repo: &NativeRepo) -> Result<u64, ApiError> {
    state
        .metadata
        .native_vcs()
        .repository_change_version(&repo.repo_id)
        .await?
        .ok_or_else(|| ApiError::not_found("repository not found"))
}

async fn parent_facts(
    state: &AppState,
    repo: &NativeRepo,
    target: &RequestBase,
    parent_revision: Option<&NativeRequestRevision>,
    (base, repinned): (&BaseSeqs, bool),
) -> Result<Option<RequestBasePublicationFacts>, ApiError> {
    let RequestBase::Request { request_id, .. } = target else {
        return Ok(None);
    };
    let unavailable = || ApiError::conflict("the parent request has no pushed revision");
    let parent = state
        .metadata
        .requests()
        .request_by_id(request_id)
        .await?
        .ok_or_else(unavailable)?;
    let revision = parent_revision.ok_or_else(unavailable)?;
    let change = parent.change()?;
    let parent_contains_pin =
        repinned || lineage_contains(state, target, Some(&revision.revision_id)).await?;
    let child_contains_pin = revision
        .base_zone_seqs
        .iter()
        .all(|(zone, seq)| base.get(zone).is_some_and(|child| child >= seq));
    Ok(Some(RequestBasePublicationFacts::Request(
        RequestParentPublicationFacts {
            request_id: parent.id.clone(),
            revision_id: revision.revision_id.clone(),
            head_oid: change.head_oid.clone(),
            base_version: change.base_version,
            parent_contains_pin,
            child_contains_pin,
            expected_repo_change_version: repo_change_version(state, repo).await?,
        },
    )))
}

fn selected_base(
    request: &Request,
    selected: Option<RequestBase>,
    (parent, proven): (Option<&NativeRequestRevision>, Option<&str>),
    contained_main_oid: Option<&String>,
) -> Result<Option<RequestBase>, ApiError> {
    match selected {
        Some(RequestBase::Main { .. }) => {
            let review_base_oid = contained_main_oid.cloned().ok_or_else(|| {
                ApiError::conflict(
                    "main moved during the restack; fetch main, restack, and push again",
                )
            })?;
            Ok(Some(RequestBase::Main { review_base_oid }))
        }
        Some(base) => Ok(Some(base)),
        None => Ok(match (&request.change()?.base, parent) {
            (
                RequestBase::Request {
                    request_id,
                    revision_id,
                    ..
                },
                Some(parent),
            ) if parent.revision_id != *revision_id
                && proven == Some(parent.revision_id.as_str()) =>
            {
                Some(RequestBase::Request {
                    request_id: request_id.clone(),
                    revision_id: parent.revision_id.clone(),
                    head_oid: parent.head_oid.clone(),
                })
            }
            _ => None,
        }),
    }
}

fn revision_git_facts(
    previous: Option<&NativeRequestRevision>,
    (base, base_ops): (&BaseSeqs, &NativeZoneOps),
    (old_base, new_base): (&RequestBase, Option<&RequestBase>),
    (kept_old_tree, contained_main_oid): (bool, Option<String>),
) -> RequestRevisionGitFacts {
    let Some(previous) = previous else {
        return RequestRevisionGitFacts {
            contains_old_head: true,
            contained_main_oid,
            contained_main_descends_from_base: true,
        };
    };
    let rebased = new_base.is_some_and(|new_base| new_base != old_base)
        || previous.base_zone_seqs != *base
        || previous.base_ops != *base_ops;
    let descends = previous
        .base_zone_seqs
        .iter()
        .all(|(zone, seq)| base.get(zone).is_some_and(|new| new >= seq));
    RequestRevisionGitFacts {
        contains_old_head: kept_old_tree && !rebased,
        contained_main_oid,
        contained_main_descends_from_base: descends,
    }
}

async fn base_seqs(
    state: &AppState,
    repo: &NativeRepo,
    claimed: &BaseSeqs,
) -> Result<(BaseSeqs, bool), ApiError> {
    if let Some(zone) = claimed.keys().find(|zone| !repo.zones.contains(zone)) {
        return Err(ApiError::bad_request(format!(
            "zone {zone} is not part of this request's view"
        )));
    }
    let heads = state
        .metadata
        .native_vcs()
        .zone_heads(&repo.repo_id, &repo.zones)
        .await?;
    let mut base = BaseSeqs::new();
    let mut current = true;
    for (zone, head) in heads {
        let seq = read::claimed_seq(claimed, &zone, head.head_seq);
        if seq > head.head_seq {
            return Err(ApiError::conflict(format!(
                "zone {zone} is at sequence {}, not {seq}; sync and retry",
                head.head_seq
            )));
        }
        read::ensure_after_floor(&zone, seq, &head)?;
        current &= seq == head.head_seq;
        base.insert(zone, seq);
    }
    Ok((base, current))
}

pub(crate) async fn current_policy(
    state: &AppState,
    context: &RepositoryAccessContext,
) -> Result<RepositoryReadPolicy, ApiError> {
    let policy = state
        .metadata
        .repositories()
        .repository_policy_config(context)
        .await?;
    let repo = NativeRepo::from_record(
        &context.record,
        policy.repo_config.clone(),
        context.views.full(),
    );
    rebuild::ensure_current_policy(state, &repo).await?;
    Ok(policy)
}

pub(crate) async fn child_facts(
    state: &AppState,
    request: &Request,
    head_oid: &str,
) -> Result<Vec<RequestStackChildFacts>, ApiError> {
    let children = state
        .metadata
        .requests()
        .request_stack_children(&request.id)
        .await?;
    let mut facts = Vec::with_capacity(children.len());
    for child in children {
        let change = child.change()?;
        facts.push(RequestStackChildFacts {
            parent_head_oid: head_oid.to_string(),
            request_id: child.id.clone(),
            head_oid: change.head_oid.clone(),
            base_version: change.base_version,
            parent_contains_pin: lineage_contains(state, &change.base, None).await?,
            main_contains_pin: false,
            contained_main_oid: None,
            accepted_view_main_oid: None,
            contained_main_descends_from_ancestor: false,
        });
    }
    Ok(facts)
}

fn already_stored<'a>(
    request: &Request,
    expected_head_oid: Option<&str>,
    current: Option<&'a NativeRequestRevision>,
    (base, base_ops, zone_ops): (&BaseSeqs, &NativeZoneOps, &NativeZoneOps),
    repinning: bool,
) -> Result<Option<&'a NativeRequestRevision>, ApiError> {
    let Some(expected) = expected_head_oid else {
        return Ok(None);
    };
    let same = current.filter(|current| {
        !repinning
            && current.base_zone_seqs == *base
            && current.base_ops == *base_ops
            && current.zone_ops == *zone_ops
    });
    let head = current.map_or(request.head_oid(), |current| Some(&current.head_oid));
    if same.is_none() && head != Some(expected) {
        return Err(ApiError::conflict(
            "the request has a newer revision than this push expected; push again to see it before replacing it",
        ));
    }
    Ok(same)
}

pub(super) async fn upload_revision(
    state: &AppState,
    author: NativeRequestAuthor,
    (body, selected, kept_old_tree): (NativeRequestRevisionRequest, Option<RequestBase>, bool),
    source: EventSource,
) -> Result<NativeRequestRevisionResponse, ApiError> {
    let NativeRequestAuthor {
        repo,
        author_id,
        request,
    } = author;
    if body
        .expected_incarnation_id
        .as_ref()
        .is_some_and(|expected| *expected != repo.incarnation_id)
    {
        return Err(ApiError::conflict(
            "repository was recreated; clone again with scope clone --native",
        ));
    }
    if body.message.len() > MAX_REVISION_MESSAGE_BYTES {
        return Err(ApiError::bad_request(format!(
            "a revision message can be at most {MAX_REVISION_MESSAGE_BYTES} bytes"
        )));
    }
    let change = request.change()?;
    if body
        .expected_base_version
        .is_some_and(|expected| expected != change.base_version)
    {
        return Err(ApiError::conflict(
            "the request base changed; sync and push again",
        ));
    }
    rebuild::ensure_current_policy(state, &repo).await?;
    let zone_ops: NativeZoneOps = write::zone_ops(&repo.repo_config, &repo.view, &body.ops)?;
    let (base, at_head) = base_seqs(state, &repo, &body.base_zone_seqs).await?;
    let target = selected.as_ref().unwrap_or(&change.base);
    let parent = parent_revision(state, target).await?;
    let previous = state
        .metadata
        .native_vcs()
        .latest_request_revision(&request.id)
        .await?;
    let pinned = match target {
        RequestBase::Request { revision_id, .. } => Some(revision_id),
        RequestBase::Main { .. } => None,
    };
    if let Some(pinned) = body.base_revision_id.as_ref().or(pinned)
        && parent.as_ref().map(|parent| &parent.revision_id) != Some(pinned)
    {
        return Err(ApiError::conflict(
            "the parent request has a newer revision; restack onto it, then push again",
        ));
    }
    let base_ops = parent
        .as_ref()
        .map(NativeRequestRevision::tree_ops)
        .unwrap_or_default();
    let repinning = selected.is_some()
        || body
            .base_revision_id
            .as_ref()
            .is_some_and(|id| Some(id) != pinned);
    let stored = already_stored(
        &request,
        body.expected_head_oid.as_deref(),
        previous.as_ref(),
        (&base, &base_ops, &zone_ops),
        repinning,
    )?;
    let uploads = Uploads::verify(body.uploaded_objects)?;
    let to_store = objects::verify_possession(
        state,
        (&repo.repo_id, Some(&request.id)),
        &zone_ops,
        &uploads,
    )
    .await?;
    let tree = compose_ops(&[&base_ops, &zone_ops]);
    let tree_ops = tree.into_values().flatten().collect::<Vec<_>>();
    let head_oid = native_revision_oid(
        &repo.incarnation_id,
        &request.id,
        &base,
        &tree_ops,
        &body.message,
    );
    let overlay = Some(&base_ops);
    let changed = revisions::changes(
        state,
        &repo.repo_id,
        (
            RevisionSide {
                base: &base,
                overlay,
                ops: None,
            },
            RevisionSide {
                base: &base,
                overlay,
                ops: Some(&zone_ops),
            },
        ),
        &revisions::touched(&[&zone_ops]),
    )
    .await?;
    let diff_stat = revisions::diff_stat(state, &repo, &changed, uploads.blobs()).await?;
    let totals = diff_stat.totals();
    if let Some(stored) = stored {
        return Ok(NativeRequestRevisionResponse {
            request_id: request.id,
            revision_id: stored.revision_id.clone(),
            head_oid: stored.head_oid.clone(),
            base_zone_seqs: base,
            changed_files: totals.changed_files,
            additions: totals.additions,
            deletions: totals.deletions,
        });
    }
    let main_head_oid = if at_head {
        state
            .metadata
            .native_vcs()
            .main_oid(&repo.repo_id, &repo.zones)
            .await?
    } else {
        None
    };
    let contained_main_oid = if main_head_oid.is_some() {
        main_head_oid.clone()
    } else if let (RequestBase::Request { request_id, .. }, Some(parent)) =
        (target, parent.as_ref())
        && parent.base_zone_seqs == base
    {
        state
            .metadata
            .requests()
            .request_by_id(request_id)
            .await?
            .and_then(|parent| parent.change().ok().map(|c| c.main_ancestor_oid.clone()))
    } else if previous
        .as_ref()
        .is_some_and(|previous| previous.base_zone_seqs == base)
    {
        Some(change.main_ancestor_oid.clone())
    } else {
        None
    };
    let proven = (parent.as_ref(), body.base_revision_id.as_deref());
    let new_base = selected_base(&request, selected, proven, main_head_oid.as_ref())?;
    let git_facts = revision_git_facts(
        previous.as_ref(),
        (&base, &base_ops),
        (&change.base, new_base.as_ref()),
        (kept_old_tree, contained_main_oid),
    );
    let base_facts = match &new_base {
        Some(RequestBase::Main { review_base_oid }) => Some(RequestBasePublicationFacts::Main {
            main_head_oid: review_base_oid.clone(),
            child_contains_main: true,
            expected_repo_change_version: repo_change_version(state, &repo).await?,
        }),
        Some(target) => {
            let repinned = (&base, true);
            parent_facts(state, &repo, target, parent.as_ref(), repinned).await?
        }
        None => {
            let repinned = (&base, body.base_revision_id.is_some());
            parent_facts(state, &repo, &change.base, parent.as_ref(), repinned).await?
        }
    };
    let mut children = child_facts(state, &request, &head_oid).await?;
    if !git_facts.contains_old_head {
        for child in &mut children {
            child.parent_contains_pin = false;
        }
    }
    let stack = (base_facts, children);
    fetch_timing::phase(Phase::Store);
    let staged = storage::stage(state, repo.incarnation(), to_store).await?;
    fetch_timing::phase(Phase::Publish);
    let slabs = staged.slabs.clone();
    let recorded = state
        .metadata
        .requests()
        .record_native_request_revision(
            RecordRequestRevisionInput {
                new_base,
                new_base_stack_depth: None,
                request_id: request.id.clone(),
                actor_user_id: author_id.clone(),
                expected_old_head_oid: Some(change.head_oid.clone()),
                new_head_oid: head_oid.clone(),
                git_facts,
                event_id: crate::persistence::generate_prefixed_id("event_request_revision")?,
                body: Some(body.message.trim().to_string()).filter(|note| !note.is_empty()),
                now_unix: crate::persistence::unix_now()?,
            },
            &request,
            stack,
            NativeRequestUpload {
                incarnation_id: repo.incarnation_id.clone(),
                repo_config: repo.repo_config.clone(),
                base_zone_seqs: base.clone(),
                base_ops,
                zone_ops,
                message: body.message,
                slabs: staged.slabs,
                objects: staged.objects,
                diff_stat,
            },
        )
        .await;
    let mutation = match recorded {
        Ok(mutation) => mutation,
        Err(error) => {
            storage::discard_unless_ambiguous(state, &slabs, &error).await;
            return Err(error.into());
        }
    };
    if let Ok(incarnation) =
        RepositoryIncarnation::new(repo.repo_id.clone(), repo.incarnation_id.clone())
    {
        state.after_commit([
            AfterCommit::Analytics(ProductEvent::request_revised(
                &author_id,
                &repo.incarnation_id,
                &request.id,
                request.view.clone(),
                source,
                RequestRevisionKind::Push,
                request_stack_depth(&mutation.request),
            )),
            AfterCommit::request_change(
                &incarnation,
                &request.view,
                RepoChangeReason::RequestRevised,
            ),
            AfterCommit::request_state(&incarnation, &mutation.request),
            AfterCommit::Wake(Wakeup::RequestDependencyDiffs),
        ]);
    }
    crate::use_cases::request_auto_merge::after_auto_merges_stopped(
        state,
        mutation.stopped_auto_merges.iter().cloned(),
    );
    if let Some(record) = state
        .metadata
        .repositories()
        .repository_record(&repo.repo_id)
        .await?
    {
        crate::use_cases::request_checks::refresh_checks_in_background(
            state,
            &record,
            &mutation.request,
        );
    }
    Ok(NativeRequestRevisionResponse {
        request_id: request.id,
        revision_id: mutation.revision.id,
        head_oid,
        base_zone_seqs: base,
        changed_files: totals.changed_files,
        additions: totals.additions,
        deletions: totals.deletions,
    })
}
