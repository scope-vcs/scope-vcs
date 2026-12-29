use super::{Reader, StoredBases, read_ahead::REVISION_PAGE_BYTES, shows_commit};
use crate::{
    error::ApiError,
    state::AppState,
    use_cases::request_revision_list::{MAX_RENDERED_TEXT_BYTES, RequestDiffRange},
    vcs::{
        revisions::{self, RevisionChange},
        storage,
    },
};
use scope_domain::{
    policy::ScopePath,
    requests::{Request, RequestDiffSide, RequestDiscussionAnchor, RequestRevision},
};
use scope_postgres::db::{NativeRequestRevision, RepositoryReadPolicy};
use scope_vcs::{ObjectId, ZoneEntry};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

const MAX_ANCHOR_TEXT_BYTES: u64 = 16 * MAX_RENDERED_TEXT_BYTES as u64;

pub(crate) type AnchorTarget<'a> = (&'a RequestDiffRange, &'a ScopePath, Option<RequestDiffSide>);
pub(crate) type AnchorText = Option<Option<Arc<str>>>;
type AnchorEntry = Option<Option<ZoneEntry>>;

#[derive(Default)]
pub(super) struct RoundsAhead {
    revisions: BTreeMap<String, RequestRevision>,
    pub(super) natives: BTreeMap<String, NativeRequestRevision>,
    bases: StoredBases,
    unread: StoredBases,
    pub(super) blobs: BTreeMap<ObjectId, Vec<u8>>,
}

impl RoundsAhead {
    pub(super) fn bases(&self, revision: &RequestRevision) -> &StoredBases {
        match self.natives.contains_key(&revision.id) {
            true => &self.bases,
            false => &self.unread,
        }
    }
}

fn side_entry(change: &RevisionChange, side: RequestDiffSide) -> Option<&ZoneEntry> {
    match side {
        RequestDiffSide::Old => change.old.as_ref(),
        RequestDiffSide::New => change.new.as_ref(),
    }
}

pub(crate) struct AnchorReader<'a>(Reader<'a>);

impl<'a> AnchorReader<'a> {
    pub(crate) async fn open(
        state: &'a AppState,
        policy: &'a RepositoryReadPolicy,
        (request, latest): (&'a Request, Option<&RequestRevision>),
        anchors: &[&RequestDiscussionAnchor],
    ) -> Result<Self, ApiError> {
        let mut reader = Reader::open(state, policy, request)?;
        if let Err(error) = read_ahead(&mut reader, latest, anchors).await {
            tracing::warn!(
                request_id = %request.id,
                ?error,
                "reading request revisions one at a time because they could not be read together"
            );
        }
        Ok(Self(reader))
    }

    pub(crate) async fn revision(&self, id: &str) -> Result<Option<RequestRevision>, ApiError> {
        if let Some(revision) = self.0.ahead.revisions.get(id) {
            return Ok(Some(revision.clone()));
        }
        let store = self.0.state.metadata.requests();
        Ok(store.request_revision(&self.0.request.id, id).await?)
    }

    pub(crate) async fn commit_visible(
        &self,
        revision: &RequestRevision,
        commit_oid: &str,
    ) -> Result<bool, ApiError> {
        shows_commit(&self.0, revision, commit_oid).await
    }

    pub(crate) async fn texts(
        &self,
        revision: &RequestRevision,
        targets: &[AnchorTarget<'_>],
    ) -> Result<Vec<AnchorText>, ApiError> {
        texts_at(&self.0, revision, targets).await
    }

    pub(crate) async fn ensure_unchanged(&self) -> Result<(), ApiError> {
        self.0.unchanged(std::future::ready(Ok(()))).await
    }
}

#[derive(Default)]
struct WantedRound<'a> {
    every_path: bool,
    paths: BTreeSet<&'a ScopePath>,
    texts: Vec<(RequestDiffRange, &'a ScopePath, RequestDiffSide)>,
}

fn wanted_rounds<'a>(
    reads_full: bool,
    latest: Option<&'a RequestRevision>,
    anchors: &[&'a RequestDiscussionAnchor],
) -> BTreeMap<&'a str, WantedRound<'a>> {
    let mut rounds = BTreeMap::<&str, WantedRound>::new();
    for anchor in anchors {
        let round = rounds.entry(anchor.revision_id.as_str()).or_default();
        round.every_path |= !reads_full && anchor.commit_oid.is_some();
        let Some(path) = &anchor.path else {
            continue;
        };
        round.paths.insert(path);
        let newer = latest.filter(|latest| latest.id != anchor.revision_id);
        let Some((latest, lines)) = newer.zip(anchor.lines) else {
            continue;
        };
        let range = RequestDiffRange::of_anchor(anchor);
        round.texts.push((range, path, lines.side));
        let newest = rounds.entry(latest.id.as_str()).or_default();
        newest.paths.insert(path);
        let range = RequestDiffRange::Request;
        newest.texts.push((range, path, lines.side));
    }
    rounds
}

async fn read_ahead(
    reader: &mut Reader<'_>,
    latest: Option<&RequestRevision>,
    anchors: &[&RequestDiscussionAnchor],
) -> Result<(), ApiError> {
    let rounds = wanted_rounds(reader.reads_full(), latest, anchors);
    let ids = rounds.keys().map(|id| id.to_string()).collect::<Vec<_>>();
    let (request_id, metadata) = (&reader.request.id, &reader.state.metadata);
    let revisions = metadata
        .requests()
        .request_revisions(request_id, ids.clone())
        .await?;
    reader.ahead.revisions = revisions
        .into_iter()
        .map(|revision| (revision.id.clone(), revision))
        .collect();
    reader.ahead.natives = metadata
        .native_vcs()
        .request_revision_page(request_id, &ids, REVISION_PAGE_BYTES)
        .await?
        .revisions;
    let (mut zones, mut bases) = (BTreeSet::new(), BTreeSet::new());
    for (id, native) in &reader.ahead.natives {
        let Some(round) = rounds.get(id.as_str()) else {
            continue;
        };
        for (zone, touched) in revisions::touched(&[&native.zone_ops]) {
            let seq = native.base_zone_seqs.get(&zone).copied().unwrap_or(0);
            if seq > 0 && reader.repo.zones.contains(&zone) {
                let paths = touched
                    .into_iter()
                    .filter(|path| round.every_path || round.paths.contains(path));
                bases.extend(paths.map(|path| (zone.clone(), seq, path)));
                zones.insert(zone);
            }
        }
    }
    reader.ahead.bases =
        StoredBases::read(reader.state, &reader.repo.repo_id, zones, bases).await?;
    let mut ids = BTreeSet::new();
    let mut room = MAX_ANCHOR_TEXT_BYTES;
    let longest = MAX_RENDERED_TEXT_BYTES as u64;
    for (id, round) in &rounds {
        let ahead = &reader.ahead;
        let Some(revision) = ahead.revisions.get(*id) else {
            continue;
        };
        if round.texts.is_empty() || !ahead.natives.contains_key(*id) {
            continue;
        }
        let targets = round.texts.iter();
        let targets = targets.map(|(range, path, side)| (range, *path, Some(*side)));
        let Ok(entries) = entries_at(reader, revision, &Vec::from_iter(targets)).await else {
            continue;
        };
        for entry in entries.into_iter().flatten().flatten() {
            if entry.size_bytes <= room.min(longest) && ids.insert(entry.object_id) {
                room -= entry.size_bytes;
            }
        }
    }
    if ids.is_empty() {
        return Ok(());
    }
    let (state, repo, none) = (reader.state, &reader.repo, BTreeMap::new());
    let _permit = state.runtime_budgets.admit_native_vcs_read().await?;
    reader.ahead.blobs =
        storage::load_blobs(state, repo, ids, &none, MAX_ANCHOR_TEXT_BYTES).await?;
    Ok(())
}

async fn entries_at(
    reader: &Reader<'_>,
    revision: &RequestRevision,
    targets: &[AnchorTarget<'_>],
) -> Result<Vec<AnchorEntry>, ApiError> {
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
    Ok(targets
        .iter()
        .map(|(range, path, side)| {
            let changes = reader.shown(&native, range, inspected.get(&is_push(range))?)?;
            let change = changes.iter().find(|change| &change.path == *path)?;
            Some(side.and_then(|side| side_entry(change, side)).cloned())
        })
        .collect())
}

async fn texts_at(
    reader: &Reader<'_>,
    revision: &RequestRevision,
    targets: &[AnchorTarget<'_>],
) -> Result<Vec<AnchorText>, ApiError> {
    let entries = entries_at(reader, revision, targets).await?;
    let texts = reader
        .texts(entries.iter().flatten().flatten(), MAX_ANCHOR_TEXT_BYTES)
        .await?;
    Ok(entries
        .into_iter()
        .map(|entry| {
            entry.map(|entry| entry.and_then(|entry| texts.get(&entry.object_id).cloned()?))
        })
        .collect())
}
