use super::{
    Content, Edit, ExportedRepo, Plan, Planned, Tree,
    blob_packs::Scope,
    fast_import::{GitOid, object_oid},
    window::step,
};
use crate::{
    lru::Lru,
    vcs::{access::NativeRepo, keyed_locks::KeyedLocks},
};
use scope_domain::policy::ScopePath;
use scope_vcs::{FileMode, ObjectId, ZoneEntry};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::Arc,
};
use tokio::sync::Semaphore;

const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_VIEW_BYTES: usize = 16 * 1024 * 1024;
pub(super) const MAX_COPIED_BYTES: usize = if cfg!(test) { 1 } else { 32 } * 256 * 1024;
const MAX_VIEWS: usize = 256;
const MAX_PUBLISHED: usize = 16;
const MAX_CONCURRENT_COPIES: usize = 4;
const MAX_DEPTH: usize = 128;
const ENTRY_BYTES: usize = 160;
const FOLDER_MODE: &str = "40000";

#[derive(Clone)]
pub(super) struct StoredFile {
    pub(super) mode: FileMode,
    pub(super) object_id: ObjectId,
    pub(super) size_bytes: u64,
    pub(super) oid: GitOid,
}

#[derive(Clone)]
pub(super) enum Node {
    File(StoredFile),
    Folder(Arc<Folder>),
}

#[derive(Clone, Default)]
pub(super) struct Folder {
    pub(super) oid: GitOid,
    pub(super) entries: BTreeMap<Arc<str>, Node>,
    bytes: usize,
}

type FileEdit<'a> = (&'a str, Option<StoredFile>);

#[derive(Default)]
pub(super) struct NewObjects<'a> {
    seen: BTreeSet<GitOid>,
    pub(super) folders: Vec<&'a Folder>,
    pub(super) files: Vec<&'a StoredFile>,
}

impl Folder {
    pub(super) fn object(&self) -> Vec<u8> {
        let slash: fn(&Node) -> &'static [u8] = |node| match node {
            Node::File(_) => b"",
            Node::Folder(_) => b"/",
        };
        let mut entries = self.entries.iter().collect::<Vec<_>>();
        entries.sort_unstable_by(|(left, left_node), (right, right_node)| {
            let left = left.bytes().chain(slash(left_node).iter().copied());
            left.cmp(right.bytes().chain(slash(right_node).iter().copied()))
        });
        let mut object = Vec::with_capacity(entries.len() * 48);
        for (name, node) in entries {
            let (mode, oid) = match node {
                Node::File(file) => (format!("{:o}", file.mode.bits()), &file.oid),
                Node::Folder(folder) => (FOLDER_MODE.to_string(), &folder.oid),
            };
            object.extend_from_slice(format!("{mode} {name}\0").as_bytes());
            object.extend_from_slice(oid);
        }
        object
    }

    fn edited(&self, edits: Vec<FileEdit<'_>>, room: &mut usize) -> Option<Self> {
        let added = edits.iter().filter(|(path, _)| !path.contains('/'));
        let added = added.map(|(path, _)| file_bytes(path));
        *room = room.checked_sub(self.own_bytes() + added.sum::<usize>())?;
        let mut entries = self.entries.clone();
        let mut inside = BTreeMap::<&str, Vec<FileEdit<'_>>>::new();
        let mut added = Vec::new();
        for (path, file) in edits {
            if let Some((folder, rest)) = path.split_once('/') {
                inside.entry(folder).or_default().push((rest, file));
            } else if let Some(file) = file {
                added.push((path, file));
            } else if let Some(Node::Folder(_)) = entries.remove(path) {
                return None;
            }
        }
        for (name, edits) in inside {
            let folder = match entries.get(name) {
                Some(Node::Folder(folder)) => folder.edited(edits, room)?,
                None => Self::default().edited(edits, room)?,
                Some(Node::File(_)) => return None,
            };
            if folder.entries.is_empty() {
                entries.remove(name);
            } else {
                entries.insert(name.into(), Node::Folder(Arc::new(folder)));
            }
        }
        for (name, file) in added {
            if let Some(Node::Folder(_)) = entries.insert(name.into(), Node::File(file)) {
                return None;
            }
        }
        let mut folder = Self {
            entries,
            ..Self::default()
        };
        folder.oid = object_oid("tree", &folder.object());
        let inside = folder.entries.values().map(|node| match node {
            Node::File(_) => 0,
            Node::Folder(folder) => folder.bytes,
        });
        folder.bytes = folder.own_bytes() + inside.sum::<usize>();
        Some(folder)
    }

    fn collect<'a>(&'a self, before: Option<&Self>, new: &mut NewObjects<'a>) {
        if before.is_some_and(|before| before.oid == self.oid) || !new.seen.insert(self.oid) {
            return;
        }
        new.folders.push(self);
        for (name, node) in &self.entries {
            let old = before.and_then(|before| before.entries.get(name));
            match (node, old) {
                (Node::File(file), Some(Node::File(old))) if old.oid == file.oid => {}
                (Node::File(file), _) => {
                    if new.seen.insert(file.oid) {
                        new.files.push(file);
                    }
                }
                (Node::Folder(folder), Some(Node::Folder(old))) => folder.collect(Some(old), new),
                (Node::Folder(folder), _) => folder.collect(None, new),
            }
        }
    }

    pub(super) fn content_bytes(&self) -> u64 {
        let sizes = self.entries.values().map(|node| match node {
            Node::File(file) => file.size_bytes,
            Node::Folder(folder) => folder.content_bytes(),
        });
        sizes.fold(0, u64::saturating_add)
    }

    fn own_bytes(&self) -> usize {
        let names = self.entries.keys().map(|name| ENTRY_BYTES + name.len());
        size_of::<Self>() + names.sum::<usize>()
    }

    fn git_ids(&self, ids: &mut BTreeMap<ObjectId, GitOid>) {
        for node in self.entries.values() {
            match node {
                Node::File(file) => {
                    ids.insert(file.object_id, file.oid);
                }
                Node::Folder(folder) => folder.git_ids(ids),
            }
        }
    }

    pub(super) fn lists_exactly(&self, files: &Tree) -> bool {
        let mut ids = BTreeMap::new();
        self.git_ids(&mut ids);
        let listed = files
            .iter()
            .map(|(path, entry)| {
                let path = path.as_str().strip_prefix('/')?;
                Some((path, entry.mode, *ids.get(&entry.object_id)?))
            })
            .collect::<Option<Vec<_>>>();
        listed.is_some_and(|listed| listed_oid(&listed) == self.oid)
    }
}

impl<'a> NewObjects<'a> {
    pub(super) fn add(&mut self, root: &'a Folder, before: Option<&Folder>) {
        root.collect(before, self);
    }

    pub(super) fn wanted_in(trees: &'a [MainTree], wanted: &BTreeSet<GitOid>) -> Self {
        let mut found = Self::default();
        if let Some(newest) = trees.last().filter(|_| !wanted.is_empty()) {
            found.pick(&newest.root, wanted);
            for pair in trees.windows(2).rev() {
                let mut replaced = Self::default();
                replaced.add(&pair[0].root, Some(&pair[1].root));
                let mut new = |oid: &GitOid| wanted.contains(oid) && found.seen.insert(*oid);
                replaced.folders.retain(|folder| new(&folder.oid));
                replaced.files.retain(|file| new(&file.oid));
                found.folders.extend(replaced.folders);
                found.files.extend(replaced.files);
            }
        }
        found
    }

    fn pick(&mut self, folder: &'a Folder, wanted: &BTreeSet<GitOid>) {
        if wanted.contains(&folder.oid) && self.seen.insert(folder.oid) {
            self.folders.push(folder);
        }
        for node in folder.entries.values() {
            match node {
                Node::File(file) if wanted.contains(&file.oid) => {
                    if self.seen.insert(file.oid) {
                        self.files.push(file);
                    }
                }
                Node::File(_) => {}
                Node::Folder(folder) => self.pick(folder, wanted),
            }
        }
    }

    pub(super) fn fit(&self, max_pack: usize, max_content: u64) -> bool {
        let entries = self.folders.iter().map(|folder| folder.entries.len());
        let least_packed = entries.sum::<usize>() * size_of::<GitOid>();
        let folders = self.folders.iter().map(|folder| folder.own_bytes() as u64);
        let files = self.files.iter().map(|file| file.size_bytes);
        let content = folders.chain(files).fold(0, u64::saturating_add);
        least_packed <= max_pack && content <= max_content
    }
}

fn file_bytes(path: &str) -> usize {
    ENTRY_BYTES + path.rsplit('/').next().map_or(0, str::len)
}

fn listed_oid(files: &[(&str, FileMode, GitOid)]) -> GitOid {
    let mut object = Vec::new();
    let mut rest = files;
    while let Some((path, mode, oid)) = rest.first() {
        let Some((folder, _)) = path.split_once('/') else {
            object.extend_from_slice(format!("{:o} {path}\0", mode.bits()).as_bytes());
            object.extend_from_slice(oid);
            rest = &rest[1..];
            continue;
        };
        let within = |path: &str| path.strip_prefix(folder)?.strip_prefix('/').map(str::len);
        let count = rest
            .iter()
            .take_while(|(path, ..)| within(path).is_some())
            .count();
        let inside = rest[..count]
            .iter()
            .map(|(path, mode, oid)| (&path[folder.len() + 1..], *mode, *oid))
            .collect::<Vec<_>>();
        object.extend_from_slice(format!("{FOLDER_MODE} {folder}\0").as_bytes());
        object.extend_from_slice(&listed_oid(&inside));
        rest = &rest[count..];
    }
    object_oid("tree", &object)
}

#[derive(Clone)]
pub(super) struct MainTree {
    pub(super) commit_oid: String,
    pub(super) root: Arc<Folder>,
}

fn git_edits<'a>(
    edits: impl Iterator<Item = (&'a ScopePath, Option<&'a ZoneEntry>)>,
    oids: &BTreeMap<ObjectId, GitOid>,
) -> Option<Vec<FileEdit<'a>>> {
    let stored = |entry: &ZoneEntry| {
        Some(StoredFile {
            mode: entry.mode,
            object_id: entry.object_id,
            size_bytes: entry.size_bytes,
            oid: *oids.get(&entry.object_id)?,
        })
    };
    edits
        .map(|(path, entry)| {
            let file = match entry {
                Some(entry) => Some(stored(entry)?),
                None => None,
            };
            let path = path.as_str().strip_prefix('/')?;
            (path.split('/').count() <= MAX_DEPTH).then_some((path, file))
        })
        .collect()
}

pub(super) fn edited(
    root: &Folder,
    edits: &[Edit],
    oids: &BTreeMap<ObjectId, GitOid>,
    room: &mut usize,
) -> Option<Folder> {
    let edits = edits.iter().map(|(path, entry)| (path, entry.as_ref()));
    root.edited(git_edits(edits, oids)?, room)
}

fn latest_bytes(published: &[Planned]) -> usize {
    let mut files = HashSet::<&ScopePath>::new();
    for commit in published {
        match commit.content.rebuilt() {
            Content::Full(tree) => files = tree.keys().collect(),
            Content::Edits(edits) => {
                for (path, entry) in edits {
                    match entry {
                        Some(_) => files.insert(path),
                        None => files.remove(path),
                    };
                }
            }
            Content::Existing(..) => {}
        }
    }
    let mut folders = HashSet::<&str>::new();
    for path in &files {
        let mut inside = path.as_str();
        while let Some((folder, _)) = inside.rsplit_once('/')
            && !folder.is_empty()
            && folders.insert(folder)
        {
            inside = folder;
        }
    }
    let files = files.into_iter().map(|path| file_bytes(path.as_str()));
    let folders = folders.into_iter();
    let folders = folders.map(|folder| size_of::<Folder>() + file_bytes(folder));
    files.chain(folders).sum()
}

fn whole(tree: &Tree, oids: &BTreeMap<ObjectId, GitOid>, room: &mut usize) -> Option<Folder> {
    let files = tree.iter().map(|(path, entry)| (path, Some(entry)));
    Folder::default().edited(git_edits(files, oids)?, room)
}

pub(super) fn published_trees(
    plan: &Plan,
    oids: &BTreeMap<ObjectId, String>,
) -> Option<Vec<MainTree>> {
    let published = |commit: &&Planned| matches!(commit.content, Content::Existing(_, Some(_)));
    let main = &plan.commits[..=plan.main_tip?];
    let count = main.iter().take_while(published).count();
    let size = latest_bytes(&main[..count]);
    let keep = (MAX_VIEW_BYTES / size.max(1)).min(MAX_PUBLISHED);
    if keep == 0 {
        return None;
    }
    let oids = oids
        .iter()
        .filter_map(|(id, oid)| Some((*id, hex::decode(oid).ok()?.try_into().ok()?)))
        .collect::<BTreeMap<_, GitOid>>();
    let (older, recent) = main[..count].split_at(count.saturating_sub(keep));
    let mut files = Tree::new();
    for commit in older {
        step(&mut files, commit);
    }
    let mut room = 4 * MAX_VIEW_BYTES;
    let mut trees = Vec::<MainTree>::new();
    for commit in recent {
        let Content::Existing(anchor, Some(content)) = &commit.content else {
            return None;
        };
        let root = match (content.as_ref(), trees.last()) {
            (Content::Edits(edits), Some(before)) => edited(&before.root, edits, &oids, &mut room),
            (Content::Full(tree), _) => whole(tree, &oids, &mut room),
            _ => {
                step(&mut files, commit);
                whole(&files, &oids, &mut room)
            }
        };
        let root = root.filter(|root| anchor.tree() == Some(&hex::encode(root.oid)))?;
        trees.push(MainTree {
            commit_oid: anchor.oid.clone(),
            root: Arc::new(root),
        });
    }
    Some(trees)
}

pub(crate) struct MainTrees {
    kept: Lru<Scope, Vec<MainTree>>,
    building: KeyedLocks,
    pub(super) copying: Arc<Semaphore>,
}

impl Default for MainTrees {
    fn default() -> Self {
        Self {
            kept: Lru::new(MAX_BYTES, MAX_VIEWS),
            building: KeyedLocks::default(),
            copying: Arc::new(Semaphore::new(MAX_CONCURRENT_COPIES)),
        }
    }
}

impl MainTrees {
    pub(super) fn building(&self, repo: &NativeRepo) -> Arc<tokio::sync::Mutex<()>> {
        self.building.get(&format!(
            "{}/{}/{}",
            repo.repo_id,
            repo.incarnation_id,
            repo.view.as_str()
        ))
    }

    pub(super) fn of(&self, repo: &NativeRepo) -> Arc<Vec<MainTree>> {
        self.kept.get(&Scope::main(repo)).unwrap_or_default()
    }

    pub(super) fn remember(&self, repo: &NativeRepo, exported: &mut ExportedRepo) {
        let trees = std::mem::take(&mut exported.main_trees);
        if exported.invalid.is_empty() {
            self.keep(repo, trees);
        }
    }

    pub(super) fn keep(&self, repo: &NativeRepo, mut trees: Vec<MainTree>) {
        let Some(newest) = trees.last() else {
            return;
        };
        let mut bytes = newest.root.bytes;
        if bytes > MAX_VIEW_BYTES {
            return;
        }
        let mut kept = 1;
        for pair in trees.windows(2).rev() {
            let mut replaced = NewObjects::default();
            replaced.add(&pair[0].root, Some(&pair[1].root));
            let folders = replaced.folders.iter();
            bytes += folders.map(|folder| folder.own_bytes()).sum::<usize>();
            if bytes > MAX_VIEW_BYTES {
                break;
            }
            kept += 1;
        }
        trees.drain(..trees.len() - kept);
        self.kept.insert(Scope::main(repo), Arc::new(trees), bytes);
    }
}
