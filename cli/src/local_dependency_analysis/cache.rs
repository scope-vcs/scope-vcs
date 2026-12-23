use super::snapshot;
use crate::progress::CancellationToken;
use anyhow::Context;
use scope_dependency_analyzer::MAX_OUTPUT_BYTES;
use scope_domain::{dependency_analysis::ExtractorVersions, dependency_graph::DependencyGraph};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub(super) fn path(
    repo: &Path,
    commit: &str,
    cancellation: &CancellationToken,
) -> anyhow::Result<PathBuf> {
    let output = snapshot::git(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        None,
        16 * 1024,
        cancellation,
    )?;
    let common = PathBuf::from(std::str::from_utf8(&output)?.trim());
    anyhow::ensure!(common.is_absolute(), "Git common directory is not absolute");
    let versions = ExtractorVersions::polyglot_default().canonical_key();
    let identity = format!("{commit}\0{versions}");
    let key = hex::encode(Sha256::digest(identity.as_bytes()));
    Ok(common
        .join("scope/dependency-analysis")
        .join(format!("{key}.json")))
}

pub(super) fn read(path: &Path, commit: &str) -> Option<DependencyGraph> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_OUTPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_OUTPUT_BYTES {
        return None;
    }
    let cached = DependencyGraph::from_bytes(&bytes).ok()?;
    (cached.commit_oid == commit
        && cached.extractor_versions == ExtractorVersions::polyglot_default())
    .then_some(cached)
}

pub(super) fn write(path: &Path, analysis: &DependencyGraph) -> anyhow::Result<()> {
    let parent = path.parent().context("Dependency cache has no directory")?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut file, analysis)?;
    file.flush()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}
