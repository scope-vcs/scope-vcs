use super::{
    PreparedRequestMerge, RequestMergeFailure,
    tree::{MergeMainFailure, merge_main_oid_for_execution},
};
use crate::after_commit::AfterCommit;
use crate::{
    error::ApiError,
    git::{
        cache::GitRepoHandle,
        command::run_git,
        import::{PreparedReceivePackUpdate, ReviewTarget, reviewed_merge_update},
        projection_repo::VerifiedProjections,
        repository_git::RepositoryGit,
        request_ref_view_safety::{RequestView, validate_view_request_merge_range},
        request_refs::{RequestViewBases, attach_request_refs_from_pool},
        staging::create_seeded_receive_pack_staging_repo,
        storage::remove_dir_if_exists,
    },
    persistence::unix_now,
    repo_events::RepoChangeReason,
    state::AppState,
};
use scope_domain::{
    repo_actions::reviewed_update_domain_error,
    repository::{main_tip::MainTip, updates::RequestMergeOrigin},
    requests::{Request, canonical_request_ref},
    views::{ViewId, Views},
};
use scope_git::DEFAULT_GIT_BRANCH;
use std::{collections::BTreeMap, path::PathBuf};

pub(super) struct MergeStaging {
    path: PathBuf,
    projections: VerifiedProjections,
    committed: MainTip,
    leases: Vec<GitRepoHandle>,
}

impl MergeStaging {
    pub(super) async fn open(state: &AppState, repo: &MainTip) -> Result<Self, ApiError> {
        let current = repo
            .git_head
            .as_ref()
            .ok_or_else(|| ApiError::conflict("repo has no accepted Git head"))?;
        let base_repo = state
            .repository_engine
            .materialize_repository(state, &repo.incarnation(), current)
            .await?;
        let projections = VerifiedProjections::create(state)?;
        let state = state.clone();
        let incarnation = repo.incarnation();
        let seed = base_repo.to_path_buf();
        let path = crate::git::blocking::run(move || {
            create_seeded_receive_pack_staging_repo(&state, &incarnation, &seed)
        })
        .await?;
        Ok(Self {
            path,
            projections,
            committed: repo.clone(),
            leases: vec![base_repo],
        })
    }

    pub(super) fn committed(&self) -> &MainTip {
        &self.committed
    }

    pub(super) async fn landed(&mut self, state: &AppState, committed: MainTip) {
        self.projections.publish(state, &committed).await;
        self.committed = committed;
    }

    #[cfg(test)]
    pub(super) fn projection_rebuilds(&self) -> usize {
        self.projections.rebuilds()
    }

    pub(super) fn close(self) -> Result<(), ApiError> {
        remove_dir_if_exists(&self.path)
    }
}

pub(super) struct MergeAuthor<'a> {
    pub(super) owner: &'a str,
    pub(super) repo_name: &'a str,
    pub(super) actor_user_id: &'a str,
}

pub(super) async fn prepare_merge_on(
    state: &AppState,
    author: MergeAuthor<'_>,
    base: &MainTip,
    staging: &mut MergeStaging,
    request: &Request,
) -> Result<(PreparedRequestMerge, MainTip), RequestMergeFailure> {
    let staging_repo = &staging.path.clone();
    let change = request.change().map_err(ApiError::from)?;
    let current = base.git_head.as_ref().ok_or_else(|| {
        RequestMergeFailure::Other(ApiError::conflict("repo has no accepted Git head"))
    })?;
    let mut phases = MergePhases::start();
    let expected_merge_evidence = state
        .metadata
        .requests()
        .request_merge_evidence(
            &request.id,
            &change.head_oid,
            change.base_version,
            change.base.review_base_oid(),
        )
        .await?;
    let attached = attach_request_refs_from_pool(
        state,
        &base.incarnation(),
        &base.repo_config,
        author.actor_user_id,
        (Vec::new(), vec![request.clone()]),
        staging_repo,
        RequestViewBases::new(),
    )
    .await
    .map_err(|error| {
        if error.kind == crate::error::ErrorKind::NotFound {
            RequestMergeFailure::RequestBranchMissing(error)
        } else {
            RequestMergeFailure::from(error)
        }
    })?;
    staging.leases.extend(attached.leases);
    phases.mark("attach");
    let views = base.repo_config.views();
    let (origin, merge_base_oid) = if &request.view == views.full() {
        (
            RequestMergeOrigin::Canonical {
                request_id: request.id.clone(),
                request_head_oid: change.head_oid.clone(),
            },
            change.base.review_base_oid().to_string(),
        )
    } else {
        let git = RepositoryGit::of_main(base);
        let validated = validate_view_request_merge_range(
            RequestView::new(&git, views, &request.view),
            &base.repo_config,
            state,
            staging_repo,
            &change.head_oid,
        )
        .await
        .map_err(RequestMergeFailure::view_range)?;
        let merge_base_oid = validated.base_oid.clone();
        (
            RequestMergeOrigin::View {
                request_id: request.id.clone(),
                view: request.view.clone(),
                base_oid: validated.base_oid,
                parent_oids: validated.parent_oids,
                request_head_oid: change.head_oid.clone(),
                commits: validated.commits,
            },
            merge_base_oid,
        )
    };
    let merged_main_oid = merge_main_oid_for_execution(
        staging_repo,
        &merge_base_oid,
        &current.head_oid,
        &change.head_oid,
        &change.branch_name,
    )
    .map_err(|failure| match failure {
        MergeMainFailure::Conflict(error) => RequestMergeFailure::MergeConflict(error),
        MergeMainFailure::Other(error) => RequestMergeFailure::from(error),
    })?;
    phases.mark("merge_tree");
    run_git(
        Some(staging_repo),
        &[
            "update-ref",
            &format!("refs/heads/{DEFAULT_GIT_BRANCH}"),
            &merged_main_oid,
        ],
        "updating prepared merge main",
    )?;
    run_git(
        Some(staging_repo),
        &[
            "update-ref",
            "-d",
            &canonical_request_ref(&change.branch_name),
        ],
        "removing prepared request branch",
    )?;
    let PreparedReceivePackUpdate {
        update,
        staged_pack,
    } = reviewed_merge_update(
        state,
        ReviewTarget {
            owner: author.owner,
            repo_name: author.repo_name,
            staging_repo,
            author_id: author.actor_user_id,
        },
        base,
    )
    .await?;
    phases.mark("update");
    let landed = async {
        let mut proposed = base.clone();
        learn_merged_paths(state, &mut proposed, &update).await?;
        proposed
            .accept_request_merge(update.clone().into_reviewed_update(), origin.clone())
            .map_err(reviewed_update_domain_error)
            .map_err(ApiError::from)?;
        let view_head = if &request.view == views.full() {
            None
        } else {
            preflight_projections(
                state,
                &proposed,
                staging,
                merge_preflight_views(proposed.repo_config.views(), &request.view),
            )
            .await?
            .remove(&request.view)
            .flatten()
        };
        phases.mark("preflight");
        let stack_children = crate::use_cases::request_stack_landing::prepare_stack_landing(
            state,
            &base.incarnation(),
            request,
            state
                .metadata
                .requests()
                .request_stack_children(&request.id)
                .await?,
            staging_repo,
            &merged_main_oid,
            view_head.as_deref(),
        )
        .await?;
        phases.mark("stack");
        Ok::<_, ApiError>((proposed, stack_children))
    }
    .await;
    let (proposed, stack_children) = match landed {
        Ok(landed) => landed,
        Err(error) => {
            staged_pack.discard(state, &base.record.id).await;
            return Err(error.into());
        }
    };
    tracing::info!(request_id = %request.id, phases = %phases, "request merge prepared");
    Ok((
        PreparedRequestMerge {
            stack_children,
            repository_id: base.record.id.clone(),
            repository_incarnation: base.incarnation(),
            expected_git_frontier: current.frontier(),
            expected_repo_change_version: base.record.change_version,
            prepared_request_head_oid: change.head_oid.clone(),
            expected_merge_evidence,
            origin,
            landing_file_mutation: update.landing_file_mutation.clone(),
            update,
            staged_pack,
        },
        proposed,
    ))
}

async fn learn_merged_paths(
    state: &AppState,
    proposed: &mut MainTip,
    update: &crate::git::import::ReceivePackUpdate,
) -> Result<(), ApiError> {
    let unknown = proposed.unknown_paths(update.changes.iter().map(|change| &change.path));
    if unknown.is_empty() {
        return Ok(());
    }
    let loaded = state
        .metadata
        .repositories()
        .merge_live_files(&proposed.incarnation(), &unknown)
        .await?;
    proposed
        .learn(&loaded.main, &unknown, loaded.files, loaded.rules)
        .map_err(|moved| ApiError::conflict(format!("{moved}; retry")))
}

pub(super) async fn preflight_anyone_views(
    state: &AppState,
    proposed: &MainTip,
    staging: &mut MergeStaging,
) -> Result<BTreeMap<ViewId, Option<String>>, ApiError> {
    let views = proposed.repo_config.views();
    preflight_projections(
        state,
        proposed,
        staging,
        views.anyone().into_iter().collect(),
    )
    .await
}

async fn preflight_projections(
    state: &AppState,
    proposed: &MainTip,
    staging: &mut MergeStaging,
    preflight_views: Vec<&ViewId>,
) -> Result<BTreeMap<ViewId, Option<String>>, ApiError> {
    let mut heads = BTreeMap::new();
    for view in preflight_views {
        let head = staging
            .projections
            .verify_merge(state, proposed, view, &staging.path)
            .await?;
        heads.insert(view.clone(), head);
    }
    Ok(heads)
}

fn merge_preflight_views<'a>(views: &'a Views, request_view: &'a ViewId) -> Vec<&'a ViewId> {
    let mut preflight = views.anyone().into_iter().collect::<Vec<_>>();
    if request_view != views.full() && !preflight.contains(&request_view) {
        preflight.push(request_view);
    }
    preflight
}

pub(super) async fn record_integration_conflict(
    state: &AppState,
    committed: &MainTip,
    actor_user_id: &str,
    request: &Request,
) -> Result<(), ApiError> {
    let Some(current) = committed.git_head.as_ref() else {
        return Ok(());
    };
    let change = request.change()?;
    match state
        .metadata
        .requests()
        .mark_request_integration_conflict(
            &request.id,
            actor_user_id,
            &change.head_oid,
            change.base_version,
            &current.head_oid,
            unix_now()?,
        )
        .await
    {
        Ok((_, stopped_auto_merges)) => {
            crate::use_cases::request_auto_merge::after_auto_merges_stopped(
                state,
                stopped_auto_merges,
            );
            state.after_commit([AfterCommit::request_summary(
                &committed.incarnation(),
                RepoChangeReason::RequestStackUpdated,
            )]);
            Ok(())
        }
        Err(error) if error.kind == scope_postgres::error::PostgresErrorKind::Conflict => Ok(()),
        Err(error) => Err(error.into()),
    }
}

struct MergePhases {
    last: std::time::Instant,
    elapsed: Vec<(&'static str, u128)>,
}

impl MergePhases {
    fn start() -> Self {
        Self {
            last: std::time::Instant::now(),
            elapsed: Vec::new(),
        }
    }

    fn mark(&mut self, phase: &'static str) {
        let now = std::time::Instant::now();
        self.elapsed
            .push((phase, now.duration_since(self.last).as_millis()));
        self.last = now;
    }
}

impl std::fmt::Display for MergePhases {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (index, (phase, millis)) in self.elapsed.iter().enumerate() {
            if index > 0 {
                formatter.write_str(" ")?;
            }
            write!(formatter, "{phase}={millis}ms")?;
        }
        Ok(())
    }
}
