use super::{BARE_REPO, Blobs, Content, Plan};
use crate::{
    error::ApiError,
    git::command::{
        git_command_output_with_timeout, prepare_git_subprocess, record_git_exit,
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

fn commit_stream(plan: &Plan, marks: &BTreeMap<ObjectId, usize>) -> Vec<u8> {
    let commit_mark = |index: usize| marks.len() + 1 + index;
    let mut stream = String::with_capacity(plan.commits.len() * 256);
    for (index, commit) in plan.commits.iter().enumerate() {
        let identity = git_identity(&commit.author);
        let time = commit.time.max(0);
        let mut message = commit.message.clone();
        if !message.ends_with('\n') {
            message.push('\n');
        }
        stream.push_str(&format!(
            "commit {}\nmark :{}\nauthor {identity} {time} +0000\ncommitter {identity} {time} +0000\ndata {}\n{message}",
            commit.git_ref,
            commit_mark(index),
            message.len(),
        ));
        if let Some(parent) = commit.parent {
            stream.push_str(&format!("from :{}\n", commit_mark(parent)));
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
    pub(super) fn new(plan: &Plan, blobs: Blobs) -> Self {
        let marks = blobs
            .keys()
            .enumerate()
            .map(|(index, id)| (*id, index + 1))
            .collect();
        Self {
            commits: Some(commit_stream(plan, &marks)),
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

pub(super) fn materialize(
    root: &Path,
    stream: FastImport,
    timeout: Duration,
) -> Result<BTreeMap<usize, String>, ApiError> {
    let repo = root.join(BARE_REPO);
    git_command_output_with_timeout(
        Command::new("git")
            .args(["init", "--bare", "--quiet", "--initial-branch=main"])
            .arg(&repo),
        None,
        timeout,
    )?;
    let marks_file = root.join("marks");
    let mut command = Command::new("git");
    command
        .arg("--git-dir")
        .arg(&repo)
        .args(["fast-import", "--quiet", "--done"])
        .arg(format!("--export-marks={}", marks_file.display()));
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
