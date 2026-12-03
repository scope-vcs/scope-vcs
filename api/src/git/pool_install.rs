mod locking;
pub(crate) use locking::write_shelf;

use crate::{
    error::ApiError,
    git::{
        command::{cancellable_git_command_output, git_command_output},
        restore::install_verified_git_pack,
    },
    state::AppState,
};
use futures_util::{StreamExt as _, stream};
use scope_domain::repository::{
    RepositoryIncarnation,
    git::{GitHead, GitPoolPack, GitPoolPackStorage},
};
use scope_git_process::ProcessCancellation;
use scope_postgres::db::ListedMainPoolPack;
use scope_storage::GitSegmentStore;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path as FsPath,
    process::Command,
    time::Instant,
};

const CONCURRENT_POOL_FETCHES: usize = 4;
const MAX_MAIN_POOL_LISTINGS: usize = 3;

pub(crate) async fn install_main_head(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    objects_repo: &FsPath,
    head: &GitHead,
) -> Result<(), ApiError> {
    let repository_id = incarnation.repository_id();
    let started = Instant::now();
    let mut installed = 0;
    for listing in 1..=MAX_MAIN_POOL_LISTINGS {
        let listed = state
            .metadata
            .repositories()
            .main_pool_packs(repository_id)
            .await?;
        let missing = {
            let objects_repo = objects_repo.to_path_buf();
            crate::git::blocking::run(move || missing_main_packs(&objects_repo, listed)).await?
        };
        let pack_ids = missing
            .iter()
            .map(|listed| listed.id.clone())
            .collect::<Vec<_>>();
        let mut storage = state
            .metadata
            .repositories()
            .git_pool_pack_storage(repository_id, &pack_ids)
            .await?
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let packs = missing
            .into_iter()
            .filter_map(|listed| {
                let storage = storage.remove(&listed.id)?;
                Some(listed.with_storage(storage))
            })
            .collect::<Vec<_>>();
        installed += install_chain(state, incarnation, objects_repo, packs).await?;
        let present = {
            let objects_repo = objects_repo.to_path_buf();
            let head_oid = head.head_oid.clone();
            crate::git::blocking::run(move || {
                present_commits(&objects_repo, std::iter::once(head_oid.as_str()))
                    .map(|present| present.contains(&head_oid))
            })
            .await?
        };
        if present {
            tracing::info!(
                repository_id,
                head_sequence = head.push_sequence,
                installed,
                listings = listing,
                duration_ms = started.elapsed().as_millis(),
                "main pool packs installed"
            );
            return Ok(());
        }
    }
    Err(ApiError::infrastructure_unavailable(format!(
        "main head {} could not be installed from the repository's main pool packs",
        head.head_oid
    )))
}

fn missing_main_packs(
    objects_repo: &FsPath,
    listed: Vec<ListedMainPoolPack>,
) -> Result<Vec<ListedMainPoolPack>, ApiError> {
    let present = present_commits(
        objects_repo,
        listed.iter().map(|listed| listed.head_oid.as_str()),
    )?;
    Ok(listed
        .into_iter()
        .filter(|listed| !present.contains(&listed.head_oid))
        .collect())
}

pub(crate) async fn install_chain(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    objects_repo: &FsPath,
    mut pending: Vec<GitPoolPack>,
) -> Result<usize, ApiError> {
    let mut installed_total = 0;
    loop {
        let (installable, waiting) = {
            let objects_repo = objects_repo.to_path_buf();
            crate::git::blocking::run(move || installable_packs(&objects_repo, pending)).await?
        };
        if installable.is_empty() {
            break;
        }
        let mut batches = stream::iter(installable.into_iter().map(|pack| async move {
            let fetched = fetch_pack(&state.git_segment_store, incarnation, &pack).await;
            (pack, fetched)
        }))
        .buffered(CONCURRENT_POOL_FETCHES)
        .ready_chunks(CONCURRENT_POOL_FETCHES);
        let mut progressed = false;
        while let Some(batch) = batches.next().await {
            let mut ready = Vec::new();
            for (pack, fetched) in batch {
                match fetched {
                    Ok(fetched) => ready.push((pack, fetched)),
                    Err(error) => skip_pack(incarnation, &pack, "fetch", &error),
                }
            }
            for (pack, outcome) in install_batch(state, objects_repo, ready).await {
                match outcome {
                    Ok(PackInstall::Indexed) => {
                        installed_total += 1;
                        progressed = true;
                    }
                    Ok(PackInstall::AlreadyPresent) => progressed = true,
                    Err(error) => skip_pack(incarnation, &pack, "install", &error),
                }
            }
        }
        if !progressed {
            break;
        }
        pending = waiting;
    }
    if installed_total > 0 {
        refresh_multi_pack_index(incarnation.repository_id(), objects_repo).await;
    }
    Ok(installed_total)
}

pub(crate) async fn refresh_multi_pack_index(repository_id: &str, objects_repo: &FsPath) {
    let repo = objects_repo.to_path_buf();
    if let Err(error) = write_shelf(objects_repo, move || write_multi_pack_index(&repo)).await {
        tracing::warn!(
            repository_id,
            error = %error.operator_diagnostic(),
            "multi-pack-index was not refreshed"
        );
    }
}

pub(crate) fn refresh_multi_pack_index_blocking(repository_id: &str, objects_repo: &FsPath) {
    if let Err(error) = write_multi_pack_index(objects_repo) {
        tracing::warn!(
            repository_id,
            error = %error.operator_diagnostic(),
            "multi-pack-index was not refreshed"
        );
    }
}

fn write_multi_pack_index(objects_repo: &FsPath) -> Result<(), ApiError> {
    if pack_count(objects_repo) < 2 {
        return Ok(());
    }
    git_command_output(
        Command::new("git")
            .arg("-C")
            .arg(objects_repo)
            .args(["multi-pack-index", "write"]),
        None,
    )
    .map(drop)
}

pub(crate) fn pack_count(objects_repo: &FsPath) -> usize {
    fs::read_dir(objects_repo.join("objects/pack")).map_or(0, |entries| {
        entries
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "idx"))
            .count()
    })
}

#[derive(Debug, PartialEq, Eq)]
enum PackInstall {
    Indexed,
    AlreadyPresent,
}

fn skip_pack(
    incarnation: &RepositoryIncarnation,
    pack: &GitPoolPack,
    step: &str,
    error: &ApiError,
) {
    tracing::warn!(
        repository_id = incarnation.repository_id(),
        pack_id = pack.id,
        step,
        error = %error.operator_diagnostic(),
        "skipping an unusable pool pack"
    );
}

async fn install_batch(
    state: &AppState,
    objects_repo: &FsPath,
    ready: Vec<(GitPoolPack, FetchedPack)>,
) -> BatchOutcome {
    if ready.is_empty() {
        return Vec::new();
    }
    let heads = ready
        .iter()
        .map(|(pack, _)| pack.clone())
        .collect::<Vec<_>>();
    let timeout = state.runtime_budgets.git_transfer_limits().pack_processing;
    let target = objects_repo.to_path_buf();
    let objects_repo = objects_repo.to_path_buf();
    let installed = write_shelf(&target, move || {
        index_missing(&objects_repo, ready, timeout)
    })
    .await;
    installed.unwrap_or_else(|error| {
        heads
            .into_iter()
            .map(|pack| (pack, Err(error.clone())))
            .collect()
    })
}

type BatchOutcome = Vec<(GitPoolPack, Result<PackInstall, ApiError>)>;

fn index_missing(
    objects_repo: &FsPath,
    ready: Vec<(GitPoolPack, FetchedPack)>,
    timeout: std::time::Duration,
) -> Result<BatchOutcome, ApiError> {
    let present = present_commits(
        objects_repo,
        ready.iter().flat_map(|(pack, _)| pack.provided_heads()),
    )?;
    Ok(ready
        .into_iter()
        .map(|(pack, fetched)| {
            let outcome = if pack.provided_heads().all(|head| present.contains(head)) {
                Ok(PackInstall::AlreadyPresent)
            } else {
                index_fetched(objects_repo, fetched, timeout, &ProcessCancellation::new())
                    .map(|()| PackInstall::Indexed)
            };
            (pack, outcome)
        })
        .collect())
}

pub(crate) enum FetchedPack {
    Bytes(Vec<u8>),
    Verified(scope_storage::VerifiedGitPack),
}

pub(crate) async fn fetch_pack(
    store: &GitSegmentStore,
    incarnation: &RepositoryIncarnation,
    pack: &GitPoolPack,
) -> Result<FetchedPack, ApiError> {
    let unavailable = |error: scope_storage::GitStorageError| {
        ApiError::infrastructure_unavailable(error.to_string())
    };
    match &pack.storage {
        GitPoolPackStorage::Inline { sealed } => store
            .open_inline_pack(incarnation.repository_id(), &pack.id, sealed)
            .await
            .map(FetchedPack::Bytes)
            .map_err(unavailable),
        GitPoolPackStorage::Segment(segment) => store
            .get_verified_pack(incarnation, segment)
            .await
            .map(FetchedPack::Verified)
            .map_err(unavailable),
    }
}

pub(crate) async fn install_fetched(
    objects_repo: impl AsRef<FsPath> + Send + 'static,
    fetched: FetchedPack,
    timeout: std::time::Duration,
    cancellation: &ProcessCancellation,
) -> Result<(), ApiError> {
    let target = objects_repo.as_ref().to_path_buf();
    let cancellation = cancellation.clone();
    write_shelf(&target, move || {
        index_fetched(objects_repo.as_ref(), fetched, timeout, &cancellation)
    })
    .await
}

fn index_fetched(
    objects_repo: &FsPath,
    fetched: FetchedPack,
    timeout: std::time::Duration,
    cancellation: &ProcessCancellation,
) -> Result<(), ApiError> {
    match fetched {
        FetchedPack::Bytes(pack) => cancellable_git_command_output(
            Command::new("git")
                .arg("-C")
                .arg(objects_repo)
                .args(["index-pack", "--stdin"]),
            Some(pack),
            timeout,
            cancellation,
        )
        .map(drop),
        FetchedPack::Verified(verified) => {
            install_verified_git_pack(objects_repo, verified.path(), timeout, cancellation)
        }
    }
}

pub(crate) fn installable_packs(
    objects_repo: &FsPath,
    packs: Vec<GitPoolPack>,
) -> Result<(Vec<GitPoolPack>, Vec<GitPoolPack>), ApiError> {
    let present = present_commits(
        objects_repo,
        packs.iter().flat_map(|pack| {
            pack.provided_heads()
                .chain(pack.prerequisites.iter().map(String::as_str))
        }),
    )?;
    Ok(packs
        .into_iter()
        .filter(|pack| !pack.provided_heads().all(|head| present.contains(head)))
        .partition(|pack| {
            pack.prerequisites
                .iter()
                .all(|prerequisite| present.contains(prerequisite))
        }))
}

pub(crate) fn present_commits<'a>(
    repo: &FsPath,
    oids: impl Iterator<Item = &'a str>,
) -> Result<BTreeSet<String>, ApiError> {
    let input = oids.map(|oid| format!("{oid}\n")).collect::<String>();
    if input.is_empty() || !repo.join("objects").is_dir() {
        return Ok(BTreeSet::new());
    }
    let output = git_command_output(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["cat-file", "--batch-check=%(objectname) %(objecttype)"]),
        Some(input.as_bytes()),
    )?;
    let output = String::from_utf8(output).map_err(ApiError::internal)?;
    Ok(output
        .lines()
        .filter_map(|line| line.strip_suffix(" commit"))
        .map(str::to_string)
        .collect())
}

#[cfg(test)]
mod tests;
