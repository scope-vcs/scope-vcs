use super::{bounded, succeeded, too_many_files};
use crate::{
    error::{ApiError, ErrorKind},
    vcs::{
        MAX_UPLOAD_BYTES,
        git_bridge::{GitPushChange, MAX_OPS},
    },
};
use scope_domain::policy::ScopePath;
use scope_vcs::{DeltaOp, FileMode, UploadedObject, blob_id};
use std::{collections::BTreeMap, path::Path, time::Duration};

const MAX_PUSH_BLOB_BYTES: usize = MAX_UPLOAD_BYTES as usize;

fn read_blobs(
    repo: &Path,
    oids: &[String],
    timeout: Duration,
) -> Result<BTreeMap<String, Vec<u8>>, ApiError> {
    if oids.is_empty() {
        return Ok(BTreeMap::new());
    }
    if oids.len() > MAX_OPS {
        return Err(too_many_files());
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

pub(in crate::git) fn read_objects(
    repo: &Path,
    deletes: Vec<DeltaOp>,
    upserts: Vec<(ScopePath, FileMode, String)>,
    message: String,
    timeout: Duration,
) -> Result<GitPushChange, ApiError> {
    let malformed = || ApiError::internal_message("git cat-file omitted a requested object");
    let mut oids = upserts
        .iter()
        .map(|(_, _, oid)| oid.clone())
        .collect::<Vec<_>>();
    oids.sort_unstable();
    oids.dedup();
    let blobs = read_blobs(repo, &oids, timeout)?;
    let mut uploads = BTreeMap::new();
    let mut git_blobs = BTreeMap::new();
    let mut stored = BTreeMap::new();
    for (oid, bytes) in blobs {
        let object_id = blob_id(&bytes);
        stored.insert(oid.clone(), (object_id, bytes.len() as u64));
        git_blobs.insert(object_id, oid);
        uploads.insert(object_id, bytes);
    }
    let mut ops = deletes;
    for (path, mode, oid) in upserts {
        let (object_id, size_bytes) = *stored.get(&oid).ok_or_else(malformed)?;
        ops.push(DeltaOp::Upsert {
            path,
            mode,
            object_id,
            size_bytes,
        });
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
