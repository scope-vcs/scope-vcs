use super::{
    access::{NativeRepo, NativeRequestAuthor},
    objects::{self, Uploads},
    paths, read, rebuild,
    revisions::{self, BaseSeqs, RevisionSide},
    storage,
};
use crate::{
    after_commit::AfterCommit, error::ApiError, operation_analytics::request_stack_depth,
    repo_events::RepoChangeReason, state::AppState,
};
use scope_domain::{
    repository::{RepositoryIncarnation, access::RepositoryAccessContext},
    requests::{RecordRequestRevisionInput, Request, RequestBase, RequestRevisionGitFacts},
};
use scope_postgres::db::{
    NativeRequestRevision, NativeRequestUpload, NativeZoneOps, RepositoryReadPolicy,
    RequestBasePublicationFacts, RequestParentPublicationFacts, RequestStackChildFacts,
    compose_ops, ops_contain,
};
use scope_product_analytics::{EventSource, ProductEvent, RequestRevisionKind};
use scope_vcs::{NativeRequestRevisionRequest, NativeRequestRevisionResponse, native_revision_oid};

const MAX_REVISION_MESSAGE_BYTES: usize = 64 * 1024;

async fn parent_revision(
    state: &AppState,
    request: &Request,
) -> Result<Option<NativeRequestRevision>, ApiError> {
    let RequestBase::Request { request_id, .. } = &request.change()?.base else {
        return Ok(None);
    };
    Ok(state
        .metadata
        .native_vcs()
        .latest_request_revision(request_id)
        .await?)
}

async fn pinned_tree(state: &AppState, request: &Request) -> Result<NativeZoneOps, ApiError> {
    let store = state.metadata.native_vcs();
    if let Some(revision) = store.latest_request_revision(&request.id).await? {
        return Ok(revision.base_ops);
    }
    let RequestBase::Request {
        request_id,
        revision_id,
        ..
    } = &request.change()?.base
    else {
        return Ok(NativeZoneOps::new());
    };
    Ok(store
        .request_revision(request_id, revision_id)
        .await?
        .map(|pinned| pinned.tree_ops())
        .unwrap_or_default())
}

async fn parent_facts(
    state: &AppState,
    repo: &NativeRepo,
    request: &Request,
    parent_revision: Option<&NativeRequestRevision>,
    (base, repinned): (&BaseSeqs, bool),
) -> Result<Option<RequestBasePublicationFacts>, ApiError> {
    let RequestBase::Request {
        request_id,
        revision_id,
        ..
    } = &request.change()?.base
    else {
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
    let parent_contains_pin = repinned
        || revision.revision_id == *revision_id
        || ops_contain(&revision.tree_ops(), &pinned_tree(state, request).await?);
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
            expected_repo_change_version: state
                .metadata
                .native_vcs()
                .repository_change_version(&repo.repo_id)
                .await?
                .ok_or_else(|| ApiError::not_found("repository not found"))?,
        },
    )))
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
        let seq = claimed.get(&zone).copied().unwrap_or(head.head_seq);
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
    let repo = NativeRepo::new(
        context.record.id.clone(),
        context.record.incarnation_id.clone(),
        policy.repo_config.clone(),
        context.views.full(),
    );
    rebuild::ensure_current_policy(state, &repo).await?;
    Ok(policy)
}

pub(crate) async fn child_facts(
    state: &AppState,
    request: &Request,
    (head_oid, tree): (&str, &NativeZoneOps),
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
            parent_contains_pin: ops_contain(tree, &pinned_tree(state, &child).await?),
            main_contains_pin: false,
            contained_main_oid: None,
            accepted_view_main_oid: None,
            contained_main_descends_from_ancestor: false,
        });
    }
    Ok(facts)
}

pub(super) async fn upload_revision(
    state: &AppState,
    author: NativeRequestAuthor,
    body: NativeRequestRevisionRequest,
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
    let zone_ops: NativeZoneOps = paths::zone_ops(&repo.repo_config, &repo.view, &body.ops)?;
    let (base, at_head) = base_seqs(state, &repo, &body.base_zone_seqs).await?;
    let parent = parent_revision(state, &request).await?;
    if let Some(pinned) = &body.base_revision_id
        && parent.as_ref().map(|parent| &parent.revision_id) != Some(pinned)
    {
        return Err(ApiError::conflict(
            "the parent request has a newer revision; push again",
        ));
    }
    let base_ops = parent
        .as_ref()
        .map(NativeRequestRevision::tree_ops)
        .unwrap_or_default();
    let uploads = Uploads::verify(body.uploaded_objects)?;
    let to_store = objects::verify_possession(
        state,
        (&repo.repo_id, Some(&request.id)),
        &zone_ops,
        &uploads,
    )
    .await?;
    let head_oid = native_revision_oid(
        &repo.incarnation_id,
        &request.id,
        &base,
        &body.ops,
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
    let contained_main_oid = if at_head {
        state
            .metadata
            .native_vcs()
            .main_oid(&repo.repo_id, &repo.zones)
            .await?
    } else {
        None
    };
    let repinned = body.base_revision_id.is_some();
    let tree = compose_ops(&[&base_ops, &zone_ops]);
    let stack = (
        parent_facts(state, &repo, &request, parent.as_ref(), (&base, repinned)).await?,
        child_facts(state, &request, (&head_oid, &tree)).await?,
    );
    let staged = storage::stage(state, repo.incarnation(), to_store).await?;
    let slabs = staged.slabs.clone();
    let totals = diff_stat.totals();
    let recorded = state
        .metadata
        .requests()
        .record_native_request_revision(
            RecordRequestRevisionInput {
                new_base: None,
                new_base_stack_depth: None,
                request_id: request.id.clone(),
                actor_user_id: author_id.clone(),
                expected_old_head_oid: Some(change.head_oid.clone()),
                new_head_oid: head_oid.clone(),
                git_facts: RequestRevisionGitFacts {
                    contains_old_head: true,
                    contained_main_oid,
                    contained_main_descends_from_base: true,
                },
                event_id: crate::persistence_ids::generate_prefixed_id("event_request_revision")?,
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
            AfterCommit::request_summary(&incarnation, RepoChangeReason::RequestRevised),
            AfterCommit::request_state(&incarnation, &mutation.request),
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
