use crate::{
    error::ApiError,
    git::{
        command::git_contains_commit,
        import::{ReceivePackUpdate, apply_receive_pack_update},
        projection_repo::VerifiedProjections,
    },
    state::AppState,
};
use scope_domain::{
    projection::project_graph,
    requests::{Request, lands_with_main},
};
use scope_postgres::db::{LandedRequestCandidate, MainContains};
use std::{collections::BTreeMap, path::Path};

#[tracing::instrument(skip_all, name = "use_case.git_receive.find_landed_requests", fields(scope.landed_request.count = tracing::field::Empty))]
pub(super) async fn landed_request_candidates(
    state: &AppState,
    owner: &str,
    repo_name: &str,
    staging_repo: &Path,
    update: &ReceivePackUpdate,
) -> Result<Vec<LandedRequestCandidate>, ApiError> {
    let repository_id = scope_domain::repository::repo_id(owner, repo_name);
    let candidates = state
        .metadata
        .requests()
        .requests_by_repo_id(&repository_id)
        .await?
        .into_iter()
        .filter(lands_with_main)
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let merged_pull_requests = state
        .metadata
        .requests()
        .merged_github_pull_requests(&repository_id)
        .await?;
    let candidates = candidates
        .into_iter()
        .map(|request| {
            let merge_commit_oid = merged_pull_requests
                .iter()
                .filter(|pull_request| pull_request.request_id == request.id)
                .find_map(|pull_request| pull_request.merge_of(&request))
                .map(|merge| merge.merge_commit_oid.clone());
            (request, merge_commit_oid)
        })
        .collect();
    let path = staging_repo.to_path_buf();
    let main_oid_for_scan = update.head_oid.clone();
    let mut landed = crate::git::blocking::run(move || {
        requests_carried_by(&path, &main_oid_for_scan, candidates)
    })
    .await?;
    if landed.is_empty() {
        return Ok(landed);
    }
    let committed = state
        .metadata
        .repositories()
        .repository(owner, repo_name)
        .await?
        .ok_or_else(|| ApiError::not_found("repo not found"))?;
    if let Some(previous_main_oid) = committed
        .git_head
        .as_ref()
        .map(|head| head.head_oid.clone())
    {
        let path = staging_repo.to_path_buf();
        landed = crate::git::blocking::run(move || {
            record_landing_bases(&path, &previous_main_oid, landed)
        })
        .await?;
    }
    let incarnation = committed.incarnation();
    let mut proposed_repo = committed.clone();
    let mut proposed_update = update.clone();
    proposed_update.previous_config = Some(proposed_repo.repo_config.clone());
    apply_receive_pack_update(&mut proposed_repo, proposed_update)?;
    let mut view_heads = BTreeMap::new();
    let mut verified = VerifiedProjections::create(state)?;
    for candidate in &mut landed {
        let parent = state
            .metadata
            .requests()
            .request_by_id(&candidate.request_id)
            .await?
            .ok_or_else(|| ApiError::conflict("landed request changed during preparation"))?;
        if parent.head_oid() != Some(candidate.head_oid.as_str()) {
            return Err(ApiError::conflict(
                "landed request changed during preparation",
            ));
        }
        if candidate.main_contains != MainContains::RequestHead {
            restore_squashed_parent_head(state, &incarnation, &parent, staging_repo).await?;
        }
        if &parent.view != proposed_repo.repo_config.views().full()
            && !view_heads.contains_key(&parent.view)
        {
            let projection = project_graph(
                &proposed_repo.graph,
                &proposed_repo.visibility_change_sets,
                proposed_repo.repo_config.views(),
                &parent.view,
            );
            let head = verified
                .verify_and_restore(state, &committed, projection, staging_repo)
                .await?;
            view_heads.insert(parent.view.clone(), head);
        }
        candidate.stack_children = crate::use_cases::request_stack_landing::prepare_stack_landing(
            state,
            &incarnation,
            &parent,
            state
                .metadata
                .requests()
                .request_stack_children(&parent.id)
                .await?,
            staging_repo,
            &update.head_oid,
            view_heads.get(&parent.view).and_then(Option::as_deref),
        )
        .await?;
    }
    tracing::Span::current().record("scope.landed_request.count", landed.len());
    Ok(landed)
}

async fn restore_squashed_parent_head(
    state: &AppState,
    incarnation: &scope_domain::repository::RepositoryIncarnation,
    parent: &Request,
    staging_repo: &Path,
) -> Result<(), ApiError> {
    let requests = state.metadata.requests();
    if requests
        .request_stack_children(&parent.id)
        .await?
        .is_empty()
    {
        return Ok(());
    }
    let revision = requests
        .latest_request_revision(&parent.id)
        .await?
        .ok_or_else(|| ApiError::conflict("landed request changed during preparation"))?;
    crate::use_cases::request_base_publication::restore_request_objects(
        state,
        incarnation,
        parent,
        &revision,
        staging_repo,
    )
    .await
}

fn requests_carried_by(
    repo: &Path,
    main_oid: &str,
    candidates: Vec<(Request, Option<String>)>,
) -> Result<Vec<LandedRequestCandidate>, ApiError> {
    let mut landed = Vec::new();
    for (request, merge_commit_oid) in candidates {
        let Some(head_oid) = request.head_oid().map(str::to_string) else {
            continue;
        };
        let carries =
            |commit: &str, action: &str| git_contains_commit(repo, commit, main_oid, action);
        let main_contains = if carries(&head_oid, "checking whether main carries a request head")? {
            MainContains::RequestHead
        } else {
            match merge_commit_oid {
                Some(commit)
                    if carries(
                        &commit,
                        "checking whether main carries a merged pull request",
                    )? =>
                {
                    MainContains::GitHubMergeCommit(commit)
                }
                _ => continue,
            }
        };
        landed.push(LandedRequestCandidate {
            request_id: request.id,
            head_oid,
            stack_children: Vec::new(),
            main_contains,
            onto_main_oid: None,
        });
    }
    Ok(landed)
}

fn record_landing_bases(
    repo: &Path,
    previous_main_oid: &str,
    mut landed: Vec<LandedRequestCandidate>,
) -> Result<Vec<LandedRequestCandidate>, ApiError> {
    for candidate in &mut landed {
        let landed_commit = match &candidate.main_contains {
            MainContains::RequestHead => &candidate.head_oid,
            MainContains::GitHubMergeCommit(commit) => commit,
        };
        let already_on_main = git_contains_commit(
            repo,
            landed_commit,
            previous_main_oid,
            "checking whether main already carried a landed request",
        )?;
        candidate.onto_main_oid = (!already_on_main).then(|| previous_main_oid.to_owned());
    }
    Ok(landed)
}
