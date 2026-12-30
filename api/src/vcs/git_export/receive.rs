use super::{
    Anchor, MAX_EXPORT_BYTES, MainAnchor, PushedTree, RequestTip, ZoneSeqs,
    anchored::{Known, chain_of, known_tips},
    direct::{Advanced, Contents, advanced, contents, copied, request_root},
    fast_import::GitOid,
    folders::{self, Folder, MAX_COPIED_BYTES, MainTree, NewObjects, Node},
    plan::{edit, is_pruned, normalized},
    total_bytes,
    unpack::{Kind, Listed, Object, Objects, Unpacked, parse_oid, plain_commit, plain_tree},
};
use crate::{
    error::ApiError,
    git::run_blocking,
    state::AppState,
    vcs::{access::NativeRepo, git_bridge::GitPushChange, write::MAX_MESSAGE_BYTES},
};
use axum::body::Bytes;
use futures_util::try_join;
use scope_domain::{git_commit::pushed_message, policy::ScopePath};
use scope_postgres::db::native_state_key;
use scope_vcs::{DeltaOp, FileMode, ObjectId, UploadedObject, blob_id};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

const MAX_COMMITS: usize = 64;
const MAX_DEPTH: usize = 128;
const MAX_STORED_BYTES: u64 = 4 * 1024 * 1024;
const MAX_WALK_BYTES: usize = 8 * 1024 * 1024;
const EDIT_BYTES: usize = 160;

pub(crate) struct SentPush {
    pub(crate) old: Option<String>,
    pub(crate) new: String,
    pub(crate) haves: Vec<String>,
    pub(crate) pack: Bytes,
}

pub(crate) struct ReceivedPush {
    pub(crate) heads: ZoneSeqs,
    pub(crate) base_oid: String,
    pub(crate) base_seqs: ZoneSeqs,
    pub(crate) onto_newest: bool,
    pub(crate) revision_id: Option<String>,
    pub(crate) kept_old_tree: bool,
    pub(crate) change: GitPushChange,
    pub(crate) tree: PushedTree,
}

type Edits = BTreeMap<String, Option<(FileMode, GitOid)>>;

struct Walk<'a> {
    objects: &'a Objects,
    stored: BTreeSet<GitOid>,
    room: usize,
}

impl Walk<'_> {
    fn removed(&mut self, path: &str, folder: &Folder, edits: &mut Edits) -> Option<()> {
        for (name, node) in &folder.entries {
            let inside = format!("{path}/{name}");
            match node {
                Node::File(_) => self.edit(inside, None, edits)?,
                Node::Folder(folder) => self.removed(&inside, folder, edits)?,
            }
        }
        Some(())
    }

    fn edit(
        &mut self,
        path: String,
        file: Option<(FileMode, GitOid)>,
        edits: &mut Edits,
    ) -> Option<()> {
        self.room = self.room.checked_sub(EDIT_BYTES + path.len())?;
        if let Some((_, oid)) = file {
            match self.objects.get(&oid) {
                Some(object) if object.kind != Kind::Blob => return None,
                Some(_) => {}
                None => {
                    self.stored.insert(oid);
                }
            }
        }
        edits.insert(path, file);
        Some(())
    }

    fn difference(
        &mut self,
        (path, depth): (&str, usize),
        (base, tree): (Option<&Folder>, &GitOid),
        edits: &mut Edits,
    ) -> Option<()> {
        if base.is_some_and(|base| base.oid == *tree) {
            return Some(());
        }
        let objects = self.objects;
        let listed = objects.get(tree).filter(|_| depth < MAX_DEPTH)?;
        self.room = self.room.checked_sub(listed.bytes.len())?;
        let listed = plain_tree(listed)?;
        let mut kept = BTreeSet::new();
        for (entry, name, oid) in listed {
            self.room = self.room.checked_sub(path.len() + name.len())?;
            kept.insert(name);
            let inside = format!("{path}/{name}");
            let old = base.and_then(|base| base.entries.get(name));
            match (entry, old) {
                (Listed::File(mode), Some(Node::File(file)))
                    if file.oid == oid && file.mode == mode => {}
                (Listed::File(mode), old) => {
                    if let Some(Node::Folder(folder)) = old {
                        self.removed(&inside, folder, edits)?;
                    }
                    self.edit(inside, Some((mode, oid)), edits)?;
                }
                (Listed::Folder, Some(Node::Folder(folder))) => {
                    self.difference((&inside, depth + 1), (Some(folder), &oid), edits)?;
                }
                (Listed::Folder, old) => {
                    if old.is_some() {
                        self.edit(inside.clone(), None, edits)?;
                    }
                    self.difference((&inside, depth + 1), (None, &oid), edits)?;
                }
            }
        }
        for (name, node) in base.into_iter().flat_map(|base| &base.entries) {
            if kept.contains(name.as_ref()) {
                continue;
            }
            let inside = format!("{path}/{name}");
            match node {
                Node::File(_) => self.edit(inside, None, edits)?,
                Node::Folder(folder) => self.removed(&inside, folder, edits)?,
            }
        }
        Some(())
    }
}

struct Read {
    base: usize,
    root: Arc<Folder>,
    tree: GitOid,
    trees: BTreeSet<GitOid>,
    message: String,
    edits: Edits,
    stored: BTreeSet<GitOid>,
}

fn read_commits(
    objects: &Objects,
    new: &str,
    (chain, trees): (&[MainAnchor], &[MainTree]),
) -> Option<Read> {
    let mut commits = Vec::new();
    let mut at = new;
    let base = loop {
        if let Some(base) = chain.iter().position(|main| main.commit.oid == at) {
            break base;
        }
        let commit = plain_commit(objects, at).filter(|_| commits.len() < MAX_COMMITS)?;
        at = commit.parent;
        commits.push(commit);
    };
    let newest = commits.first()?;
    if newest.message.len() > MAX_MESSAGE_BYTES {
        return None;
    }
    let root = trees.iter().find(|tree| tree.commit_oid == at)?;
    let root = root.root.clone();
    let mut walk = Walk {
        objects,
        stored: BTreeSet::new(),
        room: MAX_WALK_BYTES,
    };
    let mut edits = Edits::new();
    for commit in commits.iter().rev() {
        edits.clear();
        walk.difference(("", 0), (Some(&root), &commit.tree), &mut edits)?;
    }
    Some(Read {
        base,
        root,
        tree: newest.tree,
        trees: commits.iter().map(|commit| commit.tree).collect(),
        message: pushed_message(newest.message).to_string(),
        edits,
        stored: walk.stored,
    })
}

fn rebuilt(
    read: Read,
    objects: &Objects,
    stored: &BTreeMap<GitOid, Vec<u8>>,
) -> Option<(GitPushChange, PushedTree)> {
    let mut ops = Vec::new();
    let mut uploads = BTreeMap::<ObjectId, Vec<u8>>::new();
    let mut oids = BTreeMap::new();
    let mut named = BTreeMap::<GitOid, (ObjectId, u64)>::new();
    for (path, file) in read.edits {
        let path = ScopePath::parse(path).ok()?;
        let Some((mode, oid)) = file else {
            ops.push(DeltaOp::Delete { path });
            continue;
        };
        let (object_id, size_bytes) = match named.get(&oid) {
            Some(known) => *known,
            None => {
                let bytes = match objects.get(&oid) {
                    Some(object) => object.bytes.as_ref(),
                    None => stored.get(&oid)?,
                };
                let known = (blob_id(bytes), bytes.len() as u64);
                named.insert(oid, known);
                oids.insert(known.0, oid);
                uploads.insert(known.0, bytes.clone());
                known
            }
        };
        ops.push(DeltaOp::Upsert {
            path,
            mode,
            object_id,
            size_bytes,
        });
    }
    let edits = ops.iter().map(edit).collect::<Vec<_>>();
    let mut room = MAX_COPIED_BYTES;
    let root = folders::edited(&read.root, &edits, &oids, &mut room)?;
    if root.oid != read.tree || ops.is_empty() {
        return None;
    }
    let uploads = uploads
        .into_iter()
        .map(|(object_id, bytes)| UploadedObject { object_id, bytes });
    let change = GitPushChange {
        ops,
        uploads: uploads.collect(),
        git_blobs: BTreeMap::new(),
        message: read.message,
    };
    Some((change, PushedTree::known(edits, hex::encode(root.oid))))
}

struct FoundInMain {
    folders: Vec<(GitOid, Object)>,
    files: BTreeMap<GitOid, Vec<u8>>,
}

async fn found_in_main(
    state: &AppState,
    repo: &NativeRepo,
    (trees, wanted): (&Arc<Vec<MainTree>>, BTreeSet<GitOid>),
) -> Result<Option<FoundInMain>, ApiError> {
    let trees = trees.clone();
    let found = run_blocking(move || {
        let found = NewObjects::wanted_in(&trees, &wanted);
        let sizes = found.files.iter().map(|file| &file.size_bytes);
        if total_bytes(sizes) > MAX_STORED_BYTES {
            return Ok(None);
        }
        let folders = found.folders.iter();
        let folders = folders.map(|folder| (folder.oid, Object::new(Kind::Tree, folder.object())));
        let files = found.files.iter().map(|file| (file.oid, file.object_id));
        Ok(Some((folders.collect(), files.collect::<Vec<_>>())))
    });
    let Some((folders, named)) = found.await? else {
        return Ok(None);
    };
    let ids = named.iter().map(|(_, id)| *id).collect();
    let blobs = contents(state, repo, (ids, true), MAX_STORED_BYTES).await?;
    let mut files = BTreeMap::new();
    for (oid, id) in named {
        let intact = |bytes: &&Vec<u8>| Kind::Blob.oid(bytes) == Some(oid);
        let Some(bytes) = blobs.get(&id).filter(intact) else {
            return Ok(None);
        };
        files.insert(oid, bytes.clone());
    }
    Ok(Some(FoundInMain { folders, files }))
}

struct Current {
    revision_id: String,
    commit: Anchor,
    built: Option<(Arc<Folder>, Folder, Contents)>,
}

impl Current {
    fn objects(&self) -> Objects {
        let mut objects = Objects::new();
        let Some((base, root, blobs)) = &self.built else {
            return objects;
        };
        let mut new = NewObjects::default();
        new.add(root, Some(base));
        for folder in new.folders {
            objects.insert(folder.oid, Object::new(Kind::Tree, folder.object()));
        }
        for file in new.files {
            if let Some(bytes) = blobs.get(&file.object_id) {
                objects.insert(file.oid, Object::new(Kind::Blob, bytes.clone()));
            }
        }
        if let Some(oid) = parse_oid(&self.commit.oid) {
            let text = self.commit.object.clone().into_bytes();
            objects.insert(oid, Object::new(Kind::Commit, text));
        }
        objects
    }
}

async fn current_revision(
    state: &AppState,
    repo: &NativeRepo,
    (tip, known): (&RequestTip, &Known),
    trees: &[MainTree],
) -> Result<Option<Current>, ApiError> {
    let Some(commit) = known.commits.get(&tip.revision.request_id) else {
        return Ok(None);
    };
    let base = known.base_oids.get(&native_state_key(tip.base()));
    let base = base.and_then(|oid| trees.iter().find(|tree| tree.commit_oid == *oid));
    let built = match base {
        Some(base) => request_root(state, repo, (tip, base), MAX_STORED_BYTES).await?,
        None => None,
    };
    let built = built
        .zip(base)
        .map(|((root, blobs), base)| (base.root.clone(), root, blobs));
    let same = |root: &Folder| commit.tree() == Some(&hex::encode(root.oid));
    Ok(Some(Current {
        revision_id: tip.revision.revision_id.clone(),
        commit: commit.clone(),
        built: built.filter(|(_, root, _)| same(root)),
    }))
}

fn last_state_of(chain: &[MainAnchor], base: usize, heads: &ZoneSeqs) -> Option<ZoneSeqs> {
    let at = &chain[base];
    let known = match base.checked_sub(1).map(|next| &chain[next]) {
        None => native_state_key(&at.seqs) == native_state_key(heads),
        Some(next) => {
            let sum = |seqs: &ZoneSeqs| seqs.values().sum::<u64>();
            next.repo_seq == at.repo_seq + 1 || sum(&next.seqs) == sum(&at.seqs) + 1
        }
    };
    known.then(|| at.seqs.clone())
}

fn small_enough_to_export(trees: &[MainTree], base: &str) -> bool {
    let Some(from) = trees.iter().position(|tree| tree.commit_oid == base) else {
        return false;
    };
    let mut replaced = NewObjects::default();
    for pair in trees[from..].windows(2) {
        replaced.add(&pair[0].root, Some(&pair[1].root));
    }
    let replaced = total_bytes(replaced.files.iter().map(|file| &file.size_bytes));
    let newest = trees.last().map_or(0, |tree| tree.root.content_bytes());
    newest.saturating_add(replaced) <= MAX_EXPORT_BYTES
}

pub(in crate::vcs) fn through_git<T>(reason: &'static str) -> Option<T> {
    tracing::info!(reason, "receiving a push through Git");
    None
}

pub(in crate::vcs) async fn receive_direct(
    state: &AppState,
    repo: &NativeRepo,
    tips: Vec<RequestTip>,
    sent: SentPush,
) -> Result<Option<ReceivedPush>, ApiError> {
    let SentPush {
        old,
        new,
        haves,
        pack,
    } = sent;
    let unpacked = run_blocking(move || Ok(Unpacked::read(&pack))).await?;
    let Some(unpacked) = unpacked.filter(|_| tips.len() <= 1) else {
        return Ok(through_git("unusual upload"));
    };
    let store = state.metadata.native_vcs();
    let (known, heads) = try_join!(known_tips(state, repo, &tips, &[]), async {
        Ok(store.zone_heads(&repo.repo_id, &repo.zones).await?)
    })?;
    let floors = heads
        .iter()
        .map(|(zone, head)| (zone.clone(), head.history_floor_seq))
        .collect::<ZoneSeqs>();
    let lone = |tip: &RequestTip| tip.parent.is_none() && tip.revision.base_ops.is_empty();
    if tips
        .iter()
        .any(|tip| !lone(tip) || is_pruned(repo, &floors, tip.base()))
    {
        return Ok(through_git("stacked or very old request"));
    }
    let heads = heads
        .into_iter()
        .map(|(zone, head)| (zone, head.head_seq))
        .collect::<ZoneSeqs>();
    let chain = chain_of(&known.found.chain);
    let latest = chain.first().map(|main| native_state_key(&main.seqs));
    let (chain, heads) = if latest == Some(native_state_key(&heads)) {
        (chain, heads)
    } else {
        match advanced(state, repo, &known.found).await {
            Some(Advanced { chain, heads }) => (chain, heads),
            None => return Ok(through_git("main moved too far")),
        }
    };
    let trees = state.main_trees.of(repo);
    let newest = trees.last().map(|tree| &tree.commit_oid);
    if newest.is_none() || newest != chain.first().map(|main| &main.commit.oid) {
        return Ok(through_git("no folder lists"));
    }
    let listed = trees
        .iter()
        .rev()
        .zip(&chain)
        .take_while(|(tree, main)| tree.commit_oid == main.commit.oid);
    let trees = Arc::new(trees[trees.len() - listed.count()..].to_vec());
    let current = match tips.first() {
        Some(tip) => match current_revision(state, repo, (tip, &known), &trees).await? {
            Some(current) if Some(&current.commit.oid) == old.as_ref() => Some(current),
            _ => return Ok(through_git("request moved")),
        },
        None => None,
    };
    let builds_on = unpacked.builds_on();
    let Some(main) = found_in_main(state, repo, (&trees, builds_on)).await? else {
        return Ok(through_git("large files changed"));
    };
    let (mains, revision) = (trees.clone(), current.as_ref());
    let kept_tree = revision.map(|current| current.commit.tree().and_then(parse_oid));
    let revision_id = revision.map(|current| current.revision_id.clone());
    let read = run_blocking(move || {
        let mut known = current.map(|current| current.objects()).unwrap_or_default();
        let earlier = known.clone();
        known.extend(main.folders);
        let files = main.files.into_iter();
        known.extend(files.map(|(oid, bytes)| (oid, Object::new(Kind::Blob, bytes))));
        let Some(mut objects) = unpacked.resolve(&known) else {
            return Ok(None);
        };
        let cut_here = |oid: &String| parse_oid(oid).is_some_and(|oid| objects.contains_key(&oid));
        if haves.iter().any(cut_here) {
            return Ok(None);
        }
        for (oid, object) in earlier {
            objects.entry(oid).or_insert(object);
        }
        let read = read_commits(&objects, &new, (&chain, &mains))
            .filter(|read| small_enough_to_export(&mains, &chain[read.base].commit.oid));
        Ok(read.map(|read| (objects, read, chain)))
    });
    let Some((objects, read, chain)) = read.await? else {
        return Ok(through_git("history or base not known"));
    };
    let base_oid = chain[read.base].commit.oid.clone();
    let base_seqs =
        last_state_of(&chain, read.base, &heads).filter(|seqs| !is_pruned(repo, &floors, seqs));
    let Some(base_seqs) = base_seqs else {
        return Ok(through_git("base state not known"));
    };
    let Some(main) = found_in_main(state, repo, (&trees, read.stored.clone())).await? else {
        return Ok(through_git("large files kept"));
    };
    if main.files.len() != read.stored.len() {
        return Ok(through_git("files missing"));
    }
    let kept_old_tree = match kept_tree {
        None => true,
        Some(tree) => tree.is_some_and(|tree| read.trees.contains(&tree)),
    };
    let onto_newest = read.base == 0;
    let built = copied(state, move || Ok(rebuilt(read, &objects, &main.files))).await?;
    let Some((change, tree)) = built else {
        return Ok(through_git("folders differ"));
    };
    Ok(Some(ReceivedPush {
        base_seqs: normalized(repo, &base_seqs),
        heads,
        base_oid,
        onto_newest,
        revision_id,
        kept_old_tree,
        change,
        tree,
    }))
}
