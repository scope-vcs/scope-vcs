use super::{BARE_REPO, Blobs, Content, Plan, Planned};
use crate::{
    error::ApiError,
    git::command::{
        git_command_output_with_timeout, git_stdout_text, prepare_git_subprocess, record_git_exit,
        truncated_git_stderr,
    },
};
use scope_domain::policy::ScopePath;
use scope_git_process::{ProcessLimits, run_with_stdin_reader};
use scope_vcs::{ObjectId, ZoneEntry};
use std::{
    collections::{BTreeMap, VecDeque, btree_map},
    io::{Cursor, Read},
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

pub(super) fn git_identity(author_id: &str) -> String {
    let name = author_id
        .chars()
        .filter(|character| !matches!(character, '<' | '>') && !character.is_control())
        .collect::<String>();
    let name = name.trim();
    let name = if name.is_empty() { "scope" } else { name };
    let email = name.to_ascii_lowercase().replace(char::is_whitespace, "-");
    format!("{name} <{email}@scope.invalid>")
}

fn commit_text(commit: &Planned) -> (String, i64, String) {
    let mut message = commit.message.clone();
    if !message.ends_with('\n') {
        message.push('\n');
    }
    (git_identity(&commit.author), commit.time.max(0), message)
}

fn commit_stream(
    plan: &Plan,
    marks: &BTreeMap<ObjectId, usize>,
    known: &BTreeMap<usize, String>,
    bridges: bool,
) -> Vec<u8> {
    let commit_mark = |index: usize| marks.len() + 1 + index;
    let mut stream = String::with_capacity(plan.commits.len() * 256);
    for (index, commit) in plan.commits.iter().enumerate() {
        let known_parent = commit.parent.and_then(|parent| known.get(&parent));
        if known.contains_key(&index) || (bridges && known_parent.is_none()) {
            continue;
        }
        let git_ref = if bridges {
            format!("refs/scope/bridges/{index}")
        } else {
            commit.git_ref.clone()
        };
        let (identity, time, message) = commit_text(commit);
        stream.push_str(&format!(
            "commit {git_ref}\nmark :{}\nauthor {identity} {time} +0000\ncommitter {identity} {time} +0000\ndata {}\n{message}",
            commit_mark(index),
            message.len(),
        ));
        match (bridges, known_parent, commit.parent) {
            (true, ..) | (false, _, None) => {}
            (false, Some(oid), _) => stream.push_str(&format!("from {oid}\n")),
            (false, None, Some(parent)) => {
                stream.push_str(&format!("from :{}\n", commit_mark(parent)));
            }
        }
        let mut modify = |path: &ScopePath, entry: Option<&ZoneEntry>| match entry {
            Some(entry) => {
                let mark = marks.get(&entry.object_id).copied().unwrap_or_default();
                let mode = entry.mode.bits();
                stream.push_str(&format!("M {mode:o} :{mark} {}\n", quote_path(path)));
            }
            None => stream.push_str(&format!("D {}\n", quote_path(path))),
        };
        match &commit.content {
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
            Content::Existing(_) => {}
        }
        stream.push('\n');
    }
    stream.push_str("done\n");
    stream.into_bytes()
}

pub(super) struct FastImport {
    blobs: btree_map::IntoIter<ObjectId, Vec<u8>>,
    mark: usize,
    pending: VecDeque<Cursor<Vec<u8>>>,
    commits: Option<Vec<u8>>,
}

impl FastImport {
    fn new(commits: Vec<u8>, blobs: Blobs) -> Self {
        Self {
            commits: Some(commits),
            blobs: blobs.into_iter(),
            mark: 0,
            pending: VecDeque::new(),
        }
    }
}

impl Read for FastImport {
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
            } else if let Some((_, bytes)) = self.blobs.next() {
                self.mark += 1;
                let header = format!("blob\nmark :{}\ndata {}\n", self.mark, bytes.len());
                self.pending
                    .extend([header.into_bytes(), bytes, b"\n".to_vec()].map(Cursor::new));
            } else if let Some(commits) = self.commits.take() {
                self.pending.push_back(Cursor::new(commits));
            } else {
                return Ok(0);
            }
        }
    }
}

fn write_commit(repo: &Path, object: &str, timeout: Duration) -> Result<String, ApiError> {
    let output = git_command_output_with_timeout(
        Command::new("git").arg("--git-dir").arg(repo).args([
            "hash-object",
            "-t",
            "commit",
            "-w",
            "--stdin",
        ]),
        Some(object.as_bytes().to_vec()),
        timeout,
    )?;
    Ok(String::from_utf8_lossy(&output).trim().to_string())
}

fn import(
    root: &Path,
    stream: FastImport,
    continues: bool,
    timeout: Duration,
) -> Result<BTreeMap<usize, String>, ApiError> {
    let repo = root.join(BARE_REPO);
    let marks_file = root.join("marks");
    let mut command = Command::new("git");
    command
        .arg("--git-dir")
        .arg(&repo)
        .args(["fast-import", "--quiet", "--done"])
        .arg(format!("--export-marks={}", marks_file.display()));
    if continues {
        command.arg(format!("--import-marks-if-exists={}", marks_file.display()));
    }
    let span = prepare_git_subprocess(&mut command)?;
    let output = {
        let _entered = span.enter();
        run_with_stdin_reader(
            &mut command,
            stream,
            ProcessLimits::new(timeout),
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
    let marks = match std::fs::read_to_string(&marks_file) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        read => read.map_err(ApiError::internal)?,
    };
    marks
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

fn existing_commits(
    repo: &Path,
    plan: &Plan,
    timeout: Duration,
) -> Result<BTreeMap<usize, String>, ApiError> {
    let mut known = BTreeMap::new();
    for (index, commit) in plan.commits.iter().enumerate() {
        if let Content::Existing(anchor) = &commit.content {
            if write_commit(repo, &anchor.object, timeout)? != anchor.oid {
                return Err(ApiError::internal_message(
                    "a published Git commit no longer matches its record",
                ));
            }
            known.insert(index, anchor.oid.clone());
        }
    }
    if !known.is_empty() {
        let shallow = known
            .values()
            .map(|oid| format!("{oid}\n"))
            .collect::<String>();
        std::fs::write(repo.join("shallow"), shallow).map_err(ApiError::internal)?;
    }
    Ok(known)
}

fn bridge(
    repo: &Path,
    plan: &Plan,
    (index, parent): (usize, &str),
    scratch: &str,
    timeout: Duration,
) -> Result<String, ApiError> {
    let tree = git_stdout_text(
        repo,
        &["rev-parse", &format!("{scratch}^{{tree}}")],
        "reading a bridged commit tree",
    )?;
    let (identity, time, message) = commit_text(&plan.commits[index]);
    let object = format!(
        "tree {}\nparent {parent}\nauthor {identity} {time} +0000\ncommitter {identity} {time} +0000\n\n{message}",
        tree.trim()
    );
    write_commit(repo, &object, timeout)
}

pub(super) fn materialize(
    root: &Path,
    plan: &Plan,
    blobs: Blobs,
    timeout: Duration,
) -> Result<Vec<String>, ApiError> {
    let repo = root.join(BARE_REPO);
    git_command_output_with_timeout(
        Command::new("git")
            .args(["init", "--bare", "--quiet", "--initial-branch=main"])
            .arg(&repo),
        None,
        timeout,
    )?;
    let marks = blobs
        .keys()
        .enumerate()
        .map(|(index, id)| (*id, index + 1))
        .collect::<BTreeMap<_, _>>();
    let commit_mark = |index: usize| marks.len() + 1 + index;
    let mut known = existing_commits(&repo, plan, timeout)?;
    let mut blobs = Some(blobs);
    if !known.is_empty() {
        let stream = commit_stream(plan, &marks, &known, true);
        let scratch = import(
            root,
            FastImport::new(stream, blobs.take().unwrap_or_default()),
            false,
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
            if !matches!(plan.commits[index].content, Content::Full(_)) {
                return Err(ApiError::internal_message(
                    "a bridged commit lacks its full tree",
                ));
            }
            let scratch = scratch.get(&commit_mark(index)).ok_or_else(|| {
                ApiError::internal_message("git fast-import lost a bridged commit")
            })?;
            known.insert(
                index,
                bridge(&repo, plan, (index, &parent), scratch, timeout)?,
            );
        }
    }
    let stream = commit_stream(plan, &marks, &known, false);
    let continues = blobs.is_none();
    let marks_out = import(
        root,
        FastImport::new(stream, blobs.unwrap_or_default()),
        continues,
        timeout,
    )?;
    (0..plan.commits.len())
        .map(|index| {
            known
                .get(&index)
                .or_else(|| marks_out.get(&commit_mark(index)))
                .cloned()
                .ok_or_else(|| {
                    ApiError::internal_message("git fast-import lost an exported commit")
                })
        })
        .collect()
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
