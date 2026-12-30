use super::{
    Anchor, Chain, Content, MAIN_GIT_REF, MainAnchor, MainNegotiation, Plan, RequestTip, ZoneSeqs,
    anchored::{chain_of, query},
    credit_authors,
    fast_import::{GitOid, commit_anchor, object_oid},
    folders::{self, Folder, MAX_COPIED_BYTES, MainTree, NewObjects},
    plan::{existing_commit, extend_main, replayable, tree_at, visible_edits},
    tip_index::{self, RecentRequest, TipParents},
    total_bytes,
};
use crate::{
    error::ApiError,
    git::{
        fetch_timing::{self, Phase},
        run_blocking,
    },
    state::AppState,
    vcs::{access::NativeRepo, rebuild::is_current, storage::load_objects},
};
use flate2::{Compression, write::ZlibEncoder};
use futures_util::try_join;
use scope_postgres::db::{
    NativeExportSnapshot, NativeGitAnchor, NativeGitAnchors, native_state_key,
};
use scope_vcs::ObjectId;
use sha1::{Digest, Sha1};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write as _,
    sync::Arc,
    time::Duration,
};

const MAX_CHANGES: usize = 64;
const CATCH_UP_ATTEMPTS: usize = 3;
const LONGEST_TURN_WAIT: Duration = Duration::from_millis(500);
const MAX_CONTENT_BYTES: u64 = 1024 * 1024;
const MAX_PACK_BYTES: usize = 64 * 1024;
const COMMIT: u8 = 1;
const TREE: u8 = 2;
const BLOB: u8 = 3;

pub(super) type Contents = BTreeMap<ObjectId, Vec<u8>>;

pub(super) struct Advanced {
    pub(super) chain: Vec<MainAnchor>,
    pub(super) heads: ZoneSeqs,
}

pub(crate) struct DirectPack {
    pub(crate) common: Vec<String>,
    pub(crate) objects: u32,
    pub(crate) pack: Vec<u8>,
}

fn or_export<T>(tried: Result<Option<T>, ApiError>) -> Option<T> {
    tried.unwrap_or_else(|error| {
        let reason = error.operator_diagnostic();
        tracing::warn!(%reason, "exporting a repository that could not be served directly");
        None
    })
}

pub(super) async fn contents(
    state: &AppState,
    repo: &NativeRepo,
    (ids, published_only): (BTreeSet<ObjectId>, bool),
    max_bytes: u64,
) -> Result<Contents, ApiError> {
    if ids.is_empty() {
        return Ok(Contents::new());
    }
    let ids = ids.into_iter().collect::<Vec<_>>();
    load_objects(state, repo, &ids, max_bytes, published_only).await
}

enum CatchUp {
    Done(Advanced),
    Moved(Vec<MainAnchor>),
    Export,
}

pub(super) async fn advanced(
    state: &AppState,
    repo: &NativeRepo,
    found: &NativeGitAnchors,
) -> Option<Advanced> {
    let mut chain = chain_of(&found.chain);
    for _ in 0..CATCH_UP_ATTEMPTS {
        match or_export(advance(state, repo, chain).await.map(Some))? {
            CatchUp::Done(advanced) => return Some(advanced),
            CatchUp::Moved(newer) => chain = newer,
            CatchUp::Export => return None,
        }
    }
    None
}

async fn newer_chain(state: &AppState, repo: &NativeRepo) -> Result<CatchUp, ApiError> {
    let target = repo.git_anchor_target();
    let store = state.metadata.native_vcs();
    let found = store
        .git_anchors(target, query(target.scope, &[], &[]))
        .await?;
    Ok(CatchUp::Moved(chain_of(&found.chain)))
}

pub(super) async fn copied<T: Send + 'static>(
    state: &AppState,
    copy: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let place = state.main_trees.copying.clone().acquire_owned().await;
    let place = place.map_err(ApiError::internal)?;
    run_blocking(move || {
        let _place = place;
        copy()
    })
    .await
}

async fn advance(
    state: &AppState,
    repo: &NativeRepo,
    mut chain: Vec<MainAnchor>,
) -> Result<CatchUp, ApiError> {
    let store = state.metadata.native_vcs();
    let trees = state.main_trees.of(repo);
    let (Some(latest), Some(tree)) = (chain.first(), trees.last()) else {
        return Ok(CatchUp::Export);
    };
    if tree.commit_oid != latest.commit.oid {
        let mut known = trees.iter();
        return match known.any(|tree| tree.commit_oid == latest.commit.oid) {
            true => newer_chain(state, repo).await,
            false => Ok(CatchUp::Export),
        };
    }
    let window = (latest.repo_seq, MAX_CHANGES);
    let snapshot = store
        .changes_after(&repo.repo_id, &repo.zones, window)
        .await?;
    let under_this_policy = |snapshot: &NativeExportSnapshot| {
        let mut heads = snapshot.zones.values().map(|zone| &zone.head);
        heads.all(|head| head.head_seq == 0 || head.policy_digest == repo.policy_digest)
    };
    let snapshot = snapshot.filter(under_this_policy);
    let Some(snapshot) = snapshot.filter(|snapshot| replayable(snapshot, latest)) else {
        return Ok(CatchUp::Export);
    };
    let zones = snapshot.zones.iter();
    let heads = zones
        .map(|(zone, export)| (zone.clone(), export.head.head_seq))
        .collect::<ZoneSeqs>();
    if native_state_key(&heads) == native_state_key(&latest.seqs) {
        return Ok(CatchUp::Done(Advanced { chain, heads }));
    }
    let mut plan = Plan::default();
    plan.main_tip = Some(plan.push(existing_commit(MAIN_GIT_REF, &latest.commit, None)));
    let onto = (None, latest.repo_seq, &Chain::new());
    let mut plan = extend_main(repo, &snapshot, plan, onto);
    let sizes = plan.sizes();
    if plan.commits.len() == 1 || total_bytes(sizes.values()) > MAX_CONTENT_BYTES {
        return Ok(CatchUp::Export);
    }
    let ids = (sizes.into_keys().collect(), true);
    let ((), blobs) = try_join!(
        credit_authors(state, &mut plan),
        contents(state, repo, ids, MAX_CONTENT_BYTES)
    )?;
    let building = state.main_trees.building(repo);
    let Ok(_turn) = tokio::time::timeout(LONGEST_TURN_WAIT, building.lock()).await else {
        return Ok(CatchUp::Export);
    };
    let newest = state.main_trees.of(repo);
    if newest.last().map(|tree| &tree.commit_oid) != Some(&tree.commit_oid) {
        return newer_chain(state, repo).await;
    }
    let files = tree_at(state, repo, &snapshot, (MAIN_GIT_REF, &heads)).await?;
    let Some(files) = files else {
        return Ok(CatchUp::Export);
    };
    let base = tree.clone();
    fetch_timing::phase(Phase::Materialize);
    let built = copied(state, move || {
        let Some(new) = commits_onto(base, &plan, &blobs) else {
            return Ok(None);
        };
        match new.last() {
            Some((_, root)) if root.lists_exactly(&files) => Ok(Some((plan, new))),
            _ => Err(ApiError::internal_message(
                "new Git commits do not match the stored list of files",
            )),
        }
    });
    let Some((plan, new)) = built.await? else {
        return Ok(CatchUp::Export);
    };
    fetch_timing::phase(Phase::Metadata);
    let states = plan.states.iter().filter_map(|(seqs, repo_seq, tip)| {
        let (commit, _) = new.get(tip.as_ref()?.checked_sub(1)?)?;
        Some(NativeGitAnchor {
            zone_seqs: seqs.clone(),
            repo_seq: *repo_seq,
            git_oid: commit.oid.clone(),
            commit_object: commit.object.clone(),
        })
    });
    let states = states.collect::<Vec<_>>();
    if store
        .record_git_anchors(repo.git_anchor_target(), &states, false)
        .await?
    {
        return Ok(CatchUp::Export);
    }
    let mut trees = trees.as_ref().clone();
    trees.extend(new.iter().map(|(commit, root)| MainTree {
        commit_oid: commit.oid.clone(),
        root: root.clone(),
    }));
    state.main_trees.keep(repo, trees);
    for (index, (commit, _)) in new.into_iter().enumerate() {
        let first = plan.states.iter().find(|(.., tip)| *tip == Some(index + 1));
        if let Some((seqs, repo_seq, _)) = first {
            let main = MainAnchor {
                seqs: seqs.clone(),
                repo_seq: *repo_seq,
                commit,
            };
            chain.insert(0, main);
        }
    }
    Ok(CatchUp::Done(Advanced { chain, heads }))
}

fn git_oids(blobs: &Contents) -> BTreeMap<ObjectId, GitOid> {
    blobs
        .iter()
        .map(|(id, bytes)| (*id, object_oid("blob", bytes)))
        .collect()
}

fn commits_onto(
    base: MainTree,
    plan: &Plan,
    blobs: &Contents,
) -> Option<Vec<(Anchor, Arc<Folder>)>> {
    let oids = git_oids(blobs);
    let mut room = MAX_COPIED_BYTES;
    let mut built = Vec::<(Anchor, Arc<Folder>)>::new();
    for commit in &plan.commits[1..] {
        let Content::Edits(edits) = &commit.content else {
            return None;
        };
        let (parent, root) = match built.last() {
            Some((parent, root)) => (&parent.oid, root),
            None => (&base.commit_oid, &base.root),
        };
        let root = Arc::new(folders::edited(root, edits, &oids, &mut room)?);
        let anchor = commit_anchor(commit, parent, &hex::encode(root.oid));
        built.push((anchor, root));
    }
    Some(built)
}

pub(in crate::vcs) async fn main_pack(
    state: &AppState,
    repo: &NativeRepo,
    round: &MainNegotiation,
) -> Option<DirectPack> {
    or_export(pack_since(state, repo, (round, None)).await)
}

pub(in crate::vcs) fn recent_request(
    state: &AppState,
    repo: &NativeRepo,
    round: &MainNegotiation,
) -> Option<RecentRequest> {
    let recent = state.request_tips.recent(repo, &round.want)?;
    let trees = state.main_trees.of(repo);
    let known = |oid: &String| trees.iter().any(|tree| tree.commit_oid == *oid);
    (known(&recent.parent_oid) && round.haves.iter().any(known)).then_some(recent)
}

pub(in crate::vcs) async fn request_pack(
    state: &AppState,
    repo: &NativeRepo,
    (round, recent): (&MainNegotiation, RecentRequest),
    tips: &[RequestTip],
) -> Option<DirectPack> {
    let packed = async {
        let Some(request) = request_commit(state, repo, recent, tips).await? else {
            return Ok(None);
        };
        pack_since(state, repo, (round, Some(request))).await
    };
    or_export(packed.await)
}

pub(super) async fn remember_requests(
    state: &AppState,
    parents: &TipParents<'_>,
    tips: impl Iterator<Item = &RequestTip>,
) {
    let trees = state.main_trees.of(parents.repo);
    let mut built = Vec::new();
    for tip in tips.filter(|tip| tip.parent.is_none()) {
        let base = parents.base_oids.get(&native_state_key(tip.base()));
        let base = base.and_then(|oid| trees.iter().find(|tree| tree.commit_oid == *oid));
        let Some(base) = base else { continue };
        let root = request_root(state, parents.repo, (tip, base), MAX_CONTENT_BYTES);
        if let Some((root, _)) = or_export(root.await) {
            let tree = hex::encode(root.oid);
            built.push((tip, parents.commit(tip, &base.commit_oid, &tree)));
        }
    }
    if !built.is_empty() {
        tip_index::remember(state, parents, built).await;
    }
}

pub(super) async fn request_root(
    state: &AppState,
    repo: &NativeRepo,
    (tip, base): (&RequestTip, &MainTree),
    max_bytes: u64,
) -> Result<Option<(Folder, Contents)>, ApiError> {
    let edits = visible_edits(repo, &tip.revision.tree_ops());
    let paths = edits.iter().map(|(path, _)| path).collect::<BTreeSet<_>>();
    let entries = edits.iter().filter_map(|(_, entry)| entry.as_ref());
    let sizes = entries.clone().map(|entry| entry.size_bytes);
    let too_large = sizes.fold(0, u64::saturating_add) > max_bytes;
    if too_large || paths.len() != edits.len() {
        return Ok(None);
    }
    let ids = entries.map(|entry| entry.object_id).collect();
    let blobs = contents(state, repo, (ids, false), max_bytes).await?;
    let base = base.root.clone();
    copied(state, move || {
        let mut room = MAX_COPIED_BYTES;
        let root = folders::edited(&base, &edits, &git_oids(&blobs), &mut room);
        Ok(root.map(|root| (root, blobs)))
    })
    .await
}

struct RequestCommit {
    base: String,
    commit: Anchor,
    root: Folder,
    blobs: Contents,
}

async fn request_commit(
    state: &AppState,
    repo: &NativeRepo,
    recent: RecentRequest,
    tips: &[RequestTip],
) -> Result<Option<RequestCommit>, ApiError> {
    let mut readable = tips.iter();
    let tip = readable.find(|tip| tip.revision.revision_id == recent.revision_id);
    let trees = state.main_trees.of(repo);
    let base = trees
        .iter()
        .find(|tree| tree.commit_oid == recent.parent_oid);
    let (Some(tip), Some(base)) = (tip, base) else {
        return Ok(None);
    };
    let built = request_root(state, repo, (tip, base), MAX_CONTENT_BYTES).await?;
    let same = |root: &Folder| recent.commit.tree() == Some(&hex::encode(root.oid));
    let built = built.filter(|(root, _)| same(root));
    Ok(built.map(|(root, blobs)| RequestCommit {
        base: recent.parent_oid,
        commit: recent.commit,
        root,
        blobs,
    }))
}

async fn pack_since(
    state: &AppState,
    repo: &NativeRepo,
    (round, request): (&MainNegotiation, Option<RequestCommit>),
) -> Result<Option<DirectPack>, ApiError> {
    let trees = state.main_trees.of(repo);
    let main = request
        .as_ref()
        .map_or(&round.want, |request| &request.base);
    let wanted = trees.iter().position(|tree| tree.commit_oid == *main);
    let held = trees
        .iter()
        .rposition(|tree| round.haves.contains(&tree.commit_oid));
    let (Some(wanted), Some(held)) = (wanted, held) else {
        return Ok(None);
    };
    if held >= wanted && request.is_none() {
        return Ok(None);
    }
    let sending = Sending {
        main: trees[held.min(wanted)..=wanted].to_vec(),
        request,
    };
    let new = sending.objects();
    if !new.fit(MAX_PACK_BYTES, MAX_CONTENT_BYTES) {
        return Ok(None);
    }
    let drafted = |id: &ObjectId| {
        let request = sending.request.as_ref();
        request.is_some_and(|request| request.blobs.contains_key(id))
    };
    let ids = new.files.iter().map(|file| file.object_id);
    let missing = ids.filter(|id| !drafted(id)).collect();
    let bounds = [&trees[held], &sending.main[0]].map(|tree| tree.commit_oid.clone());
    let target = repo.git_anchor_target();
    let store = state.metadata.native_vcs();
    let published = async {
        let found = store
            .git_anchors(target, query(target.scope, &[], &bounds))
            .await?;
        Ok(chain_of(&found.chain))
    };
    let (current, chain, blobs) = try_join!(
        is_current(state, repo),
        published,
        contents(state, repo, (missing, true), MAX_CONTENT_BYTES)
    )?;
    let at = |oid: &str| chain.iter().position(|main| main.commit.oid == oid);
    let newest = sending.main.last().and_then(|main| at(&main.commit_oid));
    let (true, Some(newest), Some(_)) = (current, newest, at(&bounds[0])) else {
        return Ok(None);
    };
    let commits = chain[newest..].iter().take(sending.main.len()).rev();
    let commits = commits.map(|main| main.commit.clone()).collect::<Vec<_>>();
    let common = chain.iter().map(|main| &main.commit.oid);
    let common = common
        .filter(|oid| round.haves.contains(*oid))
        .cloned()
        .collect();
    fetch_timing::phase(Phase::Materialize);
    let packed = run_blocking(move || sending.pack(&commits, &blobs)).await?;
    Ok(packed.map(|pack| {
        fetch_timing::path("direct");
        DirectPack {
            common,
            objects: pack.objects,
            pack: pack.finish(),
        }
    }))
}

struct Sending {
    main: Vec<MainTree>,
    request: Option<RequestCommit>,
}

impl Sending {
    fn objects(&self) -> NewObjects<'_> {
        let mut new = NewObjects::default();
        for pair in self.main.windows(2) {
            new.add(&pair[1].root, Some(&pair[0].root));
        }
        if let Some(request) = &self.request {
            let base = self.main.last().map(|base| base.root.as_ref());
            new.add(&request.root, base);
        }
        new
    }

    fn pack(&self, commits: &[Anchor], blobs: &Contents) -> Result<Option<Pack>, ApiError> {
        let published = commits.iter().map(|commit| &commit.oid);
        if !published.eq(self.main.iter().map(|tree| &tree.commit_oid)) {
            return Ok(None);
        }
        let request = self.request.as_ref();
        let roots = self.main.iter().map(|tree| tree.root.as_ref());
        let sent = commits.iter().zip(roots);
        let sent = sent.chain(request.map(|request| (&request.commit, &request.root)));
        for (commit, root) in sent {
            let text = object_oid("commit", commit.object.as_bytes());
            let intact = hex::encode(text) == commit.oid;
            if !intact || commit.tree() != Some(&hex::encode(root.oid)) {
                return Err(ApiError::internal_message(
                    "a published Git commit no longer matches its record",
                ));
            }
        }
        let new = self.objects();
        let mut pack = Pack::default();
        for commit in commits[1..]
            .iter()
            .chain(request.map(|request| &request.commit))
        {
            pack.add(COMMIT, commit.object.as_bytes())?;
        }
        for folder in new.folders {
            pack.add(TREE, &folder.object())?;
        }
        for file in new.files {
            let drafted = request.and_then(|request| request.blobs.get(&file.object_id));
            let Some(bytes) = drafted.or_else(|| blobs.get(&file.object_id)) else {
                return Ok(None);
            };
            if object_oid("blob", bytes) != file.oid {
                return Err(ApiError::internal_message(
                    "a stored file no longer matches its Git ID",
                ));
            }
            pack.add(BLOB, bytes)?;
        }
        Ok((pack.bytes.len() <= MAX_PACK_BYTES).then_some(pack))
    }
}

#[derive(Default)]
struct Pack {
    objects: u32,
    bytes: Vec<u8>,
}

impl Pack {
    fn add(&mut self, kind: u8, content: &[u8]) -> Result<(), ApiError> {
        self.objects += 1;
        let mut size = content.len() >> 4;
        let mut byte = (kind << 4) | (content.len() & 15) as u8;
        while size > 0 {
            self.bytes.push(byte | 0x80);
            byte = (size & 0x7f) as u8;
            size >>= 7;
        }
        self.bytes.push(byte);
        let mut encoder = ZlibEncoder::new(&mut self.bytes, Compression::default());
        encoder.write_all(content).map_err(ApiError::internal)?;
        encoder.finish().map_err(ApiError::internal)?;
        Ok(())
    }

    fn finish(self) -> Vec<u8> {
        let mut pack = b"PACK\0\0\0\x02".to_vec();
        pack.extend_from_slice(&self.objects.to_be_bytes());
        pack.extend(self.bytes);
        let checksum = Sha1::digest(&pack);
        pack.extend_from_slice(&checksum);
        pack
    }
}
