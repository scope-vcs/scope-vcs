use super::fast_import::GitOid;
use flate2::bufread::ZlibDecoder;
use scope_vcs::FileMode;
use sha1_checked::{Digest as _, Sha1};
use std::{
    collections::{BTreeSet, HashMap},
    io::Read as _,
    sync::Arc,
};

const MAX_OBJECTS: u32 = 2_000;
const MAX_UNPACKED_BYTES: usize = if cfg!(test) { 1 } else { 8 } * 1024 * 1024;
const CHECKSUM_BYTES: usize = size_of::<GitOid>();
const SMALLEST_DELTA: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Commit,
    Tree,
    Blob,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Tree => "tree",
            Self::Blob => "blob",
        }
    }

    pub(super) fn oid(self, bytes: &[u8]) -> Option<GitOid> {
        let header = format!("{} {}\0", self.name(), bytes.len());
        hash(&[header.as_bytes(), bytes])
    }
}

#[derive(Clone)]
pub(super) struct Object {
    pub(super) kind: Kind,
    pub(super) bytes: Arc<Vec<u8>>,
}

impl Object {
    pub(super) fn new(kind: Kind, bytes: Vec<u8>) -> Self {
        let bytes = Arc::new(bytes);
        Self { kind, bytes }
    }
}

pub(super) type Objects = HashMap<GitOid, Object>;

enum Stored {
    Whole(Kind),
    ChangeAt(usize),
    ChangeOf(GitOid),
}

struct Entry {
    at: usize,
    stored: Stored,
    bytes: Vec<u8>,
}

pub(super) struct Unpacked {
    entries: Vec<Entry>,
    room: usize,
}

fn hash(parts: &[&[u8]]) -> Option<GitOid> {
    let mut hasher = Sha1::new();
    parts.iter().for_each(|part| hasher.update(part));
    let hashed = hasher.try_finalize();
    (!hashed.has_collision()).then(|| (*hashed.hash()).into())
}

fn next(rest: &mut &[u8]) -> Option<u8> {
    let (first, tail) = rest.split_first()?;
    *rest = tail;
    Some(*first)
}

fn size(rest: &mut &[u8], (mut size, mut shift): (usize, u32), mut more: bool) -> Option<usize> {
    while more {
        let byte = next(rest)?;
        size |= usize::from(byte & 0x7f) << shift;
        shift = Some(shift + 7).filter(|shift| *shift < 32)?;
        more = byte & 0x80 != 0;
    }
    Some(size)
}

fn distance(rest: &mut &[u8]) -> Option<usize> {
    let mut byte = next(rest)?;
    let mut distance = usize::from(byte & 0x7f);
    while byte & 0x80 != 0 {
        byte = next(rest)?;
        distance = distance.checked_add(1)?.checked_mul(128)? | usize::from(byte & 0x7f);
    }
    Some(distance)
}

impl Unpacked {
    pub(super) fn read(pack: &[u8]) -> Option<Self> {
        let (body, checksum) = pack.split_at_checked(pack.len().checked_sub(CHECKSUM_BYTES)?)?;
        if hash(&[body])? != *checksum {
            return None;
        }
        let mut rest = body.strip_prefix(b"PACK\0\0\0\x02")?;
        let count = u32::from_be_bytes(*rest.split_off(..4)?.first_chunk()?);
        if !(1..=MAX_OBJECTS).contains(&count) {
            return None;
        }
        let mut room = MAX_UNPACKED_BYTES;
        let mut entries = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let at = body.len() - rest.len();
            let first = next(&mut rest)?;
            let size = size(&mut rest, (usize::from(first & 15), 4), first & 0x80 != 0)?;
            room = room.checked_sub(size)?;
            let stored = match (first >> 4) & 7 {
                1 => Stored::Whole(Kind::Commit),
                2 => Stored::Whole(Kind::Tree),
                3 => Stored::Whole(Kind::Blob),
                6 => Stored::ChangeAt(at.checked_sub(distance(&mut rest)?)?),
                7 => Stored::ChangeOf(*rest.split_off(..CHECKSUM_BYTES)?.first_chunk()?),
                _ => return None,
            };
            let mut decoder = ZlibDecoder::new(rest);
            let mut bytes = Vec::with_capacity(size);
            let limit = size as u64 + 1;
            decoder.by_ref().take(limit).read_to_end(&mut bytes).ok()?;
            if bytes.len() != size {
                return None;
            }
            rest = decoder.into_inner();
            entries.push(Entry { at, stored, bytes });
        }
        rest.is_empty().then_some(Self { entries, room })
    }

    pub(super) fn builds_on(&self) -> BTreeSet<GitOid> {
        let named = self.entries.iter().filter_map(|entry| match entry.stored {
            Stored::ChangeOf(oid) => Some(oid),
            Stored::Whole(_) | Stored::ChangeAt(_) => None,
        });
        named.collect()
    }

    pub(super) fn resolve(self, known: &Objects) -> Option<Objects> {
        let mut room = self.room;
        let mut by_place = HashMap::<usize, Object>::new();
        let mut objects = Objects::new();
        let mut waiting = self.entries;
        while !waiting.is_empty() {
            let count = waiting.len();
            let mut later = Vec::new();
            for entry in waiting {
                let base = match &entry.stored {
                    Stored::Whole(kind) => Some(Object::new(*kind, Vec::new())),
                    Stored::ChangeAt(at) => by_place.get(at).cloned(),
                    Stored::ChangeOf(oid) => objects.get(oid).or(known.get(oid)).cloned(),
                };
                let Some(base) = base else {
                    later.push(entry);
                    continue;
                };
                let bytes = match entry.stored {
                    Stored::Whole(_) => entry.bytes,
                    Stored::ChangeAt(_) | Stored::ChangeOf(_) => {
                        changed(&base.bytes, &entry.bytes, &mut room)?
                    }
                };
                let oid = base.kind.oid(&bytes)?;
                let object = Object::new(base.kind, bytes);
                by_place.insert(entry.at, object.clone());
                if objects.insert(oid, object).is_some() {
                    return None;
                }
            }
            if later.len() == count {
                return None;
            }
            waiting = later;
        }
        Some(objects)
    }
}

fn changed(base: &[u8], delta: &[u8], room: &mut usize) -> Option<Vec<u8>> {
    let mut rest = delta;
    if delta.len() < SMALLEST_DELTA || size(&mut rest, (0, 0), true)? != base.len() {
        return None;
    }
    let wanted = size(&mut rest, (0, 0), true)?;
    *room = room.checked_sub(wanted)?;
    let mut built = Vec::with_capacity(wanted);
    while let Some(op) = next(&mut rest) {
        let piece = match op {
            0 => return None,
            1..0x80 => rest.split_off(..usize::from(op))?,
            0x80.. => {
                let mut fields = [0; 7];
                for (bit, field) in fields.iter_mut().enumerate() {
                    if op & (1 << bit) != 0 {
                        *field = usize::from(next(&mut rest)?);
                    }
                }
                let number =
                    |bytes: &[usize]| bytes.iter().rev().fold(0, |sum, byte| sum << 8 | byte);
                let start = number(&fields[..4]);
                let length = match number(&fields[4..]) {
                    0 => 0x10000,
                    length => length,
                };
                base.get(start..start.checked_add(length)?)?
            }
        };
        if piece.len() > wanted - built.len() {
            return None;
        }
        built.extend_from_slice(piece);
    }
    (built.len() == wanted).then_some(built)
}

pub(super) struct Commit<'a> {
    pub(super) tree: GitOid,
    pub(super) parent: &'a str,
    pub(super) message: &'a str,
}

pub(super) fn parse_oid(text: &str) -> Option<GitOid> {
    hex::decode(text).ok()?.try_into().ok()
}

pub(super) fn plain_commit<'a>(objects: &'a Objects, oid: &str) -> Option<Commit<'a>> {
    let object = objects.get(&parse_oid(oid)?)?;
    let text = std::str::from_utf8(&object.bytes).ok()?;
    let (headers, message) = text.split_once("\n\n")?;
    let mut lines = headers.split('\n');
    let tree = parse_oid(lines.next()?.strip_prefix("tree ")?)?;
    let parent = lines.next()?.strip_prefix("parent ")?;
    lines.next()?.strip_prefix("author ")?;
    lines.next()?.strip_prefix("committer ")?;
    let unusual = ["tree ", "parent ", "author ", "committer ", "encoding "];
    let unusual = lines.any(|line| unusual.iter().any(|name| line.starts_with(name)));
    let plain = object.kind == Kind::Commit && !unusual && !text.contains('\0');
    plain.then_some(Commit {
        tree,
        parent,
        message,
    })
}

pub(super) enum Listed {
    Folder,
    File(FileMode),
}

pub(super) fn plain_tree(object: &Object) -> Option<Vec<(Listed, &str, GitOid)>> {
    let mut entries = Vec::<(Listed, &str, GitOid)>::new();
    let mut rest = (object.kind == Kind::Tree).then_some(object.bytes.as_slice())?;
    let mut previous = Vec::new();
    while !rest.is_empty() {
        let end = rest.iter().position(|byte| *byte == 0)?;
        let line = std::str::from_utf8(rest.split_off(..end)?).ok()?;
        let oid = *rest.split_off(..=CHECKSUM_BYTES)?.last_chunk()?;
        let (mode, name) = line.split_once(' ')?;
        let (listed, slash) = match mode {
            "40000" => (Listed::Folder, "/"),
            "100644" => (Listed::File(FileMode::Regular), ""),
            "100755" => (Listed::File(FileMode::Executable), ""),
            "120000" => (Listed::File(FileMode::Symlink), ""),
            _ => return None,
        };
        let sorted = [name, slash].concat().into_bytes();
        if name.is_empty() || name.contains('/') || sorted <= previous {
            return None;
        }
        previous = sorted;
        entries.push((listed, name, oid));
    }
    Some(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write as _;

    fn number(mut value: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        while value > 0x7f {
            bytes.push((value & 0x7f) as u8 | 0x80);
            value >>= 7;
        }
        bytes.push(value as u8);
        bytes
    }

    fn entry(kind: u8, size: usize, name: &[u8], content: &[u8]) -> Vec<u8> {
        let mut entry = vec![(kind << 4) | (size & 15) as u8 | 0x80];
        entry.extend(number(size >> 4));
        entry.extend_from_slice(name);
        let mut encoder = ZlibEncoder::new(entry, Compression::default());
        encoder.write_all(content).unwrap();
        encoder.finish().unwrap()
    }

    fn pack(entries: &[Vec<u8>]) -> Vec<u8> {
        let mut pack = b"PACK\0\0\0\x02".to_vec();
        pack.extend_from_slice(&(entries.len() as u32).to_be_bytes());
        pack.extend(entries.concat());
        let checksum = hash(&[&pack]).unwrap();
        pack.extend_from_slice(&checksum);
        pack
    }

    fn objects(entries: &[Vec<u8>]) -> Option<Objects> {
        Unpacked::read(&pack(entries))?.resolve(&Objects::new())
    }

    fn grown(base: &[u8], from: &[u8], extra: u8) -> Vec<u8> {
        let copy = [0b1011_0000, base.len() as u8, (base.len() >> 8) as u8];
        let sizes = [number(base.len()), number(base.len() + 1)].concat();
        let delta = [&sizes[..], &copy, &[1, extra]].concat();
        entry(7, delta.len(), from, &delta)
    }

    #[test]
    fn uploads_cannot_unpack_past_the_limit_or_repeat_an_object() {
        let base = vec![b'x'; 40_000];
        let whole = entry(3, base.len(), b"", &base);
        let name = Kind::Blob.oid(&base).unwrap();
        let mut changes = (0..30).map(|extra| grown(&base, &name, extra));
        let few = [changes.next().unwrap(), whole];
        let expected = Kind::Blob.oid(&[&base[..], &[0]].concat()).unwrap();
        assert!(objects(&few).unwrap().contains_key(&expected));

        assert!(objects(&few[..1]).is_none());
        assert!(objects(&[&few[..], &few[1..]].concat()).is_none());
        assert!(objects(&[&few[..], &changes.collect::<Vec<_>>()].concat()).is_none());
        assert!(objects(&[entry(3, base.len() + 1, b"", &base)]).is_none());
        assert!(objects(&[entry(3, 9, b"", &base)]).is_none());
        assert!(objects(&[entry(3, MAX_UNPACKED_BYTES + 1, b"", b"")]).is_none());
    }

    #[test]
    fn different_files_made_to_share_one_sha1_are_refused() {
        let pair: [&[u8]; 2] = [
            include_bytes!("unpack/sha-mbles-1.bin"),
            include_bytes!("unpack/sha-mbles-2.bin"),
        ];
        let plain = pair.map(<sha1::Sha1 as sha1::Digest>::digest);
        assert_ne!(pair[0], pair[1]);
        assert_eq!(plain[0], plain[1]);
        assert_eq!(pair.map(|file| hash(&[file])), [None, None]);
    }
}
