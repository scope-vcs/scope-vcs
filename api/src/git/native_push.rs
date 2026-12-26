use crate::{
    error::{ApiError, ErrorKind},
    git::{
        command::{git_process_output, git_stdout_text, truncated_git_stderr},
        upload::{pkt_line, pkt_line_length},
    },
    vcs::{
        MAX_UPLOAD_BYTES,
        git_bridge::{GitPushChange, MAX_MESSAGE_BYTES, MAX_OPS},
    },
};
use axum::body::{Body, BodyDataStream, Bytes};
use futures_util::{StreamExt, stream};
use scope_domain::{git_commit::pushed_message, policy::ScopePath};
use scope_git_process::ProcessLimits;
use scope_vcs::{DeltaOp, FileMode, UploadedObject, blob_id};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    process::{Command, Output},
    time::Duration,
};
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _, AsyncWriteExt as _};

const MAX_PUSH_BLOB_BYTES: usize = MAX_UPLOAD_BYTES as usize;
const MAX_DIFF_BYTES: usize = 64 * 1024 * 1024;
const MAX_OID_BYTES: usize = 1024;
const MAX_PUSH_HAVES: usize = 1024;
const REPLAY_CHUNK_BYTES: usize = 64 * 1024;
const MISSING_OBJECTS: &str = "missing necessary objects";
pub(super) const ZERO_OID: &str = "0000000000000000000000000000000000000000";
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RefUpdate {
    pub(super) old: Option<String>,
    pub(super) new: Option<String>,
    pub(super) refname: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ClientReport {
    pub(super) report_status: bool,
    pub(super) side_band_bytes: Option<usize>,
}

pub(super) struct PushCommands {
    pub(super) updates: Vec<RefUpdate>,
    pub(super) haves: Vec<String>,
    pub(super) client: ClientReport,
    pub(super) body: Body,
    consumed: u64,
    rewritten: u64,
}

pub(super) struct SavedPush(std::fs::File);

impl SavedPush {
    pub(super) fn of(body: Body, folder: &Path) -> Result<(Self, Body), ApiError> {
        let file = tempfile::tempfile_in(folder).map_err(ApiError::internal)?;
        let copy = tokio::fs::File::from_std(file.try_clone().map_err(ApiError::internal)?);
        let source = (body.into_data_stream(), copy);
        let saving = stream::try_unfold(source, |(mut chunks, mut copy)| async move {
            let Some(chunk) = chunks.next().await.transpose()? else {
                copy.flush().await.map_err(axum::Error::new)?;
                return Ok::<_, axum::Error>(None);
            };
            copy.write_all(&chunk).await.map_err(axum::Error::new)?;
            Ok(Some((chunk, (chunks, copy))))
        });
        Ok((Self(file), Body::from_stream(saving)))
    }

    pub(super) async fn replay(self) -> Result<Body, ApiError> {
        let mut saved = tokio::fs::File::from_std(self.0);
        saved.rewind().await.map_err(ApiError::internal)?;
        let chunks = stream::try_unfold(saved, |mut saved| async move {
            let mut chunk = vec![0; REPLAY_CHUNK_BYTES];
            let read = saved.read(&mut chunk).await?;
            chunk.truncate(read);
            Ok::<_, std::io::Error>((read > 0).then(|| (Bytes::from(chunk), saved)))
        });
        Ok(Body::from_stream(chunks))
    }
}

impl PushCommands {
    pub(super) fn content_length(&self, original: Option<u64>) -> Option<u64> {
        original?
            .checked_sub(self.consumed)?
            .checked_add(self.rewritten)
    }

    pub(super) fn only_creates(&self, refname: &str) -> bool {
        matches!(
            self.updates.as_slice(),
            [update] if update.old.is_none() && update.refname == refname
        )
    }
}

fn is_oid(raw: &[u8]) -> bool {
    raw.len() == 40
        && raw
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn oid(raw: &str) -> Option<String> {
    (raw != ZERO_OID).then(|| raw.to_string())
}

fn rewrite_capabilities(capabilities: &str) -> (String, ClientReport) {
    let mut client = ClientReport::default();
    let mut kept = vec!["report-status".to_string()];
    for capability in capabilities.split(' ').filter(|value| !value.is_empty()) {
        match capability {
            "report-status" | "report-status-v2" => client.report_status = true,
            "side-band-64k" => client.side_band_bytes = Some(65_515),
            "side-band" => {
                client.side_band_bytes = client.side_band_bytes.or(Some(995));
            }
            other => kept.push(other.to_string()),
        }
    }
    (kept.join(" "), client)
}

struct ParsedCommands {
    updates: Vec<RefUpdate>,
    shallow: BTreeSet<String>,
    client: ClientReport,
    rewritten: Vec<u8>,
    consumed: usize,
}

fn parse_commands(buffer: &[u8]) -> Result<Option<ParsedCommands>, ApiError> {
    let invalid = || ApiError::bad_request("invalid Git receive-pack command");
    let mut updates = Vec::new();
    let mut shallow = BTreeSet::new();
    let mut client = None;
    let mut rewritten = Vec::new();
    let mut offset = 0;
    loop {
        let Some(header) = buffer.get(offset..offset + 4) else {
            return Ok(None);
        };
        let length = pkt_line_length(header).ok_or_else(invalid)?;
        if length == 0 {
            rewritten.extend_from_slice(b"0000");
            let client = match client {
                Some(client) => client,
                None if updates.is_empty() => ClientReport::default(),
                None => return Err(invalid()),
            };
            return Ok(Some(ParsedCommands {
                updates,
                shallow,
                client,
                rewritten,
                consumed: offset + 4,
            }));
        }
        let payload = match buffer.get(offset + 4..offset + length) {
            Some(payload) if length > 4 => payload,
            Some(_) => return Err(invalid()),
            None => return Ok(None),
        };
        offset += length;
        let line = payload.strip_suffix(b"\n").unwrap_or(payload);
        if let Some(raw_oid) = line.strip_prefix(b"shallow ") {
            let trimmed = raw_oid.trim_ascii();
            if !is_oid(trimmed) {
                return Err(invalid());
            }
            if shallow.len() < MAX_PUSH_HAVES {
                shallow.insert(String::from_utf8_lossy(trimmed).into_owned());
            }
            rewritten.extend(pkt_line(payload));
            continue;
        }
        let (command, capabilities) = match line.iter().position(|byte| *byte == 0) {
            Some(nul) => (&line[..nul], Some(&line[nul + 1..])),
            None => (line, None),
        };
        let command = std::str::from_utf8(command).map_err(|_| invalid())?;
        let mut fields = command.splitn(3, ' ');
        let (Some(old), Some(new), Some(refname)) = (fields.next(), fields.next(), fields.next())
        else {
            return Err(invalid());
        };
        if !is_oid(old.as_bytes()) || !is_oid(new.as_bytes()) {
            return Err(invalid());
        }
        updates.push(RefUpdate {
            old: oid(old),
            new: oid(new),
            refname: refname.to_string(),
        });
        let mut line = command.as_bytes().to_vec();
        if client.is_none() {
            let capabilities =
                std::str::from_utf8(capabilities.unwrap_or_default()).map_err(|_| invalid())?;
            let (capabilities, report) = rewrite_capabilities(capabilities);
            client = Some(report);
            line.push(0);
            line.extend(capabilities.bytes());
        }
        line.push(b'\n');
        rewritten.extend(pkt_line(&line));
    }
}

const MAX_COMMAND_BYTES: usize = 1024 * 1024;

fn replay(prefix: Vec<u8>, rest: BodyDataStream) -> Body {
    let prefix = Bytes::from(prefix);
    Body::from_stream(stream::once(async move { Ok::<_, axum::Error>(prefix) }).chain(rest))
}

async fn read_command_prefix<T>(
    body: Body,
    deadline: Duration,
    parse: impl Fn(&[u8]) -> Result<Option<T>, ApiError>,
) -> Result<(T, Vec<u8>, BodyDataStream), ApiError> {
    let deadline = tokio::time::Instant::now() + deadline;
    let mut chunks = body.into_data_stream();
    let mut buffered = Vec::new();
    loop {
        if let Some(parsed) = parse(&buffered)? {
            return Ok((parsed, buffered, chunks));
        }
        if buffered.len() > MAX_COMMAND_BYTES {
            return Err(ApiError::payload_too_large(
                "git receive-pack commands are too large",
            ));
        }
        let Ok(chunk) = tokio::time::timeout_at(deadline, chunks.next()).await else {
            return Err(ApiError::infrastructure_unavailable(
                "git request upload timed out",
            ));
        };
        match chunk {
            Some(Ok(chunk)) => buffered.extend_from_slice(&chunk),
            Some(Err(error)) => {
                return Err(ApiError::bad_request(format!(
                    "invalid Git receive-pack body: {error}"
                )));
            }
            None => {
                return Err(ApiError::bad_request(
                    "git receive-pack body ended before its commands",
                ));
            }
        }
    }
}

pub(super) async fn read_push_commands(
    body: Body,
    deadline: Duration,
) -> Result<PushCommands, ApiError> {
    let (parsed, buffered, rest) = read_command_prefix(body, deadline, parse_commands).await?;
    let ParsedCommands {
        updates,
        shallow,
        client,
        mut rewritten,
        consumed,
    } = parsed;
    let olds = updates.iter().filter_map(|update| update.old.clone());
    let haves = shallow
        .into_iter()
        .chain(olds)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .take(MAX_PUSH_HAVES)
        .collect();
    let lengths = (consumed as u64, rewritten.len() as u64);
    rewritten.extend_from_slice(&buffered[consumed..]);
    Ok(PushCommands {
        updates,
        haves,
        client,
        body: replay(rewritten, rest),
        consumed: lengths.0,
        rewritten: lengths.1,
    })
}

pub(super) struct GitReport {
    pub(super) unpack: String,
    pub(super) refs: BTreeMap<String, Result<(), String>>,
}

impl GitReport {
    pub(super) fn abandoned() -> Self {
        Self {
            unpack: "Git could not read the upload".to_string(),
            refs: BTreeMap::new(),
        }
    }

    pub(super) fn lacks_objects(&self) -> bool {
        let missing = |status: &Result<(), String>| matches!(status, Err(reason) if reason == MISSING_OBJECTS);
        self.unpack != "ok" || self.refs.values().any(missing)
    }
}

pub(super) fn parse_report(body: &[u8]) -> Option<GitReport> {
    let mut report = GitReport {
        unpack: String::new(),
        refs: BTreeMap::new(),
    };
    let mut offset = 0;
    while let Some(header) = body.get(offset..offset + 4) {
        let length = pkt_line_length(header)?;
        if length == 0 {
            return (!report.unpack.is_empty()).then_some(report);
        }
        let line = std::str::from_utf8(body.get(offset + 4..offset + length)?).ok()?;
        offset += length;
        let line = line.trim_end_matches('\n');
        if let Some(unpack) = line.strip_prefix("unpack ") {
            report.unpack = unpack.to_string();
        } else if let Some(refname) = line.strip_prefix("ok ") {
            report.refs.insert(refname.to_string(), Ok(()));
        } else if let Some(rest) = line.strip_prefix("ng ") {
            let (refname, reason) = rest.split_once(' ').unwrap_or((rest, "rejected"));
            report
                .refs
                .insert(refname.to_string(), Err(reason.to_string()));
        }
    }
    None
}

pub(super) fn report_body(
    client: ClientReport,
    unpack: &str,
    refs: &[(String, Result<(), String>)],
) -> Vec<u8> {
    if !client.report_status {
        return Vec::new();
    }
    let mut report = pkt_line(format!("unpack {unpack}\n").as_bytes());
    for (refname, status) in refs {
        let line = match status {
            Ok(()) => format!("ok {refname}\n"),
            Err(reason) => format!("ng {refname} {}\n", reason.replace(['\n', '\r'], " ")),
        };
        report.extend(pkt_line(line.as_bytes()));
    }
    report.extend_from_slice(b"0000");
    let Some(max) = client.side_band_bytes else {
        return report;
    };
    let mut banded = Vec::with_capacity(report.len() + 16);
    for chunk in report.chunks(max) {
        let mut packet = Vec::with_capacity(chunk.len() + 1);
        packet.push(1);
        packet.extend_from_slice(chunk);
        banded.extend(pkt_line(&packet));
    }
    banded.extend_from_slice(b"0000");
    banded
}

fn git(repo: &Path) -> Command {
    let mut command = Command::new("git");
    command.arg("--git-dir").arg(repo);
    command
}

pub(super) fn bounded(
    repo: &Path,
    args: &[&str],
    (stdin, max_stdout): (Option<Vec<u8>>, usize),
    timeout: Duration,
) -> Result<Output, ApiError> {
    let limits = ProcessLimits::new(timeout).with_max_stdout_bytes(max_stdout);
    git_process_output(git(repo).args(args), stdin, limits)
}

pub(super) fn succeeded(output: Output) -> Result<Vec<u8>, ApiError> {
    if output.status.success() {
        return Ok(output.stdout);
    }
    Err(ApiError::infrastructure_unavailable(
        truncated_git_stderr(&output.stderr).trim(),
    ))
}

pub(super) fn text(output: Vec<u8>) -> Result<String, ApiError> {
    String::from_utf8(output).map_err(|_| ApiError::bad_request("Git output is not UTF-8"))
}

pub(super) fn ensure_commit(repo: &Path, oid: &str) -> Result<(), ApiError> {
    let kind = git_stdout_text(repo, &["cat-file", "-t", oid], "inspect a pushed object")?;
    if kind.trim() != "commit" {
        return Err(ApiError::bad_request(format!(
            "native Scope VCS only accepts commits on refs, not a {}",
            kind.trim()
        )));
    }
    Ok(())
}

pub(super) fn ensure_complete(repo: &Path, oid: &str, timeout: Duration) -> Result<(), ApiError> {
    let args = ["rev-list", "--objects", "--no-walk", "--quiet", oid];
    if bounded(repo, &args, (None, MAX_OID_BYTES), timeout)?
        .status
        .success()
    {
        return Ok(());
    }
    Err(ApiError::bad_request(MISSING_OBJECTS))
}

pub(super) fn merge_base(
    repo: &Path,
    left: &str,
    right: &str,
    timeout: Duration,
) -> Result<Option<String>, ApiError> {
    let output = bounded(
        repo,
        &["merge-base", left, right],
        (None, MAX_OID_BYTES),
        timeout,
    )?;
    if output.status.code() == Some(1) {
        return Ok(None);
    }
    let oid = text(succeeded(output)?)?;
    Ok(Some(oid.trim().to_string()).filter(|oid| !oid.is_empty()))
}

pub(super) fn keeps_tree(
    repo: &Path,
    old: &str,
    (base, new): (&str, &str),
    timeout: Duration,
) -> Result<bool, ApiError> {
    let tree = format!("{old}^{{tree}}");
    let args = ["rev-parse", "--verify", tree.as_str()];
    let old_tree = text(succeeded(bounded(
        repo,
        &args,
        (None, MAX_OID_BYTES),
        timeout,
    )?)?)?;
    let range = format!("{base}..{new}");
    let args = ["rev-list", "--format=%T", range.as_str()];
    let listed = text(succeeded(bounded(
        repo,
        &args,
        (None, MAX_DIFF_BYTES),
        timeout,
    )?)?)?;
    Ok(listed.lines().any(|line| line == old_tree.trim()))
}

fn file_mode(raw: &str, path: &ScopePath) -> Result<FileMode, ApiError> {
    match raw {
        "100644" => Ok(FileMode::Regular),
        "100755" => Ok(FileMode::Executable),
        "120000" => Ok(FileMode::Symlink),
        "160000" => Err(ApiError::bad_request(format!(
            "submodule {path} cannot be stored in native Scope VCS"
        ))),
        other => Err(ApiError::bad_request(format!(
            "{path} has Git mode {other}, which native Scope VCS cannot store"
        ))),
    }
}

fn read_blobs(
    repo: &Path,
    oids: &[String],
    timeout: Duration,
) -> Result<BTreeMap<String, Vec<u8>>, ApiError> {
    if oids.is_empty() {
        return Ok(BTreeMap::new());
    }
    if oids.len() > MAX_OPS {
        return Err(ApiError::payload_too_large(format!(
            "a Git push can change at most {MAX_OPS} files"
        )));
    }
    let input = oids
        .iter()
        .map(|oid| format!("{oid}\n"))
        .collect::<String>();
    let max_stdout = MAX_PUSH_BLOB_BYTES.saturating_add(oids.len() * 128);
    let output = succeeded(
        bounded(
            repo,
            &["cat-file", "--batch"],
            (Some(input.into_bytes()), max_stdout),
            timeout,
        )
        .map_err(|error| {
            if error.kind != ErrorKind::PayloadTooLarge {
                return error;
            }
            ApiError::payload_too_large(format!(
                "one change can add at most {} MiB of file contents",
                MAX_PUSH_BLOB_BYTES / (1024 * 1024)
            ))
        })?,
    )?;
    let malformed = || ApiError::internal_message("git cat-file returned malformed output");
    let mut blobs = BTreeMap::new();
    let mut rest = output.as_slice();
    for oid in oids {
        let newline = rest
            .iter()
            .position(|byte| *byte == b'\n')
            .ok_or_else(malformed)?;
        let header = std::str::from_utf8(&rest[..newline]).map_err(|_| malformed())?;
        let size = match header.split(' ').collect::<Vec<_>>().as_slice() {
            [_, "blob", size] => size.parse::<usize>().map_err(|_| malformed())?,
            _ => return Err(malformed()),
        };
        let content = rest
            .get(newline + 1..newline + 1 + size)
            .ok_or_else(malformed)?;
        blobs.insert(oid.clone(), content.to_vec());
        rest = rest.get(newline + 2 + size..).unwrap_or_default();
    }
    Ok(blobs)
}

pub(super) fn read_change(
    repo: &Path,
    old: Option<&str>,
    new: &str,
    timeout: Duration,
) -> Result<GitPushChange, ApiError> {
    let message = text(succeeded(bounded(
        repo,
        &["show", "-s", "--format=%B", new],
        (None, MAX_MESSAGE_BYTES + MAX_OID_BYTES),
        timeout,
    )?)?)?;
    let message = pushed_message(&message).to_string();
    read_files(repo, (old, new), message, timeout)
}

pub(super) fn read_files(
    repo: &Path,
    (old, new): (Option<&str>, &str),
    message: String,
    timeout: Duration,
) -> Result<GitPushChange, ApiError> {
    let old = old.unwrap_or(EMPTY_TREE);
    let raw = succeeded(bounded(
        repo,
        &["diff-tree", "-r", "-z", "--no-renames", old, new],
        (None, MAX_DIFF_BYTES),
        timeout,
    )?)?;
    let malformed = || ApiError::internal_message("git diff-tree returned malformed output");
    let mut fields = raw
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty());
    let mut deletes = Vec::new();
    let mut upserts = Vec::new();
    while let Some(meta) = fields.next() {
        let meta = std::str::from_utf8(meta).map_err(|_| malformed())?;
        let path = fields.next().ok_or_else(malformed)?;
        let path = std::str::from_utf8(path)
            .ok()
            .and_then(|path| ScopePath::parse(format!("/{path}")).ok())
            .ok_or_else(|| ApiError::bad_request("a pushed path is not a valid repository path"))?;
        let parts = meta.trim_start_matches(':').split(' ').collect::<Vec<_>>();
        let [_, new_mode, _, new_oid, status] = parts.as_slice() else {
            return Err(malformed());
        };
        if status.starts_with('D') {
            deletes.push(DeltaOp::Delete { path });
        } else {
            upserts.push((
                path.clone(),
                file_mode(new_mode, &path)?,
                new_oid.to_string(),
            ));
        }
    }
    let mut oids = upserts
        .iter()
        .map(|(_, _, oid)| oid.clone())
        .collect::<Vec<_>>();
    oids.sort_unstable();
    oids.dedup();
    let blobs = read_blobs(repo, &oids, timeout)?;
    let mut uploads = BTreeMap::new();
    let mut git_blobs = BTreeMap::new();
    let mut ops = deletes;
    for (path, mode, oid) in upserts {
        let bytes = blobs.get(&oid).ok_or_else(malformed)?;
        let object_id = blob_id(bytes);
        git_blobs.insert(object_id, oid);
        ops.push(DeltaOp::Upsert {
            path,
            mode,
            object_id,
            size_bytes: bytes.len() as u64,
        });
        uploads.entry(object_id).or_insert_with(|| bytes.clone());
    }
    Ok(GitPushChange {
        ops,
        uploads: uploads
            .into_iter()
            .map(|(object_id, bytes)| UploadedObject { object_id, bytes })
            .collect(),
        git_blobs,
        message,
    })
}

#[cfg(test)]
mod command_prefix_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn command_block(capabilities: &str) -> Vec<u8> {
        let mut line = format!("{ZERO_OID} {} refs/heads/main", "a".repeat(40)).into_bytes();
        line.push(0);
        line.extend(capabilities.bytes());
        line.push(b'\n');
        let mut block = pkt_line(&line);
        block.extend_from_slice(b"0000PACK");
        block
    }

    #[test]
    fn side_band_and_report_status_v2_are_stripped_for_git_but_remembered() {
        let body =
            command_block("report-status-v2 side-band-64k quiet object-format=sha1 agent=git/2");
        let ParsedCommands {
            updates,
            client,
            rewritten,
            consumed,
            ..
        } = parse_commands(&body).unwrap().unwrap();
        assert_eq!(&body[consumed..], b"PACK");
        assert_eq!(updates[0].old, None);
        assert_eq!(updates[0].refname, "refs/heads/main");
        assert!(client.report_status);
        assert_eq!(client.side_band_bytes, Some(65_515));
        let text = String::from_utf8_lossy(&rewritten);
        assert!(
            text.contains("report-status quiet object-format=sha1 agent=git/2\n"),
            "{text}"
        );
        assert!(!text.contains("side-band"), "{text}");
        let uppercase = text.replace(&"a".repeat(40), &"A".repeat(40));
        assert!(parse_commands(uppercase.as_bytes()).is_err());
    }

    #[test]
    fn reports_wrap_in_side_band_and_round_trip() {
        let refs = [(
            "refs/heads/main".to_string(),
            Err("view\nrejected".to_string()),
        )];
        let plain = report_body(
            ClientReport {
                report_status: true,
                side_band_bytes: None,
            },
            "ok",
            &refs,
        );
        let parsed = parse_report(&plain).unwrap();
        assert_eq!(parsed.unpack, "ok");
        assert_eq!(
            parsed.refs["refs/heads/main"],
            Err("view rejected".to_string())
        );
        let banded = report_body(
            ClientReport {
                report_status: true,
                side_band_bytes: Some(995),
            },
            "ok",
            &refs,
        );
        assert_eq!(banded[4], 1);
        assert_eq!(&banded[5..banded.len() - 4], plain.as_slice());
        assert!(report_body(ClientReport::default(), "ok", &refs).is_empty());
    }
}
