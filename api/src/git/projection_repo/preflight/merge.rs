use super::{
    super::{
        IdentifiedProjection, PROJECTION_CACHE_ATTEMPT, ProjectionExtension,
        cached_projection_prefix, evict_projection_cache, extend_projection_repo,
        intact_projection_repo, projection_bare_repo_with_loader, projection_cache_is_ready,
        projection_cache_key_for_head, view_labels,
    },
    VerifiedProjections, restore_view_main,
};
use crate::{
    error::ApiError,
    git::{
        cache::GitDerivedCacheNamespace, cache::GitRepoHandle, command::git_command_output,
        content::source_content_bytes_from_repo,
    },
    state::AppState,
};
use scope_domain::{
    projection::{ProjectionCursor, initial_views, project_graph},
    repository::main_tip::{MainMoved, MainTip, MainVersion},
    views::ViewId,
};
use scope_git::{
    ProjectionHead, ProjectionIdentityError, ProjectionTreeDirectory, projection_tree_ancestors,
};
use std::{
    collections::BTreeSet,
    path::{Path as FsPath, PathBuf},
    process::Command,
    sync::{Arc, atomic::Ordering},
};

pub(super) struct ViewTip {
    main: MainVersion,
    loaded_from: Option<MainVersion>,
    cursor: ProjectionCursor,
    head: ProjectionHead,
    repo: Option<PathBuf>,
    cached: Option<Arc<GitRepoHandle>>,
}

enum Warm {
    Ready(Box<ViewTip>),
    Missed,
    Damaged(ApiError),
}

#[derive(Clone, Copy)]
enum ColdPrefix {
    Cached,
    Fresh,
}

impl VerifiedProjections {
    pub(crate) async fn verify_merge(
        &mut self,
        state: &AppState,
        proposed: &MainTip,
        view: &ViewId,
        native_source_repo: &FsPath,
    ) -> Result<Option<String>, ApiError> {
        let tip = match self
            .warm_tip(state, proposed, view, native_source_repo)
            .await?
        {
            Warm::Ready(tip) => *tip,
            Warm::Missed => {
                self.cold_tip(
                    state,
                    proposed,
                    view,
                    native_source_repo,
                    ColdPrefix::Cached,
                )
                .await?
            }
            Warm::Damaged(error) => {
                tracing::warn!(view = %view, error = %error.operator_diagnostic(), "rebuilding a merge projection over a damaged projection cache");
                self.discard(state, view).await;
                self.cold_tip(state, proposed, view, native_source_repo, ColdPrefix::Fresh)
                    .await?
            }
        };
        let head = tip.head.oid.clone();
        self.tips.entry(view.clone()).or_default().push(tip);
        Ok(head)
    }

    #[cfg(test)]
    pub(crate) fn rebuilds(&self) -> usize {
        self.rebuilds
    }

    pub(crate) async fn publish(&self, state: &AppState, landed: &MainTip) {
        let version = landed.version();
        let incarnation = landed.incarnation();
        let views = landed.repo_config.views();
        for (view, tips) in &self.tips {
            let Some(ViewTip {
                head,
                repo: Some(repo),
                cached: None,
                ..
            }) = tips.iter().rev().find(|tip| tip.main == version)
            else {
                continue;
            };
            let Some(head_oid) = head.oid.clone() else {
                continue;
            };
            let labels = view_labels(views, view);
            let key = projection_cache_key_for_head(
                &incarnation,
                incarnation.repository_id(),
                &labels,
                Some(&head_oid),
            );
            let cache_root = state.repository_engine.cache_root().to_path_buf();
            let path = cache_root.join(format!("{key}.git"));
            let ready = path.clone();
            let verified = repo.clone();
            let installed = state
                .repository_engine
                .materialize_derived(
                    &incarnation,
                    GitDerivedCacheNamespace::Projection,
                    key.clone(),
                    &path,
                    move || projection_cache_is_ready(&ready),
                    move || async move {
                        crate::git::blocking::run(move || {
                            install_projection(&verified, &cache_root, &key, &head_oid)
                        })
                        .await
                    },
                )
                .await;
            if let Err(error) = installed {
                tracing::warn!(error = %error.operator_diagnostic(), view = %view, "failed to publish a verified projection");
            }
        }
    }

    fn latest_tip(&self, proposed: &MainTip, view: &ViewId) -> Option<usize> {
        self.tips
            .get(view)?
            .iter()
            .enumerate()
            .filter_map(|(index, tip)| Some((proposed.position(&tip.main)?, index)))
            .max()
            .map(|(_, index)| index)
    }

    async fn warm_tip(
        &mut self,
        state: &AppState,
        proposed: &MainTip,
        view: &ViewId,
        native_source_repo: &FsPath,
    ) -> Result<Warm, ApiError> {
        if let Some(index) = self.latest_tip(proposed, view) {
            match self
                .extend(state, proposed, view, index, native_source_repo)
                .await?
            {
                Warm::Missed => {}
                settled @ (Warm::Ready(_) | Warm::Damaged(_)) => return Ok(settled),
            }
        }
        let Some(tip) = persisted_tip(state, proposed, view).await? else {
            return Ok(Warm::Missed);
        };
        let tips = self.tips.entry(view.clone()).or_default();
        tips.push(tip);
        let index = tips.len() - 1;
        self.extend(state, proposed, view, index, native_source_repo)
            .await
    }

    async fn extend(
        &self,
        state: &AppState,
        proposed: &MainTip,
        view: &ViewId,
        index: usize,
        native_source_repo: &FsPath,
    ) -> Result<Warm, ApiError> {
        let tip = &self.tips[view][index];
        let folded = proposed
            .position(&tip.main)
            .ok_or_else(|| ApiError::internal_message("projection tip left its main line"))?;
        let delta = proposed.project_after(&tip.cursor, folded, view);
        let mut extended = ViewTip {
            main: proposed.version(),
            loaded_from: tip.loaded_from.clone(),
            cursor: delta.cursor,
            head: tip.head.clone(),
            repo: tip.repo.clone(),
            cached: tip.cached.clone(),
        };
        if !delta.projection.commits.is_empty() {
            let unloaded = extended.head.unloaded_directories(
                &projection_tree_ancestors(&delta.paths).map_err(ApiError::internal)?,
            );
            if !unloaded.is_empty() {
                let Some(trees) = stored_trees(state, proposed, view, tip, &unloaded).await? else {
                    return Ok(Warm::Missed);
                };
                if let Err(error) = extended.head.load(trees) {
                    return stored_tree_divergence(view, error).map(|()| Warm::Missed);
                }
            }
            if let Err(error) = extended.head.apply(&delta.projection.commits) {
                return stored_tree_divergence(view, error).map(|()| Warm::Missed);
            }
            let labels = view_labels(proposed.repo_config.views(), view);
            let state = state.clone();
            let root = self.root.clone();
            let native_source_repo = native_source_repo.to_path_buf();
            let repo_id = proposed.record.id.clone();
            let incarnation = proposed.incarnation();
            let base = tip.head.oid.is_some().then(|| tip.repo.clone()).flatten();
            let expected_head = extended.head.oid.clone();
            let cached = extended.cached.take();
            let built = crate::git::blocking::run(move || {
                let _cached = cached;
                extend_projection_repo(
                    &root.0,
                    &incarnation,
                    &labels,
                    ProjectionExtension {
                        repo_id: &repo_id,
                        base: base.as_deref(),
                        reused: &[],
                        appended: &delta.projection.commits,
                        expected_head,
                    },
                    Some(&native_source_repo),
                    |blob| source_content_bytes_from_repo(&state, blob, Some(&native_source_repo)),
                )
            })
            .await;
            match built {
                Ok(repo) => extended.repo = Some(repo),
                Err(error) => return Ok(Warm::Damaged(error)),
            }
        }
        Ok(match restore(native_source_repo, &extended).await {
            Ok(()) => Warm::Ready(Box::new(extended)),
            Err(error) => Warm::Damaged(error),
        })
    }

    async fn cold_tip(
        &mut self,
        state: &AppState,
        proposed: &MainTip,
        view: &ViewId,
        native_source_repo: &FsPath,
        prefix: ColdPrefix,
    ) -> Result<ViewTip, ApiError> {
        #[cfg(test)]
        {
            self.rebuilds += 1;
        }
        tracing::info!(view = %view, "rebuilding a merge projection from persisted history");
        let tip = self
            .rebuild(state, proposed, view, native_source_repo, prefix)
            .await?;
        restore(native_source_repo, &tip).await?;
        Ok(tip)
    }

    async fn discard(&mut self, state: &AppState, view: &ViewId) {
        let damaged = self
            .tips
            .remove(view)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|tip| tip.cached.map(|cached| cached.to_path_buf()))
            .collect::<BTreeSet<_>>();
        for path in damaged {
            evict_projection_cache(state, path).await;
        }
    }

    async fn rebuild(
        &self,
        state: &AppState,
        proposed: &MainTip,
        view: &ViewId,
        native_source_repo: &FsPath,
        prefix: ColdPrefix,
    ) -> Result<ViewTip, ApiError> {
        let incarnation = proposed.incarnation();
        let (persisted, source) = state
            .metadata
            .repositories()
            .merge_projection_source(&incarnation)
            .await?;
        let graph = proposed
            .graph_after(source.graph, &persisted)
            .map_err(main_moved)?;
        let sets = source.visibility_change_sets;
        let views = proposed.repo_config.views();
        let projection = project_graph(&graph, &sets, views, view);
        let mut head = ProjectionHead::default();
        let commit_oids = head
            .apply_each(&projection.commits)
            .map_err(ApiError::internal)?;
        let cursor = ProjectionCursor::start(initial_views(&sets, views)).advanced(
            &projection,
            &graph,
            &sets,
        );
        let labels = view_labels(views, view);
        let repo = {
            let state = state.clone();
            let root = self.root.clone();
            let native_source_repo = native_source_repo.to_path_buf();
            crate::git::blocking::run(move || {
                let identified = IdentifiedProjection {
                    projection: &projection,
                    commit_oids,
                };
                let (cache_root, prefix) = match prefix {
                    ColdPrefix::Cached => (
                        root.0.clone(),
                        cached_projection_prefix(
                            &state.repository_engine,
                            &incarnation,
                            &labels,
                            &identified,
                            Some(&root.0),
                        )?,
                    ),
                    ColdPrefix::Fresh => {
                        let attempt = PROJECTION_CACHE_ATTEMPT.fetch_add(1, Ordering::Relaxed);
                        let fresh = root.0.join(format!("fresh.{attempt}"));
                        std::fs::create_dir_all(&fresh).map_err(ApiError::internal)?;
                        (fresh, None)
                    }
                };
                projection_bare_repo_with_loader(
                    &cache_root,
                    &incarnation,
                    &labels,
                    &identified,
                    Some(&native_source_repo),
                    prefix,
                    |blob| source_content_bytes_from_repo(&state, blob, Some(&native_source_repo)),
                )
            })
            .await?
        };
        Ok(ViewTip {
            main: proposed.version(),
            loaded_from: None,
            cursor,
            head,
            repo: Some(repo),
            cached: None,
        })
    }
}

async fn restore(native_source_repo: &FsPath, tip: &ViewTip) -> Result<(), ApiError> {
    let (Some(_), Some(repo)) = (&tip.head.oid, &tip.repo) else {
        return Ok(());
    };
    let native_source_repo = native_source_repo.to_path_buf();
    let repo = repo.clone();
    crate::git::blocking::run(move || restore_view_main(&native_source_repo, &repo)).await
}

async fn stored_trees(
    state: &AppState,
    proposed: &MainTip,
    view: &ViewId,
    tip: &ViewTip,
    unloaded: &BTreeSet<String>,
) -> Result<Option<Vec<ProjectionTreeDirectory>>, ApiError> {
    let Some(loaded_from) = &tip.loaded_from else {
        return Ok(None);
    };
    let Some(stored) = state
        .metadata
        .repositories()
        .merge_projection(&proposed.incarnation(), view, unloaded)
        .await?
    else {
        return Ok(None);
    };
    if !proposed.lies_between(&stored.main, loaded_from, &tip.main) {
        tracing::info!(view = %view, "persisted projection moved outside the merge projection tip; reopening it");
        return Ok(None);
    }
    Ok(Some(stored.trees))
}

async fn persisted_tip(
    state: &AppState,
    proposed: &MainTip,
    view: &ViewId,
) -> Result<Option<ViewTip>, ApiError> {
    let incarnation = proposed.incarnation();
    let directories =
        projection_tree_ancestors(&proposed.changed_paths_after(0)).map_err(ApiError::internal)?;
    let Some(persisted) = state
        .metadata
        .repositories()
        .merge_projection(&incarnation, view, &directories)
        .await?
    else {
        return Ok(None);
    };
    proposed
        .position(&persisted.main)
        .ok_or_else(|| main_moved(MainMoved))?;
    let views = proposed.repo_config.views();
    if persisted.cursor.views != *views {
        return Ok(None);
    }
    let head = match ProjectionHead::resume(
        persisted.head_oid.clone(),
        persisted.root_tree_oid.as_deref(),
        persisted.trees,
    ) {
        Ok(head) => head,
        Err(error) => return stored_tree_divergence(view, error).map(|()| None),
    };
    let cached = match &persisted.head_oid {
        Some(head_oid) => {
            match intact_projection_repo(state, &incarnation, views, view, head_oid).await? {
                Some(cached) => Some(Arc::new(cached)),
                None => return Ok(None),
            }
        }
        None => None,
    };
    Ok(Some(ViewTip {
        main: persisted.main.clone(),
        loaded_from: Some(persisted.main),
        cursor: persisted.cursor,
        head,
        repo: cached.as_ref().map(|cached| cached.to_path_buf()),
        cached,
    }))
}

fn stored_tree_divergence(view: &ViewId, error: ProjectionIdentityError) -> Result<(), ApiError> {
    if error.is_stored_tree_mismatch() {
        tracing::warn!(view = %view, %error, "rebuilding a merge projection from history");
        Ok(())
    } else {
        Err(ApiError::internal(error))
    }
}

fn main_moved(error: MainMoved) -> ApiError {
    ApiError::conflict(format!("{error}; retry"))
}

fn install_projection(
    verified: &FsPath,
    cache_root: &FsPath,
    key: &str,
    head_oid: &str,
) -> Result<(), ApiError> {
    let attempt = PROJECTION_CACHE_ATTEMPT.fetch_add(1, Ordering::Relaxed);
    let temp = cache_root.join(format!("{key}.{}.{attempt}.tmp", std::process::id()));
    let path = cache_root.join(format!("{key}.git"));
    let installed = (|| -> Result<(), ApiError> {
        git_command_output(
            Command::new("git")
                .args(["clone", "--bare", "--local"])
                .arg(verified)
                .arg(&temp),
            None,
        )?;
        let main = format!("refs/heads/{}", scope_git::DEFAULT_GIT_BRANCH);
        for update in [
            vec!["update-ref", "-d", &main],
            vec!["update-ref", &main, head_oid],
        ] {
            git_command_output(
                Command::new("git").arg("--git-dir").arg(&temp).args(update),
                None,
            )?;
        }
        match std::fs::rename(&temp, &path) {
            Err(_) if projection_cache_is_ready(&path) => Ok(()),
            renamed => renamed.map_err(ApiError::internal),
        }
    })();
    crate::git::storage::discard_dir(&temp);
    installed
}
