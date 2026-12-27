use super::Reader;
use crate::{
    error::ApiError,
    state::AppState,
    use_cases::request_revision_list::{MAX_RENDERED_TEXT_BYTES, RequestDiffRange},
    vcs::revisions::RevisionChange,
};
use scope_domain::{
    policy::ScopePath,
    requests::{Request, RequestDiffSide, RequestRevision},
};
use scope_postgres::db::RepositoryReadPolicy;
use scope_vcs::ZoneEntry;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

const MAX_ANCHOR_TEXT_BYTES: u64 = 16 * MAX_RENDERED_TEXT_BYTES as u64;

pub(crate) type AnchorTarget<'a> = (&'a RequestDiffRange, &'a ScopePath, Option<RequestDiffSide>);
pub(crate) type AnchorText = Option<Option<Arc<str>>>;

fn side_entry(change: &RevisionChange, side: RequestDiffSide) -> Option<&ZoneEntry> {
    match side {
        RequestDiffSide::Old => change.old.as_ref(),
        RequestDiffSide::New => change.new.as_ref(),
    }
}

pub(crate) async fn anchor_texts(
    state: &AppState,
    policy: &RepositoryReadPolicy,
    (request, revision): (&Request, &RequestRevision),
    targets: &[AnchorTarget<'_>],
) -> Result<Vec<AnchorText>, ApiError> {
    let reader = Reader::open(state, policy, request)?;
    reader.unchanged(texts_at(&reader, revision, targets)).await
}

async fn texts_at(
    reader: &Reader<'_>,
    revision: &RequestRevision,
    targets: &[AnchorTarget<'_>],
) -> Result<Vec<AnchorText>, ApiError> {
    let Some(native) = reader.revision(revision).await? else {
        return Ok(vec![None; targets.len()]);
    };
    let is_push = |range: &RequestDiffRange| matches!(range, RequestDiffRange::Push);
    let mut inspected = BTreeMap::new();
    for push in [false, true] {
        let compared = targets.iter().filter(|(range, ..)| is_push(range) == push);
        let paths = compared.clone().map(|(_, path, _)| (*path).clone());
        let paths = paths.collect::<BTreeSet<_>>();
        let strictest = compared
            .map(|(range, ..)| *range)
            .max_by_key(|range| matches!(range, RequestDiffRange::Commit(_)));
        if let Some(range) = strictest {
            let found = reader.inspect_paths(revision, &native, range, &paths);
            inspected.insert(push, found.await?);
        }
    }
    let entries = targets
        .iter()
        .map(|(range, path, side)| {
            let changes = reader.shown(&native, range, inspected.get(&is_push(range))?)?;
            let change = changes.iter().find(|change| &change.path == *path)?;
            Some(side.and_then(|side| side_entry(change, side)))
        })
        .collect::<Vec<_>>();
    let texts = reader
        .texts(
            entries.iter().flatten().flatten().copied(),
            MAX_ANCHOR_TEXT_BYTES,
        )
        .await?;
    Ok(entries
        .into_iter()
        .map(|entry| {
            entry.map(|entry| entry.and_then(|entry| texts.get(&entry.object_id).cloned()?))
        })
        .collect())
}
