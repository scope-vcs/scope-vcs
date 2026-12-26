use super::{
    MAIN_GIT_REF, MAX_EXPORT_BYTES, MAX_LINKED_BYTES, RequestTip, Room,
    blob_packs::{Packs, packed},
    plan::{self, PlannedRequest},
    refs_conflict, stack_depth, total_bytes,
};
use crate::{error::ApiError, state::AppState, vcs::access::NativeRepo};
use futures_util::StreamExt as _;
use scope_vcs::ObjectId;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub(super) const CONCURRENT_REQUEST_LOADS: usize = 8;

fn reserve(
    request: &PlannedRequest,
    (held, limit): (&mut BTreeMap<ObjectId, u64>, u64),
) -> Option<BTreeMap<ObjectId, u64>> {
    let mut wanted = request.sizes();
    wanted.retain(|id, _| !held.contains_key(id));
    let extra = request
        .blobs
        .iter()
        .map(|(id, bytes)| (*id, bytes.len() as u64))
        .filter(|(id, _)| !held.contains_key(id));
    let added = wanted
        .iter()
        .map(|(id, size)| (*id, *size))
        .chain(extra)
        .collect::<BTreeMap<_, _>>();
    if total_bytes(held.values()).saturating_add(total_bytes(added.values())) > limit {
        return None;
    }
    held.extend(added);
    Some(wanted)
}

pub(super) struct Accepted<'a> {
    pub(super) tip: &'a RequestTip,
    pub(super) request: PlannedRequest,
    wanted: BTreeMap<ObjectId, u64>,
}

impl Accepted<'_> {
    pub(super) fn bytes(&self) -> u64 {
        total_bytes(self.wanted.values())
    }
}

pub(super) async fn request_packs(
    state: &AppState,
    repo: &NativeRepo,
    (accepted, at_once): (&[Accepted<'_>], usize),
) -> Vec<Result<Arc<Packs>, ApiError>> {
    let loads = accepted
        .iter()
        .map(|accepted| {
            let request_id = Some(accepted.tip.revision.request_id.as_str());
            packed(state, repo, request_id, (accepted.wanted.clone(), None))
        })
        .collect::<Vec<_>>();
    futures_util::stream::iter(loads)
        .buffered(at_once)
        .collect()
        .await
}

pub(super) async fn accept_requests<'a>(
    state: &AppState,
    repo: &NativeRepo,
    (plan, snapshot, anchors, trees): plan::Context<'_>,
    requests: &'a [RequestTip],
) -> Result<(Vec<Accepted<'a>>, bool), ApiError> {
    let mut held = plan.sizes();
    let main_fits = total_bytes(held.values()) <= MAX_EXPORT_BYTES;
    let mut crowded = false;
    let mut tips = requests.iter().collect::<Vec<_>>();
    tips.sort_by_cached_key(|tip| (stack_depth(tip, requests), tip.git_ref.clone()));
    let mut refs = BTreeSet::from([MAIN_GIT_REF]);
    let mut parents = BTreeMap::<&str, &RequestTip>::new();
    let mut accepted = Vec::new();
    for tip in tips {
        let git_ref = tip.git_ref.as_str();
        if refs.iter().any(|kept| refs_conflict(kept, git_ref)) {
            tracing::warn!(
                git_ref,
                "skipping a Git request ref that collides with another ref"
            );
            continue;
        }
        let parent = tip.parent.as_deref().and_then(|id| parents.get(id));
        let context = (plan, snapshot, anchors, &mut *trees);
        let Some(request) = plan::plan_request(state, repo, context, tip, parent.copied()).await?
        else {
            continue;
        };
        let limit = match main_fits && tip.room == Room::Shared {
            true => MAX_EXPORT_BYTES,
            false => MAX_LINKED_BYTES,
        };
        let Some(wanted) = reserve(&request, (&mut held, limit)) else {
            tracing::warn!(
                git_ref,
                "a Git request ref does not fit beside this much main history"
            );
            crowded = true;
            continue;
        };
        refs.insert(git_ref);
        parents.insert(&tip.revision.request_id, tip);
        accepted.push(Accepted {
            tip,
            request,
            wanted,
        });
    }
    Ok((accepted, crowded))
}
