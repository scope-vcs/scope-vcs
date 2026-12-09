use super::{access::NativeRepo, rebuild::REBUILD_AUTHOR};
use crate::{error::ApiError, state::AppState};
use scope_domain::views::ZoneId;
use scope_postgres::db::{NativeChange, NativeDeltaSource};
use scope_vcs::ZoneDelta;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const PROJECTED_MESSAGE: &str = "Projected public update";

pub(super) struct Credit {
    pub(super) author: String,
    pub(super) message: String,
    pub(super) time: Option<i64>,
}

pub(super) fn credit_parts(
    repo: &NativeRepo,
    (author, message, time): (&str, &str, i64),
    partial: bool,
) -> Credit {
    let full = repo.is_full();
    if partial && !full && author != REBUILD_AUTHOR {
        return Credit {
            author: String::new(),
            message: PROJECTED_MESSAGE.to_string(),
            time: None,
        };
    }
    Credit {
        author: author.to_string(),
        message: message.to_string(),
        time: (full || author != REBUILD_AUTHOR).then_some(time),
    }
}

pub(super) fn credit(repo: &NativeRepo, change: &NativeChange, shown: usize) -> Credit {
    let total = change
        .zones
        .iter()
        .map(|zone| zone.ops.len())
        .sum::<usize>();
    let parts = (
        change.author_id.as_str(),
        change.message.as_str(),
        change.occurred_at_unix,
    );
    credit_parts(repo, parts, change.other_zones || shown < total)
}

pub(super) async fn handles(
    state: &AppState,
    authors: impl IntoIterator<Item = String>,
) -> Result<BTreeMap<String, String>, ApiError> {
    let ids = authors
        .into_iter()
        .filter(|author| !matches!(author.as_str(), "" | REBUILD_AUTHOR))
        .collect::<BTreeSet<_>>();
    Ok(state
        .metadata
        .auth()
        .users_by_ids(ids)
        .await?
        .into_iter()
        .map(|(id, user)| (id, user.handle))
        .collect())
}

pub(super) fn redact_delta(
    repo: &NativeRepo,
    zone: &ZoneId,
    (mut delta, source): (ZoneDelta, &NativeDeltaSource),
) -> ZoneDelta {
    let total = delta.ops.len();
    delta.ops.retain(|op| repo.shows(zone, op.path()));
    let other = source.has_other_zones
        || source
            .sibling_zones
            .iter()
            .any(|sibling| !repo.reads_zone(sibling));
    let parts = (
        delta.author_id.as_str(),
        delta.message.as_str(),
        delta.occurred_at_unix,
    );
    let credit = credit_parts(repo, parts, other || delta.ops.len() < total);
    delta.author_id = credit.author;
    delta.message = credit.message;
    delta.occurred_at_unix = credit.time.unwrap_or(0);
    delta
}

pub(super) async fn credit_deltas(
    state: &AppState,
    repo: &NativeRepo,
    deltas: &mut BTreeMap<ZoneId, Vec<ZoneDelta>>,
) -> Result<(), ApiError> {
    if repo.is_full() {
        return Ok(());
    }
    let authors = deltas
        .values()
        .flatten()
        .map(|delta| delta.author_id.clone())
        .collect::<Vec<_>>();
    let handles = handles(state, authors).await?;
    for delta in deltas.values_mut().flatten() {
        if delta.author_id != REBUILD_AUTHOR {
            delta.author_id = handles.get(&delta.author_id).cloned().unwrap_or_default();
        }
    }
    Ok(())
}
