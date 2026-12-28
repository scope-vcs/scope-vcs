use super::{Anchor, Blobs, Content, Edit, InvalidAnchor, Plan, Planned, plan::existing_commit};
use crate::{
    error::ApiError,
    git::command::{
        MAX_GIT_MEMORY_BYTES, git_command_output_with_timeout, init_bare, prepare_git_subprocess,
        record_git_exit, truncated_git_stderr,
    },
};
use flate2::{Compression, write::ZlibEncoder};
use scope_domain::{git_commit::CommitText, policy::ScopePath};
use scope_git_process::{ProcessLimits, run_with_stdin_reader};
use scope_vcs::{ObjectId, ZoneEntry};
use sha1::{Digest, Sha1};
use std::{
    collections::{BTreeMap, VecDeque},
    io::{Cursor, Read, Write},
    path::Path,
    process::Command,
    time::Duration,
};

pub(super) fn quote_path(path: &ScopePath) -> String {
    let mut quoted = String::from("\"");
    for character in path.as_str().trim_start_matches('/').chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            control if control.is_control() => {
                let mut buffer = [0_u8; 4];
                for byte in control.encode_utf8(&mut buffer).bytes() {
                    quoted.push_str(&format!("\\{byte:03o}"));
                }
            }
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

fn commit_text(commit: &Planned) -> CommitText {
    CommitText::new(&commit.author, commit.time, &commit.message)
}

fn commit_stream(
    plan: &Plan,
    blobs: &BTreeMap<ObjectId, String>,
    known: &BTreeMap<usize, String>,
    bridges: bool,
) -> Vec<u8> {
    let mut stream = String::with_capacity(plan.commits.len() * 256);
    for (index, commit) in plan.commits.iter().enumerate() {
        let known_parent = commit.parent.and_then(|parent| known.get(&parent));
        let wanted = match (bridges, &commit.content) {
            (true, Content::Existing(_, rebuilt)) => rebuilt.is_some(),
            (true, _) => known_parent.is_some(),
            (false, _) => !known.contains_key(&index),
        };
        let content = commit.content.rebuilt();
        if !wanted {
            continue;
        }
        let git_ref = if bridges {
            format!("refs/scope/bridges/{index}")
        } else {
            commit.git_ref.clone()
        };
        let CommitText {
            identity,
            time,
            message,
        } = commit_text(commit);
        stream.push_str(&format!(
            "commit {git_ref}\nmark :{}\nauthor {identity} {time} +0000\ncommitter {identity} {time} +0000\ndata {}\n{message}",
            commit_mark(index),
            message.len(),
        ));
        match (bridges, known_parent, commit.parent) {
            (true, _, Some(parent)) if matches!(content, Content::Edits(_)) => {
                stream.push_str(&format!("from :{}\n", commit_mark(parent)));
            }
            (true, ..) | (false, _, None) => {}
            (false, Some(oid), _) => stream.push_str(&format!("from {oid}\n")),
            (false, None, Some(parent)) => {
                stream.push_str(&format!("from :{}\n", commit_mark(parent)));
            }
        }
        if matches!(content, Content::Full(_)) && commit.parent.is_some() {
            stream.push_str("deleteall\n");
        }
        let mut modify = |path: &ScopePath, entry: Option<&ZoneEntry>| match entry {
            Some(entry) => {
                let blob = blobs.get(&entry.object_id).map_or("", String::as_str);
                let mode = entry.mode.bits();
                stream.push_str(&format!("M {mode:o} {blob} {}\n", quote_path(path)));
            }
            None => stream.push_str(&format!("D {}\n", quote_path(path))),
        };
        match content {
            Content::Full(tree) => tree
                .iter()
                .for_each(|(path, entry)| modify(path, Some(entry))),
            Content::Edits(edits) => {
                let (deletes, upserts) = edits
                    .iter()
                    .partition::<Vec<_>, _>(|(_, entry)| entry.is_none());
                for (path, entry) in deletes.into_iter().chain(upserts) {
                    modify(path, entry.as_ref());
                }
            }
            Content::Existing(..) => {}
        }
        stream.push('\n');
    }
    let tips = plan
        .main_tip
        .iter()
        .chain(plan.request_tips.iter().map(|(_, tip)| tip));
    for (tip, oid) in tips.filter_map(|tip| Some((tip, known.get(tip)?))) {
        if !bridges {
            let git_ref = &plan.commits[*tip].git_ref;
            stream.push_str(&format!("reset {git_ref}\nfrom {oid}\n\n"));
        }
    }
    stream.push_str("done\n");
    stream.into_bytes()
}

const fn commit_mark(index: usize) -> usize {
    index + 1
}

struct BlobStream {
    blobs: std::vec::IntoIter<Vec<u8>>,
    mark: usize,
    pending: VecDeque<Cursor<Vec<u8>>>,
}

impl Read for BlobStream {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        loop {
            if let Some(front) = self.pending.front_mut() {
                match front.read(buffer)? {
                    0 => self.pending.pop_front(),
                    read => return Ok(read),
                };
            } else if let Some(bytes) = self.blobs.next() {
                self.mark += 1;
                let header = format!("blob\nmark :{}\ndata {}\n", self.mark, bytes.len());
                self.pending
                    .extend([header.into_bytes(), bytes, b"\n".to_vec()].map(Cursor::new));
                if self.blobs.len() == 0 {
                    self.pending.push_back(Cursor::new(b"done\n".to_vec()));
                }
            } else {
                return Ok(0);
            }
        }
    }
}

const IMPORT_SHARD_BYTES: usize = 8 * 1024 * 1024;
const MAX_IMPORT_SHARDS: usize = 4;

pub(super) fn import_blobs(
    repo: &Path,
    blobs: Blobs,
    timeout: Duration,
) -> Result<BTreeMap<ObjectId, String>, ApiError> {
    let total = blobs.values().map(Vec::len).sum::<usize>();
    let shard_bytes = (total / MAX_IMPORT_SHARDS).max(IMPORT_SHARD_BYTES);
    let mut shards = Vec::<(Vec<ObjectId>, Vec<Vec<u8>>)>::new();
    let mut filled = shard_bytes;
    for (id, bytes) in blobs {
        if filled >= shard_bytes {
            shards.push(Default::default());
            filled = 0;
        }
        filled += bytes.len();
        if let Some((ids, contents)) = shards.last_mut() {
            ids.push(id);
            contents.push(bytes);
        }
    }
    let import_shard = |(ids, contents): (Vec<ObjectId>, Vec<Vec<u8>>)| {
        let stream = BlobStream {
            blobs: contents.into_iter(),
            mark: 0,
            pending: VecDeque::new(),
        };
        let oids = import(repo, stream, timeout)?;
        ids.into_iter()
            .enumerate()
            .map(|(index, id)| {
                let oid = oids.get(&(index + 1)).cloned();
                oid.map(|oid| (id, oid))
                    .ok_or_else(|| ApiError::internal_message("git fast-import lost a blob"))
            })
            .collect::<Result<Vec<_>, _>>()
    };
    let span = tracing::Span::current();
    let imported = std::thread::scope(|scope| {
        let running = shards
            .into_iter()
            .map(|shard| scope.spawn(|| span.in_scope(|| import_shard(shard))))
            .collect::<Vec<_>>();
        running
            .into_iter()
            .map(|shard| {
                shard
                    .join()
                    .map_err(|_| ApiError::internal_message("a git blob import panicked"))?
            })
            .collect::<Result<Vec<_>, _>>()
    })?;
    Ok(imported.into_iter().flatten().collect())
}

pub(super) type GitOid = [u8; 20];

pub(super) fn object_oid(kind: &str, body: &[u8]) -> GitOid {
    let header = format!("{kind} {}\0", body.len());
    Sha1::new_with_prefix(header)
        .chain_update(body)
        .finalize()
        .into()
}

fn loose_object(kind: &str, body: &[u8]) -> Vec<u8> {
    let mut object = format!("{kind} {}\0", body.len()).into_bytes();
    object.extend_from_slice(body);
    object
}

pub(super) fn write_object(repo: &Path, kind: &str, body: &[u8]) -> Result<String, ApiError> {
    let object = loose_object(kind, body);
    let oid = hex::encode(Sha1::digest(&object));
    let dir = repo.join("objects").join(&oid[..2]);
    let path = dir.join(&oid[2..]);
    if !path.exists() {
        std::fs::create_dir_all(&dir).map_err(ApiError::internal)?;
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&object).map_err(ApiError::internal)?;
        let compressed = encoder.finish().map_err(ApiError::internal)?;
        std::fs::write(&path, compressed).map_err(ApiError::internal)?;
    }
    Ok(oid)
}

fn write_anchors<'a>(
    repo: &Path,
    anchors: impl IntoIterator<Item = (&'a Anchor, bool)>,
) -> Result<(), ApiError> {
    let mut shallow = String::new();
    for (anchor, root) in anchors {
        if write_object(repo, "commit", anchor.object.as_bytes())? != anchor.oid {
            return Err(ApiError::internal_message(
                "a published Git commit no longer matches its record",
            ));
        }
        if root && anchor.has_parent() {
            shallow.push_str(&format!("{}\n", anchor.oid));
        }
    }
    if !shallow.is_empty() {
        std::fs::write(repo.join("shallow"), shallow).map_err(ApiError::internal)?;
    }
    Ok(())
}

pub(super) fn write_commits<'a>(
    repo: &Path,
    commits: impl IntoIterator<Item = &'a Anchor>,
) -> Result<(), ApiError> {
    write_anchors(repo, commits.into_iter().map(|commit| (commit, false)))
}

pub(super) fn write_refs<'a>(
    repo: &Path,
    refs: impl IntoIterator<Item = (&'a String, &'a Anchor)>,
) -> Result<(), ApiError> {
    for (git_ref, tip) in refs {
        let path = repo.join(git_ref);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(ApiError::internal)?;
        }
        std::fs::write(path, format!("{}\n", tip.oid)).map_err(ApiError::internal)?;
    }
    Ok(())
}

pub(super) fn advertise(
    repo: &Path,
    chain: Vec<Anchor>,
    tips: Vec<(String, Anchor)>,
    timeout: Duration,
) -> Result<(), ApiError> {
    init_bare(repo, timeout)?;
    let root = chain.len().saturating_sub(1);
    write_anchors(
        repo,
        chain
            .iter()
            .enumerate()
            .map(|(index, anchor)| (anchor, index == root))
            .chain(tips.iter().map(|(_, tip)| (tip, false))),
    )?;
    write_refs(repo, tips.iter().map(|(git_ref, tip)| (git_ref, tip)))?;
    let tip = chain.first().map(|anchor| format!("{}\n", anchor.oid));
    let main = repo.join("refs").join("heads").join("main");
    std::fs::write(main, tip.unwrap_or_default()).map_err(ApiError::internal)
}

fn import(
    repo: &Path,
    stream: impl Read + Send + 'static,
    timeout: Duration,
) -> Result<BTreeMap<usize, String>, ApiError> {
    let marks_file = tempfile::NamedTempFile::new_in(repo).map_err(ApiError::internal)?;
    let mut command = Command::new("git");
    command
        .arg("--git-dir")
        .arg(repo)
        .args(["-c", "fastimport.unpackLimit=0"])
        .args(["fast-import", "--quiet", "--done"])
        .arg(format!("--export-marks={}", marks_file.path().display()));
    let span = prepare_git_subprocess(&mut command)?;
    let output = {
        let _entered = span.enter();
        run_with_stdin_reader(
            &mut command,
            stream,
            ProcessLimits::new(timeout).with_max_memory_bytes(MAX_GIT_MEMORY_BYTES),
            "git fast-import",
        )
        .map_err(|error| ApiError::infrastructure_unavailable(error.to_string()))?
    };
    record_git_exit(&span, output.status);
    if !output.status.success() {
        return Err(ApiError::infrastructure_unavailable(
            truncated_git_stderr(&output.stderr).trim(),
        ));
    }
    let malformed = || ApiError::internal_message("git fast-import wrote malformed marks");
    std::fs::read_to_string(marks_file.path())
        .map_err(ApiError::internal)?
        .lines()
        .map(|line| {
            let (mark, oid) = line
                .strip_prefix(':')
                .and_then(|line| line.split_once(' '))
                .ok_or_else(malformed)?;
            let mark = mark.parse::<usize>().map_err(|_| malformed())?;
            Ok((mark, oid.to_string()))
        })
        .collect()
}

fn existing_commits(repo: &Path, plan: &Plan) -> Result<BTreeMap<usize, String>, ApiError> {
    let existing = plan
        .commits
        .iter()
        .enumerate()
        .filter_map(|(index, commit)| match &commit.content {
            Content::Existing(anchor, _) => Some((index, anchor, commit.parent.is_none())),
            Content::Full(_) | Content::Edits(_) => None,
        })
        .collect::<Vec<_>>();
    write_anchors(
        repo,
        existing.iter().map(|(_, anchor, root)| (*anchor, *root)),
    )?;
    Ok(existing
        .into_iter()
        .map(|(index, anchor, _)| (index, anchor.oid.clone()))
        .collect())
}

pub(super) fn commit_anchor(commit: &Planned, parent: &str, tree: &str) -> Anchor {
    let object = commit_text(commit).object(parent, tree);
    let oid = hex::encode(object_oid("commit", object.as_bytes()));
    Anchor { oid, object }
}

fn trees_of(
    repo: &Path,
    revs: &[&String],
    timeout: Duration,
) -> Result<BTreeMap<String, String>, ApiError> {
    if revs.is_empty() {
        return Ok(BTreeMap::new());
    }
    let input = revs
        .iter()
        .map(|rev| format!("{rev}^{{tree}}\n"))
        .collect::<String>();
    let output = git_command_output_with_timeout(
        Command::new("git")
            .arg("--git-dir")
            .arg(repo)
            .args(["cat-file", "--batch-check=%(objectname)"]),
        Some(input.into_bytes()),
        timeout,
    )?;
    let text = String::from_utf8_lossy(&output);
    let trees = text.lines().map(str::trim).collect::<Vec<_>>();
    if trees.len() != revs.len() || trees.iter().any(|tree| tree.len() != 40) {
        return Err(ApiError::internal_message(
            "git cat-file could not read exported commit trees",
        ));
    }
    Ok(revs
        .iter()
        .zip(trees)
        .map(|(rev, tree)| ((*rev).clone(), tree.to_string()))
        .collect())
}

fn invalid_anchors(
    plan: &Plan,
    scratch: &BTreeMap<usize, String>,
    trees: &BTreeMap<String, String>,
) -> Vec<InvalidAnchor> {
    plan.commits
        .iter()
        .enumerate()
        .filter_map(|(index, commit)| {
            let Content::Existing(anchor, rebuilt) = &commit.content else {
                return None;
            };
            let built = rebuilt
                .as_ref()
                .and(scratch.get(&commit_mark(index)))
                .and_then(|built| trees.get(built));
            (built.map(String::as_str) != anchor.tree())
                .then(|| (commit.git_ref.clone(), anchor.oid.clone()))
        })
        .collect()
}

pub(super) fn materialize(
    repo: &Path,
    plan: &Plan,
    blobs: &BTreeMap<ObjectId, String>,
    timeout: Duration,
) -> Result<(Vec<String>, Vec<InvalidAnchor>), ApiError> {
    let mut known = existing_commits(repo, plan)?;
    let mut invalid = Vec::new();
    if !known.is_empty() {
        let stream = commit_stream(plan, blobs, &known, true);
        let scratch = import(repo, Cursor::new(stream), timeout)?;
        let commits = scratch.values().collect::<Vec<_>>();
        let trees = trees_of(repo, &commits, timeout)?;
        invalid = invalid_anchors(plan, &scratch, &trees);
        let scratch_refs = (0..plan.commits.len())
            .filter(|index| scratch.contains_key(&commit_mark(*index)))
            .map(|index| format!("delete refs/scope/bridges/{index}\n"))
            .collect::<String>();
        git_command_output_with_timeout(
            Command::new("git")
                .arg("--git-dir")
                .arg(repo)
                .args(["update-ref", "--stdin"]),
            Some(scratch_refs.into_bytes()),
            timeout,
        )?;
        let bridged = plan
            .commits
            .iter()
            .enumerate()
            .filter_map(|(index, commit)| {
                let parent = known.get(&commit.parent?)?;
                (!known.contains_key(&index)).then(|| (index, parent.clone()))
            })
            .collect::<Vec<_>>();
        for (index, parent) in bridged {
            let rebuilt = plan.rebuilds(plan.commits[index].parent);
            if !rebuilt && !matches!(plan.commits[index].content, Content::Full(_)) {
                return Err(ApiError::internal_message(
                    "a bridged commit lacks its full tree",
                ));
            }
            let tree = scratch
                .get(&commit_mark(index))
                .and_then(|scratch| trees.get(scratch))
                .ok_or_else(|| {
                    ApiError::internal_message("git fast-import lost a bridged commit")
                })?;
            let bridged = commit_anchor(&plan.commits[index], &parent, tree);
            known.insert(
                index,
                write_object(repo, "commit", bridged.object.as_bytes())?,
            );
        }
    }
    let stream = commit_stream(plan, blobs, &known, false);
    let marks_out = import(repo, Cursor::new(stream), timeout)?;
    let oids = (0..plan.commits.len())
        .map(|index| {
            known
                .get(&index)
                .or_else(|| marks_out.get(&commit_mark(index)))
                .cloned()
                .ok_or_else(|| {
                    ApiError::internal_message("git fast-import lost an exported commit")
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((oids, invalid))
}

pub(super) fn tree_onto(
    repo: &Path,
    parent_oid: String,
    (edits, blobs): (Vec<Edit>, &BTreeMap<ObjectId, String>),
    timeout: Duration,
) -> Result<String, ApiError> {
    let parent = Anchor {
        oid: parent_oid.clone(),
        object: String::new(),
    };
    let scratch = existing_commit("refs/scope/pushed", &parent, None);
    let mut plan = Plan::default();
    let parent = plan.push(scratch);
    let scratch = existing_commit("refs/scope/pushed", &Anchor::default(), None);
    let index = plan.push(Planned {
        parent: Some(parent),
        content: Content::Edits(edits),
        ..scratch
    });
    let known = BTreeMap::from([(parent, parent_oid)]);
    let stream = commit_stream(&plan, blobs, &known, false);
    let commits = import(repo, Cursor::new(stream), timeout)?;
    commits
        .get(&commit_mark(index))
        .map(|commit| trees_of(repo, &[commit], timeout))
        .transpose()?
        .and_then(|trees| trees.into_values().next())
        .ok_or_else(|| ApiError::internal_message("git fast-import lost a pushed tree"))
}

pub(super) fn parse_commit_batch(output: &[u8], count: usize) -> Result<Vec<String>, ApiError> {
    let malformed = || ApiError::internal_message("git cat-file returned malformed output");
    let mut objects = Vec::with_capacity(count);
    let mut rest = output;
    for _ in 0..count {
        let newline = rest
            .iter()
            .position(|byte| *byte == b'\n')
            .ok_or_else(malformed)?;
        let header = std::str::from_utf8(&rest[..newline]).map_err(|_| malformed())?;
        let size = match header.split(' ').collect::<Vec<_>>().as_slice() {
            [_, "commit", size] => size.parse::<usize>().map_err(|_| malformed())?,
            _ => return Err(malformed()),
        };
        let body = rest
            .get(newline + 1..newline + 1 + size)
            .ok_or_else(malformed)?;
        objects.push(String::from_utf8(body.to_vec()).map_err(|_| malformed())?);
        rest = rest.get(newline + 2 + size..).unwrap_or_default();
    }
    Ok(objects)
}
