use super::{
    Anchors, Blobs, MAIN_GIT_REF, MAX_EXPORT_BYTES, MAX_LINKED_BYTES, Plan, RequestTip, Room,
    blob_packs::{Packs, packed},
    plan::{self, PlannedRequest, RequestContext},
    refs_conflict, stack_depth, total_bytes, window,
};
use crate::{
    error::ApiError,
    git::fetch_timing::{self, Phase},
    runtime_budgets::LongHistory,
    state::AppState,
    vcs::access::NativeRepo,
};
use futures_util::StreamExt as _;
use scope_postgres::db::NativeExportSnapshot;
use scope_vcs::ObjectId;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

const CONCURRENT_REQUEST_LOADS: usize = 8;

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

struct Accepted<'a> {
    tip: &'a RequestTip,
    request: PlannedRequest,
    wanted: BTreeMap<ObjectId, u64>,
}

impl Accepted<'_> {
    fn bytes(&self) -> u64 {
        total_bytes(self.wanted.values())
    }
}

async fn request_packs(
    state: &AppState,
    repo: &NativeRepo,
    accepted: &[Accepted<'_>],
    at_once: usize,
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

struct Selection<'a> {
    requests: Vec<Accepted<'a>>,
    crowded: bool,
    main_bytes: u64,
}

async fn accept_requests<'a>(
    state: &AppState,
    repo: &NativeRepo,
    context: &mut RequestContext<'_>,
    requests: &'a [RequestTip],
) -> Result<Selection<'a>, ApiError> {
    let mut held = context.plan.sizes();
    let main_bytes = total_bytes(held.values());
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
        let Some(request) = plan::plan_request(state, repo, context, tip, parent.copied()).await?
        else {
            continue;
        };
        let limit = match main_bytes <= MAX_EXPORT_BYTES && tip.room == Room::Shared {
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
    Ok(Selection {
        requests: accepted,
        crowded,
        main_bytes,
    })
}

pub(super) struct Loaded<'a> {
    pub(super) main: Arc<Packs>,
    pub(super) packs: Vec<Arc<Packs>>,
    pub(super) extra: Blobs,
    pub(super) planned_tips: BTreeMap<&'a str, &'a RequestTip>,
    pub(super) long_history: Option<Arc<LongHistory>>,
    pub(super) crowded: bool,
}

pub(super) async fn load<'a>(
    state: &AppState,
    repo: &NativeRepo,
    plan: &mut Plan,
    snapshot: &NativeExportSnapshot,
    anchors: &Anchors,
    requests: &'a [RequestTip],
) -> Result<Loaded<'a>, ApiError> {
    let mut context = RequestContext {
        plan,
        snapshot,
        anchors,
        trees: BTreeMap::new(),
    };
    let mut selection = accept_requests(state, repo, &mut context, requests).await?;
    let limited_history = context.plan.shortened || selection.main_bytes > MAX_EXPORT_BYTES;
    if selection.crowded && limited_history && window::making_room(context.plan, anchors) {
        selection = accept_requests(state, repo, &mut context, requests).await?;
    }
    let since_held_commit = limited_history && matches!(anchors.reach, window::Reach::Since(_));
    let explicitly_requested = requests.iter().any(|tip| tip.room == Room::Asked);
    if selection.crowded && (since_held_commit || explicitly_requested) {
        return Err(ApiError::payload_too_large(window::TOO_MUCH_AT_ONCE));
    }
    selection
        .load_packs(state, repo, plan, explicitly_requested)
        .await
}

impl<'a> Selection<'a> {
    async fn load_packs(
        self,
        state: &AppState,
        repo: &NativeRepo,
        plan: &mut Plan,
        explicitly_requested: bool,
    ) -> Result<Loaded<'a>, ApiError> {
        let accepted = self.requests;
        let main_bytes = self.main_bytes;
        let together = main_bytes.saturating_add(accepted.iter().map(Accepted::bytes).sum());
        let long_history = if main_bytes > MAX_EXPORT_BYTES
            || (explicitly_requested && together > MAX_EXPORT_BYTES)
        {
            let slot = state.runtime_budgets.admit_long_history(&repo.repo_id);
            Some(Arc::new(slot.await?))
        } else {
            None
        };
        let long_main = long_history
            .clone()
            .filter(|_| main_bytes > MAX_EXPORT_BYTES);
        let main = packed(state, repo, None, (plan.sizes(), long_main)).await?;
        let parents = accepted
            .iter()
            .map(|accepted| accepted.tip.revision.request_id.as_str())
            .collect::<BTreeSet<_>>();
        let at_once = match together {
            0..=MAX_EXPORT_BYTES => CONCURRENT_REQUEST_LOADS,
            _ => 1,
        };
        let loaded = request_packs(state, repo, &accepted, at_once).await;
        fetch_timing::phase(Phase::Metadata);
        let mut available = main.oids().keys().copied().collect::<BTreeSet<_>>();
        let mut packs = vec![main.clone()];
        let mut extra = Blobs::new();
        let mut planned_tips = BTreeMap::<&str, &RequestTip>::new();
        for (Accepted { tip, request, .. }, loaded) in accepted.into_iter().zip(loaded) {
            let git_ref = tip.git_ref.as_str();
            match loaded {
                Ok(loaded) => {
                    available.extend(loaded.oids().keys());
                    packs.push(loaded);
                    let orphaned = tip
                        .parent
                        .as_deref()
                        .is_some_and(|id| parents.contains(id) && !planned_tips.contains_key(id));
                    if orphaned || request.sizes().keys().any(|id| !available.contains(id)) {
                        tracing::warn!(
                            git_ref,
                            "skipping a Git request ref that needs another skipped request"
                        );
                        continue;
                    }
                    available.extend(request.blobs.keys());
                    planned_tips.insert(&tip.revision.request_id, tip);
                    request.append_to(plan, &mut extra);
                }
                Err(error) => {
                    let reason = error.operator_diagnostic();
                    tracing::warn!(git_ref, %reason, "skipping a Git request ref that cannot be exported");
                }
            }
        }
        Ok(Loaded {
            main,
            packs,
            extra,
            planned_tips,
            long_history,
            crowded: self.crowded,
        })
    }
}
