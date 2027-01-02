use super::GitHubMainRepo;
use crate::{
    error::ApiError,
    git::native_push::{
        MAX_DIFF_BYTES, MAX_DIFF_MEMORY_BYTES, compared, file_mode, read_objects, succeeded,
        too_many_files,
    },
    github::push::MAX_MAIN_FETCH_BYTES,
    vcs::{
        MAX_UPLOAD_BYTES,
        git_bridge::{GitPushChange, MAX_OPS},
    },
};
use scope_domain::{github::main_sync::GITHUB_FETCH_TOO_LARGE_MESSAGE, policy::ScopePath};
use scope_vcs::FileMode;
use std::{collections::BTreeMap, path::Path, time::Duration};

#[derive(Default)]
pub(crate) struct ImportBatch {
    files: Vec<(ScopePath, FileMode, String)>,
    bytes: u64,
}

impl ImportBatch {
    pub(crate) fn entries(&self) -> impl Iterator<Item = (&ScopePath, FileMode)> {
        self.files.iter().map(|(path, mode, _)| (path, *mode))
    }

    pub(crate) fn read(self, repo: &Path, timeout: Duration) -> Result<GitPushChange, ApiError> {
        read_objects(repo, Vec::new(), self.files, String::new(), timeout)
    }
}

impl GitHubMainRepo<'_> {
    pub(crate) fn import_batches(&self, revision: &str) -> Result<Vec<ImportBatch>, ApiError> {
        let listing = succeeded(compared(
            self.path,
            &["ls-tree", "-rlz", "--full-tree", revision],
            (MAX_DIFF_BYTES, MAX_DIFF_MEMORY_BYTES),
            self.timeout,
            too_many_files,
        )?)?;
        batches(&listing, MAX_UPLOAD_BYTES, MAX_MAIN_FETCH_BYTES)
    }
}

fn batches(listing: &[u8], limit: u64, total_limit: u64) -> Result<Vec<ImportBatch>, ApiError> {
    let malformed = || ApiError::internal_message("git ls-tree returned malformed output");
    let listing = std::str::from_utf8(listing)
        .map_err(|_| ApiError::bad_request("a GitHub path is not valid UTF-8"))?;
    let mut objects = BTreeMap::new();
    for (index, line) in listing.split_terminator('\0').enumerate() {
        if index >= MAX_OPS {
            return Err(too_many_files());
        }
        let (metadata, name) = line.split_once('\t').ok_or_else(malformed)?;
        let path = ScopePath::parse(format!("/{name}")).map_err(ApiError::bad_request)?;
        let mut fields = metadata.split_ascii_whitespace();
        let mode = file_mode(fields.next().ok_or_else(malformed)?, &path)?;
        if fields.next() != Some("blob") {
            return Err(malformed());
        }
        let oid = fields.next().ok_or_else(malformed)?;
        let size = fields
            .next()
            .ok_or_else(malformed)?
            .parse::<u64>()
            .map_err(|_| malformed())?;
        if size > limit {
            return Err(ApiError::payload_too_large(format!(
                "{path} exceeds the {} MiB limit for a single file",
                limit / (1024 * 1024)
            )));
        }
        objects
            .entry(oid)
            .or_insert_with(|| (size, Vec::new()))
            .1
            .push((path, mode, oid.to_string()));
    }
    let mut batches = Vec::new();
    let mut batch = ImportBatch::default();
    let mut total = 0;
    for (bytes, files) in objects.into_values() {
        total += bytes;
        if total > total_limit {
            return Err(ApiError::payload_too_large(GITHUB_FETCH_TOO_LARGE_MESSAGE));
        }
        if batch.bytes + bytes > limit {
            batches.push(std::mem::take(&mut batch));
        }
        batch.bytes += bytes;
        batch.files.extend(files);
    }
    if !batch.files.is_empty() {
        batches.push(batch);
    }
    Ok(batches)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_count_duplicate_blobs_once_and_enforce_both_limits() {
        let listing = b"100644 blob a 4\ta\x00100755 blob b 3\tb\x00120000 blob a 4\tdir/c\0";
        let groups = batches(listing, 4, 7).unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].files.len(), 2);
        assert_eq!(groups[0].files[1].1, FileMode::Symlink);
        assert_eq!(groups[1].files[0].1, FileMode::Executable);
        assert!(batches(listing, 3, 7).is_err());
        assert!(batches(listing, 4, 6).is_err());
        assert!(batches(b"160000 commit c -\tvendor\0", 4, 7).is_err());
        assert!(batches(b"", 4, 7).unwrap().is_empty());
    }
}
