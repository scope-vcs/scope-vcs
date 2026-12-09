use super::{Claim, Flow, take_step};
use crate::{github::GitHubApp, state::AppState, use_cases::github::pushes::JobFailure};
use scope_domain::{
    github::connection::GitHubConnection,
    requests::{
        GITHUB_MERGE_PENDING_MESSAGE, GitHubBranch, GitHubHeadRead, GitHubMainContainment,
        GitHubMergeOutlook, GitHubPullRequest, Request,
    },
};

pub(super) async fn settle(
    state: &AppState,
    app: &GitHubApp,
    claim: &Claim<'_>,
    carrier: &mut GitHubPullRequest,
    connection: Option<&GitHubConnection>,
    github_head: &str,
    now_unix: u64,
) -> Result<Flow, JobFailure> {
    let Some(request) = state
        .metadata
        .requests()
        .request_by_id(&carrier.request_id)
        .await?
        .filter(|request| carrier.awaits_github_merge(request, connection))
    else {
        return Ok(Flow::Continue);
    };
    let head = GitHubHeadRead {
        carries_request_head: carries_request_head(state, &request, github_head).await?,
        scope_push_pending: state
            .metadata
            .requests()
            .github_branch_push_pending(&request.id)
            .await?,
        github_main: github_main_containment(app, carrier, github_head).await,
    };
    let review_bots = connection
        .map(|connection| connection.review_bots.clone())
        .unwrap_or_default();
    match carrier.github_merge_outlook(&request, connection, head, now_unix) {
        Some(GitHubMergeOutlook::Pending {
            retarget,
            recheck_at_unix,
        }) => {
            if let Some(retarget) = retarget {
                take_step(app, claim, carrier, retarget, &review_bots, None).await?;
            }
            Err(JobFailure::AwaitingGitHub {
                error: GITHUB_MERGE_PENDING_MESSAGE.to_string(),
                recheck_at_unix,
            })
        }
        Some(GitHubMergeOutlook::Never { close }) => {
            if claim.holds().await? {
                take_step(app, claim, carrier, close, &review_bots, None).await?;
            }
            Ok(Flow::Stop)
        }
        None => Ok(Flow::Continue),
    }
}

async fn carries_request_head(
    state: &AppState,
    request: &Request,
    github_head: &str,
) -> Result<bool, JobFailure> {
    let Some(head_oid) = request.head_oid() else {
        return Ok(false);
    };
    if head_oid == github_head {
        return Ok(true);
    }
    let evaluation = state
        .metadata
        .requests()
        .request_check_evaluation(&request.id, head_oid)
        .await?;
    Ok(evaluation.is_some_and(|evaluation| {
        !evaluation.tests_check_commit() && evaluation.tested_oid == github_head
    }))
}

async fn github_main_containment(
    app: &GitHubApp,
    carrier: &GitHubPullRequest,
    head: &str,
) -> GitHubMainContainment {
    let destination = &carrier.destination;
    match app
        .branch_contains(
            destination.installation_id,
            &destination.github_full_name,
            &GitHubBranch::Main.name(),
            head,
        )
        .await
    {
        Ok(true) => GitHubMainContainment::Contains,
        Ok(false) => GitHubMainContainment::Lacks,
        Err(_) => GitHubMainContainment::Unknown,
    }
}
