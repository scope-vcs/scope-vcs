use crate::db::{
    GeneratedIdKind, RequestStackChildFacts, entities,
    generated_ids::generate_id,
    github,
    repository_access::repository_access,
    request_auto_merge::{
        automatic_event_id, lock_active_intent_for_request, persist_existing_auto_merge_mutation,
    },
    request_lifecycle_effects::persist_lifecycle_mutation,
    request_links,
    request_rows::request_by_id,
    request_stack,
};
use crate::error::PostgresError;
use scope_domain::requests::{
    GitHubMergeLanding, GitHubMergeMainCheck, MainAdvanceKind, MergeRequestInput,
    MergeRequestLanding, RequestMainPushCompletion, RequestViewer, StoppedAutoMergeIntent,
    fulfill_request_auto_merge, lands_with_main, merge_request, request_main_push_completion,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction, Statement};

#[derive(Clone, Debug)]
pub struct LandedRequestCandidate {
    pub stack_children: Vec<RequestStackChildFacts>,
    pub request_id: String,
    pub head_oid: String,
    pub main_contains: MainContains,
    pub onto_main_oid: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MainContains {
    RequestHead,
    GitHubMergeCommit(String),
}

#[derive(Clone, Debug)]
pub struct LandedRequestCompletion {
    pub actor_user_id: String,
    pub candidates: Vec<LandedRequestCandidate>,
}

pub(in crate::db) async fn complete_main_push(
    tx: &DatabaseTransaction,
    repo_id: &str,
    main_oid: &str,
    completion: LandedRequestCompletion,
    now_unix: u64,
    stopped: &mut Vec<StoppedAutoMergeIntent>,
) -> Result<usize, PostgresError> {
    let advanced_by_user_id = completion.actor_user_id.clone();
    let kind = MainAdvanceKind::Push;
    let completed =
        complete_landed_requests(tx, repo_id, main_oid, kind, completion, now_unix, stopped)
            .await?;
    record_main_advance(tx, repo_id, &advanced_by_user_id, kind, now_unix).await?;
    Ok(completed)
}

pub(super) async fn record_main_advance(
    tx: &DatabaseTransaction,
    repo_id: &str,
    advanced_by_user_id: &str,
    kind: MainAdvanceKind,
    now_unix: u64,
) -> Result<(), PostgresError> {
    tx.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE scope_git_heads SET main_advanced_by_user_id = $2, main_advance_kind = $3
         WHERE repo_id = $1 AND NOT EXISTS (
           SELECT 1 FROM scope_repositories repo WHERE repo.id = $1 AND repo.vcs_backend = 'native'
         )",
        [
            repo_id.into(),
            advanced_by_user_id.into(),
            entities::encode_enum(kind)?.into(),
        ],
    ))
    .await?;
    github::pull_requests::requeue_merged_carriers_of_open_requests(tx, repo_id, now_unix).await
}

pub(in crate::db) struct MainAdvance {
    pub main_oid: String,
    pub advanced_by_user_id: Option<String>,
    pub kind: MainAdvanceKind,
}

pub(in crate::db) async fn latest_main_advance(
    tx: &DatabaseTransaction,
    repo_id: &str,
) -> Result<Option<MainAdvance>, PostgresError> {
    tx.query_one_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT head.head_oid, head.main_advanced_by_user_id, head.main_advance_kind
         FROM scope_git_heads head JOIN scope_repositories repo ON repo.id = head.repo_id
         WHERE head.repo_id = $1 AND repo.vcs_backend <> 'native'",
        [repo_id.into()],
    ))
    .await?
    .map(|head| {
        Ok(MainAdvance {
            main_oid: head.try_get("", "head_oid")?,
            advanced_by_user_id: head.try_get("", "main_advanced_by_user_id")?,
            kind: entities::decode_enum(head.try_get("", "main_advance_kind")?)?,
        })
    })
    .transpose()
}

pub(in crate::db) async fn land_request_merged_on_github(
    tx: &DatabaseTransaction,
    request_id: &str,
    main: MainAdvance,
    merge: &GitHubMergeMainCheck,
    stack_children: Vec<RequestStackChildFacts>,
    now_unix: u64,
    stopped: &mut Vec<StoppedAutoMergeIntent>,
) -> Result<bool, PostgresError> {
    let (Some(request), Some(actor_user_id)) = (
        request_by_id(tx, request_id).await?,
        main.advanced_by_user_id,
    ) else {
        return Ok(false);
    };
    let completed = complete_landed_requests(
        tx,
        &request.repo_id,
        &main.main_oid,
        main.kind,
        LandedRequestCompletion {
            actor_user_id,
            candidates: vec![LandedRequestCandidate {
                stack_children,
                head_oid: request.change()?.head_oid.clone(),
                request_id: request.id,
                main_contains: MainContains::GitHubMergeCommit(merge.merge_commit_oid.clone()),
                onto_main_oid: merge.onto_main_oid.clone(),
            }],
        },
        now_unix,
        stopped,
    )
    .await?;
    Ok(completed == 1)
}

pub(in crate::db) async fn complete_landed_requests(
    tx: &DatabaseTransaction,
    repo_id: &str,
    main_oid: &str,
    advance_kind: MainAdvanceKind,
    completion: LandedRequestCompletion,
    now_unix: u64,
    stopped: &mut Vec<StoppedAutoMergeIntent>,
) -> Result<usize, PostgresError> {
    if completion.candidates.is_empty() {
        return Ok(0);
    }
    let repo = repository_access(tx, repo_id, Some(&completion.actor_user_id))
        .await?
        .ok_or_else(|| PostgresError::not_found("repo not found"))?;
    let viewer = RequestViewer::new(repo.access.clone(), Some(&completion.actor_user_id), false);
    let mut ordered = Vec::with_capacity(completion.candidates.len());
    for candidate in completion.candidates {
        let depth = request_by_id(tx, &candidate.request_id)
            .await?
            .and_then(|request| request.change)
            .map(|change| change.stack_depth)
            .unwrap_or_default();
        ordered.push((depth, candidate.request_id.clone(), candidate));
    }
    let landing = ordered
        .iter()
        .map(|(_, id, _)| id.as_str())
        .collect::<Vec<_>>();
    request_stack::lock_graphs(tx, repo_id, &landing).await?;
    ordered.sort_by(|left, right| (&left.0, &left.1).cmp(&(&right.0, &right.1)));
    let connection = github::connections::repository_github_connection(tx, repo_id).await?;
    let mut completed = 0;
    for (_, _, candidate) in ordered {
        let Some(observed) = request_by_id(tx, &candidate.request_id)
            .await?
            .filter(|request| request.repo_id == repo_id)
        else {
            continue;
        };
        let request = request_stack::lock_graph(tx, &observed, None).await?;
        if request.repo_id != repo_id
            || !lands_with_main(&request)
            || request.head_oid() != Some(candidate.head_oid.as_str())
        {
            continue;
        }
        if advance_kind
            .landing_gate(repo.record.lifecycle_state, &request, &viewer, &repo.views)
            .authority()
            .is_none()
        {
            continue;
        }
        let pull_request;
        let landing = match &candidate.main_contains {
            MainContains::RequestHead => MergeRequestLanding::ContainingMain {
                contains_request_head: true,
            },
            MainContains::GitHubMergeCommit(commit_in_main) => {
                pull_request = github::pull_requests::github_pull_request(tx, &request.id).await?;
                let merge = GitHubMergeLanding {
                    connection: connection.as_ref(),
                    pull_request: pull_request.as_ref(),
                    commit_in_main,
                };
                if !merge.lands(&request) {
                    continue;
                }
                MergeRequestLanding::GitHubMerge(merge)
            }
        };
        if request_main_push_completion(&request, landing)?
            == RequestMainPushCompletion::DeferUntilParentLands
        {
            continue;
        }
        let active_auto_merge = lock_active_intent_for_request(tx, &request.id).await?;
        let mutation = merge_request(
            &request,
            MergeRequestInput {
                request_id: candidate.request_id,
                actor_user_id: completion.actor_user_id.clone(),
                actor_is_maintainer: repo.access.is_maintainer(),
                landing,
                merged_head_oid: candidate.head_oid,
                merged_main_oid: main_oid.to_string(),
                merged_onto_main_oid: candidate.onto_main_oid,
                merged_event_id: generate_id(GeneratedIdKind::RequestMergedEvent)?,
                now_unix,
            },
        )?;
        persist_lifecycle_mutation(tx, &mutation.request, &mutation.events).await?;
        request_links::close_requests_resolved_by_merge(
            tx,
            &mutation.request,
            &repo.views,
            now_unix,
        )
        .await?;
        if let Some(stored) = active_auto_merge {
            let fulfilled = fulfill_request_auto_merge(
                &mutation.request,
                &stored.intent,
                main_oid.to_string(),
                automatic_event_id("fulfilled", &stored.intent.id),
                now_unix,
            )?;
            persist_existing_auto_merge_mutation(tx, stored.model, &fulfilled).await?;
        }
        request_stack::retarget_children(
            tx,
            &mutation.request,
            &candidate.stack_children,
            &repo.views,
            now_unix,
            stopped,
        )
        .await?;
        completed += 1;
    }
    Ok(completed)
}
