use super::*;
use scope_api_contract::CommitFileResponse;
use std::collections::{VecDeque, btree_map::Entry};

pub(super) const REVISION_PAGE_BYTES: i64 = 8 * 1024 * 1024;
const COUNTED_AHEAD_BYTES: u64 = 8 * 1024 * 1024;

pub(super) struct ReadAhead<'a> {
    reader: &'a Reader<'a>,
    listed: RequestRevisionFiles,
    unread: Vec<RequestRevision>,
    page: VecDeque<(RequestRevision, Option<NativeRequestRevision>)>,
    bases: StoredBases,
    changes: BTreeMap<String, Vec<RevisionChange>>,
    counted: BTreeSet<String>,
    blobs: BTreeMap<ObjectId, Vec<u8>>,
}

impl<'a> ReadAhead<'a> {
    pub(super) fn new(
        reader: &'a Reader<'a>,
        revisions: Vec<RequestRevision>,
        listed: RequestRevisionFiles,
    ) -> Self {
        Self {
            reader,
            listed,
            unread: revisions,
            page: VecDeque::new(),
            bases: StoredBases::default(),
            changes: BTreeMap::new(),
            counted: BTreeSet::new(),
            blobs: BTreeMap::new(),
        }
    }

    pub(super) async fn next(
        &mut self,
    ) -> Result<Option<(RequestRevision, Option<NativeRequestRevision>)>, ApiError> {
        if self.page.is_empty() && !self.unread.is_empty() {
            self.read_page().await?;
        }
        Ok(self.page.pop_front())
    }

    pub(super) async fn changes(
        &mut self,
        revision: &RequestRevision,
        native: &NativeRequestRevision,
    ) -> Result<Vec<RevisionChange>, ApiError> {
        match self.changes.remove(&revision.id) {
            Some(changes) => Ok(changes),
            None => request_changes(self.reader, &self.bases, revision, native).await,
        }
    }

    pub(super) async fn files(
        &mut self,
        revision: &RequestRevision,
        changes: &[RevisionChange],
    ) -> Result<Vec<CommitFileResponse>, ApiError> {
        if self.listed == RequestRevisionFiles::All && !self.counted.remove(&revision.id) {
            self.read_blobs(changes).await?;
        }
        tokio::task::yield_now().await;
        self.reader.files(changes, &self.blobs).await
    }

    async fn read_page(&mut self) -> Result<(), ApiError> {
        let Reader {
            state,
            repo,
            request,
            ..
        } = self.reader;
        let ids = self.unread.iter().map(|revision| revision.id.clone());
        let ids = ids.collect::<Vec<_>>();
        let mut page = state
            .metadata
            .native_vcs()
            .request_revision_page(&request.id, &ids, REVISION_PAGE_BYTES)
            .await?;
        let mut wanted = BTreeSet::new();
        for native in page.revisions.values() {
            for (zone, paths) in revisions::touched(&[&native.zone_ops]) {
                let seq = native.base_zone_seqs.get(&zone).copied().unwrap_or(0);
                if seq > 0 && repo.zones.contains(&zone) {
                    wanted.extend(paths.into_iter().map(|path| (zone.clone(), seq, path)));
                }
            }
        }
        self.bases = StoredBases::read(state, &repo.repo_id, BTreeSet::new(), wanted).await?;
        self.page = self
            .unread
            .drain(..page.covered)
            .map(|revision| {
                let native = page.revisions.remove(&revision.id);
                (revision, native)
            })
            .collect();
        Ok(())
    }

    async fn read_blobs(&mut self, changes: &[RevisionChange]) -> Result<(), ApiError> {
        self.counted.clear();
        self.blobs.clear();
        let mut bytes = 0_u64;
        let mut ids = BTreeSet::new();
        let mut fits = |changes: &[RevisionChange]| {
            let listed = &changes[..changes.len().min(MAX_REQUEST_INSPECTION_PATHS)];
            let entries = || revisions::counted_entries(listed);
            bytes = entries().fold(bytes, |bytes, entry| bytes.saturating_add(entry.size_bytes));
            let fits = bytes <= COUNTED_AHEAD_BYTES;
            if fits {
                ids.extend(entries().map(|entry| entry.object_id));
            }
            fits
        };
        if !fits(changes) {
            return Ok(());
        }
        for (revision, native) in &self.page {
            let Some(native) = native else {
                continue;
            };
            let changes = match self.changes.entry(revision.id.clone()) {
                Entry::Occupied(known) => known.into_mut(),
                Entry::Vacant(entry) => {
                    let read = request_changes(self.reader, &self.bases, revision, native).await;
                    let Ok(changes) = read else {
                        break;
                    };
                    entry.insert(changes)
                }
            };
            if !fits(changes) {
                break;
            }
            self.counted.insert(revision.id.clone());
        }
        self.blobs = storage::load_blobs(
            self.reader.state,
            &self.reader.repo,
            ids,
            &BTreeMap::new(),
            revisions::MAX_COUNTED_BYTES,
        )
        .await?;
        Ok(())
    }
}

async fn request_changes(
    reader: &Reader<'_>,
    bases: &StoredBases,
    revision: &RequestRevision,
    native: &NativeRequestRevision,
) -> Result<Vec<RevisionChange>, ApiError> {
    let mode = RequestComparisonMode::Request;
    Ok(reader
        .inspect_from(bases, revision, native, (mode, None))
        .await?
        .0)
}
