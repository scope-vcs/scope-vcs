use crate::is_source_file;
use scope_domain::dependency_analysis::ExtractorVersions;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

pub const FILE_MEMORY_FLAG: &str = "--file-memory";
pub const SOURCE_CONTENTS_FILE: &str = "sources";
pub const KNOWN_FINDINGS_FILE: &str = "known";
pub const LEARNED_FINDINGS_FILE: &str = "learned";
pub const MAX_FILE_MEMORY_BYTES: usize = 8 * 1024 * 1024;

const ID_BYTES: usize = 32;
const FRAME_BYTES: usize = 2 * ID_BYTES + 4;

pub type ContentId = [u8; ID_BYTES];
pub type FileId = [u8; ID_BYTES];

#[derive(Serialize, Deserialize)]
pub struct SourceContent {
    pub path: String,
    pub content: ContentId,
    pub left_out: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct FindingsKey {
    file: FileId,
    seen_as: [u8; ID_BYTES],
}

pub fn can_be_left_out(path: &str) -> bool {
    path.ends_with(".rs") || is_source_file(path)
}

pub fn remembered_files(known: &[u8]) -> HashSet<FileId> {
    frames(known).map(|(key, _)| key.file).collect()
}

pub fn file_id(path: &str, content: &ContentId) -> FileId {
    Sha256::new_with_prefix(content)
        .chain_update(path)
        .finalize()
        .into()
}

fn reader() -> String {
    ExtractorVersions::polyglot_default().canonical_key()
}

fn intact_frames_start(bytes: &[u8]) -> Option<usize> {
    let (digest, content) = bytes.split_at_checked(ID_BYTES)?;
    let reader = reader();
    let intact = bytes.len() <= MAX_FILE_MEMORY_BYTES
        && content.starts_with(reader.as_bytes())
        && Sha256::digest(content).as_slice() == digest;
    intact.then_some(ID_BYTES + reader.len())
}

fn frames(bytes: &[u8]) -> impl Iterator<Item = (FindingsKey, Range<usize>)> {
    let mut at = intact_frames_start(bytes).unwrap_or(bytes.len());
    std::iter::from_fn(move || {
        let (file, rest) = bytes.get(at..)?.split_first_chunk()?;
        let (seen_as, rest) = rest.split_first_chunk()?;
        let (length, rest) = rest.split_first_chunk()?;
        let (file, seen_as) = (*file, *seen_as);
        let start = at + FRAME_BYTES;
        at = start + u32::from_le_bytes(*length) as usize;
        (at - start <= rest.len()).then_some((FindingsKey { file, seen_as }, start..at))
    })
}

#[derive(Debug, Default)]
pub struct LeftOut {
    paths: HashSet<String>,
    needed: AtomicBool,
}

impl LeftOut {
    pub fn note_if_needed(&self, path: &str) {
        if self.paths.contains(path) {
            self.needed.store(true, Ordering::Relaxed);
        }
    }
}

#[derive(Default)]
pub struct FileMemory {
    directory: Option<PathBuf>,
    files: HashMap<String, FileId>,
    left_out: Arc<LeftOut>,
    bytes: Vec<u8>,
    known: HashMap<FindingsKey, Range<usize>>,
    used: Mutex<Used>,
}

#[derive(Default)]
struct Used {
    findings: HashMap<FindingsKey, Findings>,
    learned_bytes: usize,
}

enum Findings {
    Known,
    Learned(Vec<u8>),
    TooLarge,
}

impl FileMemory {
    pub fn open(directory: &Path) -> io::Result<Self> {
        let sources = fs::read(directory.join(SOURCE_CONTENTS_FILE))?;
        let sources = serde_json::from_slice::<Vec<SourceContent>>(&sources)?;
        let bytes = fs::read(directory.join(KNOWN_FINDINGS_FILE)).unwrap_or_default();
        let left_out = sources.iter().filter(|source| source.left_out);
        Ok(Self {
            directory: Some(directory.to_owned()),
            left_out: Arc::new(LeftOut {
                paths: left_out.map(|source| source.path.clone()).collect(),
                needed: AtomicBool::new(false),
            }),
            files: sources
                .into_iter()
                .map(|source| {
                    let id = file_id(&source.path, &source.content);
                    (source.path, id)
                })
                .collect(),
            known: frames(&bytes).collect(),
            bytes,
            used: Mutex::default(),
        })
    }

    pub fn left_out(&self) -> &Arc<LeftOut> {
        &self.left_out
    }

    pub fn findings<T: Serialize + DeserializeOwned, E>(
        &self,
        path: &str,
        seen_as: &[&[u8]],
        read: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let Some(file) = self.files.get(path) else {
            return read();
        };
        let mut digest = Sha256::new();
        for part in seen_as {
            digest.update((part.len() as u64).to_le_bytes());
            digest.update(part);
        }
        let key = FindingsKey {
            file: *file,
            seen_as: digest.finalize().into(),
        };
        let known = self.known.get(&key).map(|place| &self.bytes[place.clone()]);
        if let Some(findings) = known.and_then(|known| serde_json::from_slice(known).ok()) {
            self.used().findings.insert(key, Findings::Known);
            return Ok(findings);
        }
        let findings = read()?;
        self.learn(key, &findings);
        Ok(findings)
    }

    fn learn(&self, key: FindingsKey, findings: &impl Serialize) {
        let learned = serde_json::to_vec(findings).ok();
        let mut used = self.used();
        let room = MAX_FILE_MEMORY_BYTES - used.learned_bytes;
        let found = learned
            .filter(|learned| learned.len() <= room)
            .map_or(Findings::TooLarge, Findings::Learned);
        if let Findings::Learned(learned) = &found {
            used.learned_bytes += learned.len();
        }
        used.findings.insert(key, found);
    }

    fn used(&self) -> MutexGuard<'_, Used> {
        self.used.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn needs_a_left_out_file(&self) -> bool {
        self.left_out.needed.load(Ordering::Relaxed)
    }

    pub fn save(&self) -> io::Result<()> {
        let used = &self.used().findings;
        let Some(directory) = &self.directory else {
            return Ok(());
        };
        if used.values().all(|found| matches!(found, Findings::Known)) {
            return Ok(());
        }
        let unfinished = used
            .iter()
            .filter(|(_, found)| matches!(found, Findings::TooLarge))
            .map(|(key, _)| key.file)
            .collect::<HashSet<_>>();
        let finished = |key: &FindingsKey| !unfinished.contains(&key.file);
        let known = |place: &Range<usize>| &self.bytes[place.clone()];
        let mut now = used
            .iter()
            .filter(|(key, _)| finished(key))
            .filter_map(|(key, found)| match found {
                Findings::Known => Some((*key, known(self.known.get(key)?))),
                Findings::Learned(learned) => Some((*key, learned.as_slice())),
                Findings::TooLarge => None,
            })
            .collect::<Vec<_>>();
        now.sort_unstable_by_key(|(key, _)| *key);
        let earlier = frames(&self.bytes)
            .filter(|(key, _)| finished(key) && !used.contains_key(key))
            .map(|(key, place)| (key, known(&place)))
            .collect::<Vec<_>>();

        let mut bytes = vec![0; ID_BYTES];
        bytes.extend_from_slice(reader().as_bytes());
        keep_whole_files(&mut bytes, &now, MAX_FILE_MEMORY_BYTES);
        let limit = MAX_FILE_MEMORY_BYTES.min(2 * bytes.len());
        keep_whole_files(&mut bytes, &earlier, limit);
        let digest = Sha256::digest(&bytes[ID_BYTES..]);
        bytes[..ID_BYTES].copy_from_slice(&digest);
        fs::write(directory.join(LEARNED_FINDINGS_FILE), bytes)
    }
}

fn keep_whole_files(bytes: &mut Vec<u8>, findings: &[(FindingsKey, &[u8])], limit: usize) {
    for file in findings.chunk_by(|(left, _), (right, _)| left.file == right.file) {
        let size = file.iter().map(|(_, found)| FRAME_BYTES + found.len());
        if bytes.len() + size.sum::<usize>() > limit {
            continue;
        }
        for (key, found) in file {
            bytes.extend_from_slice(&key.file);
            bytes.extend_from_slice(&key.seen_as);
            bytes.extend_from_slice(&(found.len() as u32).to_le_bytes());
            bytes.extend_from_slice(found);
        }
    }
}
