use super::{Claim, Flow, take_step};
use crate::{
    git::command::git_contains_commit, github::GitHubApp, state::AppState,
    use_cases::github::pushes::JobFailure,
};
use scope_domain::{
    github::connection::GitHubConnection,
    requests::{
        GITHUB_MERGE_PENDING_MESSAGE, GitHubHeadRead, GitHubMergeOutlook, GitHubPullRequest,
        Request,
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
        scope_push_pending: state
            .metadata
            .requests()
            .github_branch_push_pending(&request.id)
            .await?,
        in_scope_main: head_in_scope_main(state, &request, github_head).await?,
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

async fn head_in_scope_main(
    state: &AppState,
    request: &Request,
    head: &str,
) -> Result<bool, JobFailure> {
    if request.head_oid() == Some(head) {
        return Ok(true);
    }
    let Some(incarnation) = state.repository_incarnation(&request.repo_id).await? else {
        return Ok(false);
    };
    let Some(main) = state
        .metadata
        .repositories()
        .repository_content_source(&incarnation)
        .await?
    else {
        return Ok(false);
    };
    let repo = state
        .repository_engine
        .materialize_repository(state, &incarnation, &main)
        .await?;
    let head = head.to_string();
    Ok(crate::git::blocking::run(move || {
        git_contains_commit(
            repo.as_ref(),
            &head,
            &main.head_oid,
            "checking whether main carries a pull request's head",
        )
    })
    .await?)
}
