use super::{
    Content, ExportedTip, MAIN_GIT_REF, Plan, RequestTip, ZoneSeqs,
    anchored::{Known, known_tips},
    plan::is_pruned,
    tip_index,
};
use crate::{error::ApiError, state::AppState, vcs::access::NativeRepo};
use scope_domain::views::ZoneId;
use scope_postgres::db::{NativeExportSnapshot, native_state_key};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Mutex, MutexGuard, PoisonError},
};

const MAX_STARTS: usize = 4096;

type Floors = BTreeMap<ZoneId, u64>;

#[derive(Clone, Debug)]
pub(super) struct LoneStart {
    floors: Floors,
    oid: String,
}

pub(super) fn built<'a>(
    snapshot: &NativeExportSnapshot,
    (plan, oids): (&'a Plan, &[String]),
) -> BTreeMap<&'a str, LoneStart> {
    let floors = snapshot
        .zones
        .iter()
        .map(|(zone, export)| (zone.clone(), export.head.history_floor_seq))
        .collect::<Floors>();
    let lone = |start: &usize| {
        let start = &plan.commits[*start];
        let off_main = start.parent.is_none() && start.git_ref != MAIN_GIT_REF;
        off_main && matches!(start.content, Content::Full(_))
    };
    plan.request_tips
        .iter()
        .filter_map(|(git_ref, tip)| {
            let start = plan.commits[*tip].parent.filter(lone)?;
            let start = LoneStart {
                floors: floors.clone(),
                oid: oids[start].clone(),
            };
            Some((git_ref.as_str(), start))
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct StartKey {
    repo_id: String,
    incarnation_id: String,
    view: String,
    policy_digest: String,
    floors: Floors,
    base: String,
}

impl StartKey {
    fn new(repo: &NativeRepo, floors: &Floors, base: &ZoneSeqs) -> Self {
        Self {
            repo_id: repo.repo_id.clone(),
            incarnation_id: repo.incarnation_id.clone(),
            view: repo.view.as_str().to_string(),
            policy_digest: repo.policy_digest.clone(),
            floors: floors.clone(),
            base: native_state_key(base),
        }
    }
}

#[derive(Default)]
pub(super) struct KnownStarts(Mutex<HashMap<StartKey, String>>);

impl KnownStarts {
    fn starts(&self) -> MutexGuard<'_, HashMap<StartKey, String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn of(&self, repo: &NativeRepo, floors: &Floors, base: &ZoneSeqs) -> Option<String> {
        let key = StartKey::new(repo, floors, base);
        self.starts().get(&key).cloned()
    }

    pub(super) fn remember<'a>(
        &self,
        repo: &NativeRepo,
        built: impl Iterator<Item = &'a ExportedTip>,
    ) {
        let mut starts = self.starts();
        for tip in built {
            let Some(start) = &tip.lone_start else {
                continue;
            };
            if starts.len() >= MAX_STARTS {
                starts.clear();
            }
            let key = StartKey::new(repo, &start.floors, &tip.base_zone_seqs);
            starts.insert(key, start.oid.clone());
        }
    }
}

pub(super) async fn current_floors(
    state: &AppState,
    repo: &NativeRepo,
) -> Result<Floors, ApiError> {
    let store = state.metadata.native_vcs();
    let heads = store.zone_heads(&repo.repo_id, &repo.zones).await?;
    Ok(heads
        .into_iter()
        .map(|(zone, head)| (zone, head.history_floor_seq))
        .collect())
}

pub(super) async fn known_listing(
    state: &AppState,
    repo: &NativeRepo,
    mut tips: Vec<RequestTip>,
) -> Result<(Known, Vec<RequestTip>), ApiError> {
    let mut known = known_tips(state, repo, &tips, &[]).await?;
    let unanchored = |known: &Known, tip: &RequestTip| {
        !known.base_oids.contains_key(&native_state_key(tip.base()))
    };
    if !tips.iter().any(|tip| unanchored(&known, tip)) {
        return Ok((known, tips));
    }
    let floors = current_floors(state, repo).await?;
    tips.retain(|tip| !(unanchored(&known, tip) && is_pruned(repo, &floors, tip.base())));
    let recalled = tips
        .iter()
        .filter(|tip| unanchored(&known, tip))
        .filter_map(|tip| {
            let start = state.request_tips.starts.of(repo, &floors, tip.base())?;
            Some((native_state_key(tip.base()), start))
        })
        .collect::<Vec<_>>();
    if !recalled.is_empty() {
        known.base_oids.extend(recalled);
        known.commits = tip_index::resolve(state, &known.parents(repo), &tips).await?;
    }
    Ok((known, tips))
}
