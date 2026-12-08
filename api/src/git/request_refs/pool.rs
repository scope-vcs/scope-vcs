mod full_scope;

use super::{pack_consolidation::consolidate_pool_repos, view_pool::view_object_repos};
use crate::{
    error::ApiError,
    git::{
        blocking,
        cache::GitRepoHandle,
        pool_install::{
            FetchedPack, install_chain, install_fetched, installable_packs, present_commits,
            refresh_multi_pack_index,
        },
        pool_pack::{LocalPoolPack, StagedPoolPack},
        restore::install_verified_git_pack,
        staging::add_receive_pack_alternate,
        storage::request_object_shelf_prefix,
    },
    state::AppState,
};
use futures_util::{FutureExt, future::BoxFuture};
use scope_domain::{
    repo_config::RepoConfig,
    repository::{
        RepositoryIncarnation,
        git::{GitPoolPack, GitPoolPackOwner, RequestPackScope},
    },
    requests::{Request, request_visible_to_every_maintainer},
    views::ViewId,
};
use scope_postgres::db::{PooledRequest, PooledRequestPack};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path as FsPath, PathBuf},
    sync::Arc,
};

#[derive(Clone)]
pub(crate) struct RequestObjectRepos {
    pub(crate) shared: PathBuf,
    pub(crate) authored: PathBuf,
    leases: Arc<[GitRepoHandle; 2]>,
}

impl RequestObjectRepos {
    fn initialize(
        shared: GitRepoHandle,
        authored: GitRepoHandle,
        canonical: &FsPath,
    ) -> Result<Self, ApiError> {
        let shared_path = super::ensure_local_bare_repo(shared.to_path_buf())?;
        let authored_path = super::ensure_local_bare_repo(authored.to_path_buf())?;
        for repo in [&shared_path, &authored_path] {
            if canonical.join("objects").is_dir() {
                add_receive_pack_alternate(repo, &canonical.join("objects"))?;
            }
        }
        add_receive_pack_alternate(&authored_path, &shared_path.join("objects"))?;
        let authored = authored.with_dependency(shared.share()?);
        Ok(Self {
            shared: shared_path,
            authored: authored_path,
            leases: Arc::new([shared, authored]),
        })
    }

    pub(crate) fn leases(&self) -> Result<Vec<GitRepoHandle>, ApiError> {
        self.leases.iter().map(GitRepoHandle::share).collect()
    }

    fn lease(&self, shared: bool) -> Result<GitRepoHandle, ApiError> {
        let [shared_shelf, authored_shelf] = &*self.leases;
        if shared {
            shared_shelf.share()
        } else {
            authored_shelf.share()
        }
    }

    pub(crate) fn add_alternates_to(&self, staging: &FsPath) -> Result<(), ApiError> {
        for repo in [&self.shared, &self.authored] {
            add_receive_pack_alternate(staging, &repo.join("objects"))?;
        }
        Ok(())
    }
}

pub(crate) fn request_object_repos(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    generation: &str,
    author_id: &str,
) -> Result<RequestObjectRepos, ApiError> {
    let engine = &state.repository_engine;
    let shelf = |suffix: String| {
        engine.lease_derived(engine.cache_root().join(format!(
            "{}{suffix}.git",
            request_object_shelf_prefix(incarnation)
        )))
    };
    RequestObjectRepos::initialize(
        shelf(generation.to_string())?,
        shelf(format!(
            "{generation}-{}",
            hex::encode(&Sha256::digest(author_id.as_bytes())[..16])
        ))?,
        &engine.repository_path(incarnation),
    )
}

pub(crate) fn shares_objects(request: &Request, config: &RepoConfig) -> bool {
    request_visible_to_every_maintainer(&request.view, request.is_submitted(), &config.views)
}

#[derive(Clone, Copy)]
pub(crate) enum PoolRepos<'a> {
    Full(&'a RequestObjectRepos, &'a str, &'a FsPath),
    View(&'a ViewId, &'a FsPath),
}

pub(crate) struct PoolInstall<'a> {
    pub(crate) incarnation: &'a RepositoryIncarnation,
    pub(crate) config: &'a RepoConfig,
    pub(crate) repos: PoolRepos<'a>,
}

impl PoolInstall<'_> {
    pub(crate) async fn lease_view_base(
        &self,
        state: &AppState,
        view: &ViewId,
    ) -> Result<Option<GitRepoHandle>, ApiError> {
        let PoolRepos::Full(_, _, staging) = self.repos else {
            return Ok(None);
        };
        let base = view_object_repos(state, self.incarnation, self.config, view).await?;
        let target = staging.to_path_buf();
        blocking::run(move || {
            add_receive_pack_alternate(&target, &base.main.join("objects"))?;
            Ok(Some(base.main))
        })
        .await
    }
}

pub(crate) async fn install_request_pool_packs(
    state: &AppState,
    install: &PoolInstall<'_>,
    missing: &[Request],
) -> Vec<GitRepoHandle> {
    let started = std::time::Instant::now();
    let heads = missing
        .iter()
        .filter_map(Request::head_oid)
        .map(str::to_string)
        .collect::<Vec<_>>();
    let restore = async {
        let (mut installed, leases) =
            install_missing_request_packs(state, install, missing, &heads).await?;
        installed += install
            .copy_full_scope_packs(state, missing, &heads)
            .await?;
        Ok::<_, ApiError>((installed, leases))
    };
    match restore.boxed().await {
        Ok((installed, leases)) => {
            if installed > 0 {
                tracing::info!(
                    repository_id = install.incarnation.repository_id(),
                    requests = missing.len(),
                    installed,
                    duration_ms = started.elapsed().as_millis(),
                    "request pool packs installed"
                );
            }
            leases
        }
        Err(error) => {
            tracing::warn!(
                repository_id = install.incarnation.repository_id(),
                error = %error.operator_diagnostic(),
                "request pool packs were not installed"
            );
            Vec::new()
        }
    }
}

pub(crate) async fn install_missing_request_packs(
    state: &AppState,
    install: &PoolInstall<'_>,
    missing: &[Request],
    heads: &[String],
) -> Result<(usize, Vec<GitRepoHandle>), ApiError> {
    let (lineage, leases) = lease_request_lineage(state, install, missing).await?;
    let installed = install_lineage_packs(state, install, &lineage, heads).await?;
    Ok((installed, leases))
}

pub(crate) async fn lease_request_lineage(
    state: &AppState,
    install: &PoolInstall<'_>,
    missing: &[Request],
) -> Result<(BTreeMap<String, PooledRequest>, Vec<GitRepoHandle>), ApiError> {
    let request_ids = missing
        .iter()
        .map(|request| request.id.clone())
        .collect::<Vec<_>>();
    let lineage = state
        .metadata
        .repositories()
        .git_pool_request_lineage(install.incarnation.repository_id(), &request_ids)
        .await?
        .into_iter()
        .map(|request| (request.id.clone(), request))
        .collect::<BTreeMap<_, _>>();
    let mut leases = Vec::new();
    if matches!(install.repos, PoolRepos::Full(..)) {
        for view in lineage
            .values()
            .filter(|request| {
                (request.has_full_scope_packs || request.has_own_view_packs)
                    && pack_target(install, request, &RequestPackScope::Full).is_some()
            })
            .map(|request| &request.view)
            .filter(|view| *view != install.config.views.full())
            .collect::<BTreeSet<_>>()
        {
            leases.extend(install.lease_view_base(state, view).await?);
        }
    }
    Ok((lineage, leases))
}

pub(crate) async fn install_lineage_packs(
    state: &AppState,
    install: &PoolInstall<'_>,
    lineage: &BTreeMap<String, PooledRequest>,
    heads: &[String],
) -> Result<usize, ApiError> {
    catch_up_within_listings(
        || packs_to_catch_up(state, install, lineage, heads).boxed(),
        |needed| install_listed(state, install, needed).boxed(),
    )
    .await
}

pub(crate) const MISSING_POOL_HEADS: &str =
    "request heads were still missing after re-listing their pool packs";

async fn catch_up_within_listings<'f, Listed>(
    mut list: impl FnMut() -> BoxFuture<'f, Result<Vec<Listed>, ApiError>>,
    mut install: impl FnMut(Vec<Listed>) -> BoxFuture<'f, Result<usize, ApiError>>,
) -> Result<usize, ApiError> {
    let mut installed = 0;
    for _ in 0..MAX_POOL_LISTINGS {
        let needed = list().await?;
        if needed.is_empty() {
            return Ok(installed);
        }
        installed += install(needed).await?;
    }
    if list().await?.is_empty() {
        Ok(installed)
    } else {
        Err(ApiError::infrastructure_unavailable(MISSING_POOL_HEADS))
    }
}

async fn install_listed(
    state: &AppState,
    install: &PoolInstall<'_>,
    needed: Vec<(&FsPath, PooledRequestPack)>,
) -> Result<usize, ApiError> {
    let incarnation = install.incarnation;
    let pack_ids = needed
        .iter()
        .map(|(_, pack)| pack.id.clone())
        .collect::<Vec<_>>();
    let mut storage = state
        .metadata
        .repositories()
        .git_pool_pack_storage(incarnation.repository_id(), &pack_ids)
        .await?
        .into_iter()
        .collect::<BTreeMap<_, _>>();
    let mut by_repo = BTreeMap::<((bool, bool), &FsPath), Vec<GitPoolPack>>::new();
    for (repo, listed) in needed {
        let Some(stored) = storage.remove(&listed.id) else {
            continue;
        };
        let rank = match install.repos {
            PoolRepos::Full(repos, _, staging) => (repo != repos.shared, repo == staging),
            _ => (false, false),
        };
        by_repo
            .entry((rank, repo))
            .or_default()
            .push(listed.with_storage(stored));
    }
    let mut installed = 0;
    for ((_, repo), packs) in by_repo {
        installed += install_chain(state, incarnation, repo, packs).await?;
    }
    Ok(installed)
}

const MAX_POOL_LISTINGS: usize = 3;
const MAX_WALK_DEPTH: u32 = 64;

pub(crate) async fn packs_to_catch_up<'a>(
    state: &AppState,
    install: &PoolInstall<'a>,
    lineage: &BTreeMap<String, PooledRequest>,
    heads: &[String],
) -> Result<Vec<(&'a FsPath, PooledRequestPack)>, ApiError> {
    let read_repo = match install.repos {
        PoolRepos::Full(_, _, staging) => staging,
        PoolRepos::View(_, repo) => repo,
    };
    let request_ids = lineage.keys().cloned().collect::<Vec<_>>();
    let mut visited = BTreeSet::new();
    let mut frontier = absent_commits(read_repo, heads.iter().cloned().collect()).await?;
    let mut needed = Vec::new();
    let mut queued = BTreeSet::new();
    let mut depth = 1;
    while !frontier.is_empty() {
        visited.extend(frontier.iter().cloned());
        let mut listed = Vec::<Option<(&'a FsPath, PooledRequestPack)>>::new();
        let mut ahead = BTreeMap::<String, Vec<usize>>::new();
        for pack in state
            .metadata
            .repositories()
            .git_pool_packs_behind(
                install.incarnation.repository_id(),
                &request_ids,
                &frontier.iter().cloned().collect::<Vec<_>>(),
                depth,
            )
            .await?
        {
            let target = lineage
                .get(&pack.request_id)
                .and_then(|request| pack_target(install, request, &pack.scope));
            if let Some(target) = target {
                for head in pack.provided_heads() {
                    ahead.entry(head.clone()).or_default().push(listed.len());
                }
                listed.push(Some((target, pack)));
            }
        }
        let absent = absent_commits(
            read_repo,
            listed
                .iter()
                .flatten()
                .flat_map(|(_, pack)| pack.prerequisites.iter().cloned())
                .collect(),
        )
        .await?;
        let mut walking = frontier.into_iter().collect::<Vec<_>>();
        let mut next = BTreeSet::new();
        while let Some(head) = walking.pop() {
            for index in ahead.remove(&head).unwrap_or_default() {
                let Some((target, pack)) = listed[index].take() else {
                    continue;
                };
                if !queued.insert(pack.id.clone()) {
                    continue;
                }
                for prerequisite in &pack.prerequisites {
                    if !absent.contains(prerequisite) || !visited.insert(prerequisite.clone()) {
                        continue;
                    }
                    if ahead.contains_key(prerequisite) {
                        walking.push(prerequisite.clone());
                    } else {
                        next.insert(prerequisite.clone());
                    }
                }
                needed.push((target, pack));
            }
        }
        frontier = next;
        depth = (depth * 2).min(MAX_WALK_DEPTH);
    }
    Ok(needed)
}

async fn absent_commits(
    repo: &FsPath,
    oids: BTreeSet<String>,
) -> Result<BTreeSet<String>, ApiError> {
    let repo = repo.to_path_buf();
    blocking::run(move || {
        let present = present_commits(&repo, oids.iter().map(String::as_str))?;
        Ok(oids
            .into_iter()
            .filter(|oid| !present.contains(oid))
            .collect())
    })
    .await
}

fn pack_target<'a>(
    install: &PoolInstall<'a>,
    request: &PooledRequest,
    pack_scope: &RequestPackScope,
) -> Option<&'a FsPath> {
    let views = &install.config.views;
    let view = &request.view;
    let scope = pack_scope.view();
    if views.get(view).is_none() || scope.is_some_and(|pack_view| pack_view != view) {
        return None;
    }
    match install.repos {
        PoolRepos::View(reader, repo) => (scope == Some(reader)).then_some(repo),
        PoolRepos::Full(repos, actor_user_id, staging) => {
            let shared = request_visible_to_every_maintainer(view, request.submitted, views);
            let author = request.author_id.as_deref() == Some(actor_user_id);
            if !shared && !author && !request.invitees.iter().any(|id| id == actor_user_id) {
                return None;
            }
            Some(if scope.is_some() || view != views.full() {
                staging
            } else if shared {
                &repos.shared
            } else if author {
                &repos.authored
            } else {
                staging
            })
        }
    }
}

pub(crate) async fn retain_staged_pool_pack(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    (config, generation): (&RepoConfig, &str),
    pusher_id: &str,
    request: &Request,
    pool_pack: StagedPoolPack,
) {
    if let Err(error) = install_staged_pool_pack(
        state,
        incarnation,
        (config, generation),
        pusher_id,
        request,
        &pool_pack,
    )
    .await
    {
        tracing::warn!(
            repository_id = incarnation.repository_id(),
            pack_id = pool_pack.pack.id,
            error = %error.operator_diagnostic(),
            "request revision committed but its pool pack was not installed locally"
        );
    }
    pool_pack.finish(state).await;
}

async fn install_staged_pool_pack(
    state: &AppState,
    incarnation: &RepositoryIncarnation,
    (config, generation): (&RepoConfig, &str),
    pusher_id: &str,
    request: &Request,
    pool_pack: &StagedPoolPack,
) -> Result<(), ApiError> {
    let shared = shares_objects(request, config);
    let view_lease = match &pool_pack.pack.owner {
        GitPoolPackOwner::Request {
            scope: RequestPackScope::View(view),
            ..
        } => {
            if config.object_generation_for_view(view) != generation {
                return Err(ApiError::conflict("request object generation changed"));
            }
            Some(
                view_object_repos(state, incarnation, config, view)
                    .await?
                    .objects,
            )
        }
        GitPoolPackOwner::Request {
            scope: RequestPackScope::Full,
            ..
        } if &request.view != config.views.full() => return Ok(()),
        GitPoolPackOwner::Request {
            scope: RequestPackScope::Full,
            ..
        }
        | GitPoolPackOwner::Main { .. }
            if !shared && !request.is_author(pusher_id) =>
        {
            return Ok(());
        }
        GitPoolPackOwner::Request {
            scope: RequestPackScope::Full,
            ..
        }
        | GitPoolPackOwner::Main { .. } => None,
    };
    let (objects_repo, installable) = {
        let state = state.clone();
        let incarnation = incarnation.clone();
        let generation = generation.to_string();
        let pusher_id = pusher_id.to_string();
        let pack = pool_pack.pack.clone();
        blocking::run(move || {
            let objects_repo = match view_lease {
                Some(repo) => repo,
                None => request_object_repos(&state, &incarnation, &generation, &pusher_id)?
                    .lease(shared)?,
            };
            let (installable, _) = installable_packs(&objects_repo, vec![pack])?;
            Ok((objects_repo, !installable.is_empty()))
        })
        .await?
    };
    if !installable {
        return Ok(());
    }
    let installed = match &pool_pack.local {
        LocalPoolPack::File(file) => {
            let objects_repo = objects_repo.share()?;
            let pack = file.pack.clone();
            let timeout = state.runtime_budgets.git_transfer_limits().pack_processing;
            blocking::run(move || {
                install_verified_git_pack(
                    &objects_repo,
                    &pack,
                    timeout,
                    &scope_git_process::ProcessCancellation::new(),
                )
            })
            .await
        }
        LocalPoolPack::Segment(staged) => {
            let verified = state
                .git_segment_store
                .promote_verified_pack(incarnation, &staged.staged_segment)
                .await
                .map_err(|error| ApiError::infrastructure_unavailable(error.to_string()))?;
            install_fetched(
                objects_repo.share()?,
                FetchedPack::Verified(verified),
                state.runtime_budgets.git_transfer_limits().pack_processing,
                &scope_git_process::ProcessCancellation::new(),
            )
            .await
        }
    };
    if installed.is_ok() {
        refresh_multi_pack_index(incarnation.repository_id(), &objects_repo).await;
        consolidate_pool_repos(incarnation.repository_id(), vec![objects_repo]).await;
    }
    installed
}

#[cfg(test)]
mod tests;
