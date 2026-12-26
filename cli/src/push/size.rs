use crate::{
    display::terminal_text,
    error::CliError,
    git_repo::{git_output_in_repo, is_ancestor},
};
use std::{
    collections::BTreeMap,
    io::{Seek, SeekFrom, Write},
    path::Path,
    process::{Command, Stdio},
};

const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const LISTED_FILES: usize = 5;

pub(crate) const SPLIT_PUSH: &str =
    "To split it, commit part of the files, push, then repeat with the rest.";
pub(crate) const SPLIT_REQUEST: &str = "Every push of a request sends all of its changes, so split the files over several requests, stacked or one after another.";

struct AddedFile {
    path: String,
    bytes: u64,
}

pub(crate) fn refuse_oversized_push(
    repo: &Path,
    limit: Option<u64>,
    (base, head): (Option<&str>, &str),
    how_to_split: &str,
) -> anyhow::Result<()> {
    let Some(limit) = limit else {
        return Ok(());
    };
    let Ok(Some(mut added)) = measured_files(repo, base, head) else {
        return Ok(());
    };
    let total = added.iter().map(|file| file.bytes).sum::<u64>();
    if total <= limit {
        return Ok(());
    }
    added.sort_by_key(|file| std::cmp::Reverse(file.bytes));
    let mut message = format!(
        "this push adds {} of files, and Scope accepts at most {} in one push. Nothing was uploaded.\nBiggest files:",
        mebibytes(total),
        mebibytes(limit),
    );
    for file in added.iter().take(LISTED_FILES) {
        message.push_str(&format!(
            "\n  {}  {}",
            mebibytes(file.bytes),
            terminal_text(&file.path)
        ));
    }
    message.push('\n');
    message.push_str(how_to_split);
    if added[0].bytes > limit {
        message.push_str(&format!(
            " A single file over {} cannot be stored in Scope.",
            mebibytes(limit)
        ));
    }
    Err(CliError::payload_too_large(message).into())
}

fn mebibytes(bytes: u64) -> String {
    let tenths = bytes.saturating_mul(10).div_ceil(1024 * 1024);
    match tenths % 10 {
        0 => format!("{} MiB", tenths / 10),
        tenth => format!("{}.{tenth} MiB", tenths / 10),
    }
}

fn measured_files(
    repo: &Path,
    base: Option<&str>,
    head: &str,
) -> anyhow::Result<Option<Vec<AddedFile>>> {
    if let Some(base) = base
        && !is_ancestor(repo, base, head)?
    {
        return Ok(None);
    }
    let base = base.unwrap_or(EMPTY_TREE);
    let args = ["diff-tree", "-r", "-z", "--no-renames", base, head];
    let changes = git_output_in_repo(repo, &args)?;
    if !changes.status.success() {
        return Ok(None);
    }
    let mut distinct_contents = BTreeMap::new();
    let mut fields = changes.stdout.split(|byte| *byte == 0);
    while let (Some(change), Some(path)) = (fields.next(), fields.next()) {
        let change = String::from_utf8_lossy(change);
        let [_, mode, _, oid, status] = change.split(' ').collect::<Vec<_>>()[..] else {
            return Ok(None);
        };
        if status != "D" && mode != "160000" {
            let path = String::from_utf8_lossy(path).into_owned();
            distinct_contents.entry(oid.to_string()).or_insert(path);
        }
    }
    let mut oids = tempfile::tempfile()?;
    let listed = distinct_contents.keys().map(|oid| format!("{oid}\n"));
    oids.write_all(listed.collect::<String>().as_bytes())?;
    oids.seek(SeekFrom::Start(0))?;
    let sizes = Command::new("git")
        .current_dir(repo)
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(["cat-file", "--batch-check=%(objectsize)"])
        .stdin(Stdio::from(oids))
        .output()?;
    let sizes = String::from_utf8(sizes.stdout)?
        .lines()
        .map(str::parse)
        .collect::<Result<Vec<u64>, _>>()?;
    if sizes.len() != distinct_contents.len() {
        return Ok(None);
    }
    let files = distinct_contents.into_values().zip(sizes);
    Ok(Some(
        files
            .map(|(path, bytes)| AddedFile { path, bytes })
            .collect(),
    ))
}
