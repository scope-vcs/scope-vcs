use super::{
    protocol::{DEEPEN, MAX_NEGOTIATION_HAVES},
    upload_pack_oid, upload_pack_packets,
};
use crate::{
    error::ApiError,
    git::command::git_command_output_with_timeout,
    vcs::git_bridge::{ExportedRepo, MAIN_GIT_REF},
};
use std::{collections::BTreeSet, io::Write as _, process::Command, time::Duration};

const REQUEST_SKIPPED: &str = "Scope: a request you asked for starts before the history in this clone. Git leaves it out, without failing, unless you run git fetch with --update-shallow.";
const MAIN_SKIPPED: &str = "Scope: the history in this clone does not reach the main being sent, so Git leaves main as it was, without failing. To update it, run git fetch --depth=1000000.";

pub(crate) fn skipped_refs_notice(
    exported: &ExportedRepo,
    request: &[u8],
    timeout: Duration,
) -> Result<Option<&'static str>, ApiError> {
    let repo = exported.as_ref();
    let Ok(sent_starts) = std::fs::read_to_string(repo.join("shallow")) else {
        return Ok(None);
    };
    let (mut wants, mut haves, mut clone_starts) = (Vec::new(), Vec::new(), BTreeSet::new());
    for packet in upload_pack_packets(request)? {
        let line = packet.payload;
        if line.starts_with(DEEPEN) {
            return Ok(None);
        } else if let Some(oid) = line.strip_prefix(b"want ") {
            wants.push(upload_pack_oid(oid)?);
        } else if let Some(oid) = line.strip_prefix(b"have ") {
            haves.push(upload_pack_oid(oid)?);
        } else if let Some(oid) = line.strip_prefix(b"shallow ") {
            clone_starts.insert(upload_pack_oid(oid)?);
        }
    }
    if haves.len() + clone_starts.len() > MAX_NEGOTIATION_HAVES {
        return Ok(None);
    }
    let shares_history = || {
        haves
            .iter()
            .any(|oid| exported.commit_seqs.contains_key(oid))
    };
    if clone_starts.is_empty() && (haves.is_empty() || shares_history()) {
        return Ok(None);
    }
    let mut all_starts = tempfile::NamedTempFile::new_in(repo).map_err(ApiError::internal)?;
    all_starts
        .write_all(sent_starts.as_bytes())
        .map_err(ApiError::internal)?;
    for start in &clone_starts {
        writeln!(all_starts, "{start}").map_err(ApiError::internal)?;
    }
    let skipped = |wanted: Vec<String>| -> Result<bool, ApiError> {
        if wanted.is_empty() {
            return Ok(false);
        }
        let held = haves.iter().chain(&clone_starts);
        let held = held.map(|oid| format!("^{oid}"));
        let revisions = wanted.into_iter().chain(held).collect::<Vec<_>>();
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(repo)
            .env("GIT_SHALLOW_FILE", all_starts.path())
            .args(["rev-list", "--max-parents=0", "--ignore-missing", "--stdin"]);
        let input = format!("{}\n", revisions.join("\n")).into_bytes();
        let first_commits = git_command_output_with_timeout(&mut command, Some(input), timeout)?;
        Ok(String::from_utf8_lossy(&first_commits)
            .lines()
            .any(|oid| sent_starts.contains(oid) && !clone_starts.contains(oid)))
    };
    let (main, requests) = wants
        .into_iter()
        .partition::<Vec<_>, _>(|oid| exported.ref_heads.get(MAIN_GIT_REF) == Some(oid));
    Ok(if skipped(main)? {
        Some(MAIN_SKIPPED)
    } else {
        skipped(requests)?.then_some(REQUEST_SKIPPED)
    })
}
