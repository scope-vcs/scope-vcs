use super::{
    Anchor, ExportedRepo, History, RequestTip, Room,
    anchored::{export_recorded, with_ancestors},
    commit_objects,
    tip_index::{self, TipParents},
};
use crate::{error::ApiError, state::AppState};
use std::collections::{BTreeMap, BTreeSet};

const MAX_FUTILE_TURNS: usize = 16;

type Commits = BTreeMap<String, Anchor>;

async fn remember_tips(
    state: &AppState,
    parents: &TipParents<'_>,
    tips: &[RequestTip],
    exported: &ExportedRepo,
) -> Result<Commits, ApiError> {
    let built = tips
        .iter()
        .filter_map(|tip| {
            let exported = exported.request_tips.get(&tip.revision.request_id)?;
            Some((tip, exported.oid.clone()))
        })
        .collect::<Vec<_>>();
    let oids = built.iter().map(|(_, oid)| oid.clone()).collect::<Vec<_>>();
    let path = exported.repo.clone();
    let timeout = state.runtime_budgets.git_command_timeout();
    let objects = crate::git::run_blocking(move || {
        let oids = oids.iter().map(String::as_str).collect::<Vec<_>>();
        commit_objects(&path, &oids, timeout)
    })
    .await?;
    let commits = built
        .into_iter()
        .zip(objects)
        .map(|((tip, oid), object)| (tip, Anchor { oid, object }))
        .collect::<Vec<_>>();
    let exported_tips = exported.request_tips.values();
    state
        .request_tips
        .starts
        .remember(parents.repo, exported_tips);
    let by_request = commits
        .iter()
        .map(|(tip, commit)| (tip.revision.request_id.clone(), commit.clone()))
        .collect();
    tip_index::remember(state, parents, commits).await;
    Ok(by_request)
}

pub(super) async fn build_in_turns(
    state: &AppState,
    parents: &TipParents<'_>,
    (mut tips, already_locked): (Vec<RequestTip>, bool),
) -> Result<(Vec<RequestTip>, Commits, Option<ExportedRepo>), ApiError> {
    let lock = state.request_tips.building(parents.repo);
    let mut one_listing_at_a_time = None;
    let mut commits = Commits::new();
    let mut pending = tips
        .iter()
        .map(|tip| tip.revision.request_id.clone())
        .collect::<BTreeSet<_>>();
    let mut together = true;
    let mut futile_turns = 0;
    while !pending.is_empty() && futile_turns < MAX_FUTILE_TURNS {
        let waiting = pending.len();
        let next = if together { waiting } else { 1 };
        let turn = with_ancestors(&tips, pending.iter().take(next).cloned().collect());
        tips.sort_by_key(|tip| !turn.contains(&tip.revision.request_id));
        let tips_in_turn = &mut tips[..turn.len()];
        if !together {
            for tip in &mut *tips_in_turn {
                tip.room = Room::Alone;
            }
        }
        let recent = History::Recent(&[]);
        let exported = export_recorded(state, parents.repo, tips_in_turn, recent).await?;
        let first_turn = commits.is_empty();
        commits.extend(remember_tips(state, parents, tips_in_turn, &exported).await?);
        pending.retain(|id| !commits.contains_key(id));
        let stuck = pending.len() == waiting;
        if together && !exported.crowded {
            return Ok((tips, commits, first_turn.then_some(exported)));
        }
        if stuck && !together {
            pending.pop_first();
            futile_turns += 1;
        }
        together &= !stuck;
        drop(exported);
        if one_listing_at_a_time.is_none() && !already_locked {
            one_listing_at_a_time = Some(lock.lock().await);
            commits.extend(tip_index::resolve(state, parents, &tips).await?);
            pending.retain(|id| !commits.contains_key(id));
        }
    }
    Ok((tips, commits, None))
}
