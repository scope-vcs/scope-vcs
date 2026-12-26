use super::*;
use scope_domain::git_commit::pushed_message;

fn is_same_revision(repo: &GitRepo, sent: &str, fetched: &str) -> bool {
    let revision = |oid: &str| -> anyhow::Result<(String, String)> {
        let shown = git_output_in_repo(repo, &["show", "--no-patch", "--format=%B", oid])?;
        let message = String::from_utf8(shown.stdout)?;
        Ok((tree_oid(repo, oid)?, pushed_message(&message).to_string()))
    };
    revision(sent).is_ok_and(|sent| revision(fetched).is_ok_and(|fetched| fetched == sent))
}

pub(super) fn landed_without_reply(
    repo: &GitRepo,
    api: ApiSession<'_>,
    (context, request): (&local::RequestContext, &RequestSummaryResponse),
    (sent, replaced_head): (&str, &str),
    error: &anyhow::Error,
) -> bool {
    let server_unreachable = error
        .downcast_ref::<CliError>()
        .is_some_and(|error| error.response().retryable);
    if server_unreachable {
        return false;
    }
    let landed = || -> anyhow::Result<bool> {
        let now = get_request(api, api_target(context, &request.id))?.request;
        let change = change::request_change(&now)?;
        if change.head_oid.as_str() == replaced_head {
            return Ok(false);
        }
        let tip = fetch_request(repo, context, &now.view, &change.branch_name, api.bearer)?;
        Ok(tip.is_some_and(|tip| is_same_revision(repo, sent, &tip)))
    };
    landed().unwrap_or(false)
}

pub(super) fn recover_unconfirmed_push(
    repo: &GitRepo,
    branch: &str,
    server_head: &str,
    fetched: &str,
) -> anyhow::Result<()> {
    if let Some(sent) = branch_config_value(repo, branch, SENDING_KEY)?
        && is_same_revision(repo, &sent, fetched)
    {
        set_branch_config_value(repo, branch, PUSHED_KEY, &sent)?;
        set_branch_config_value(repo, branch, REVISION_KEY, server_head)?;
    }
    Ok(())
}

pub(super) fn unchanged_since_last_push(
    repo: &GitRepo,
    branch: &str,
    (listed_head, fresh_head): (&str, &str),
    fetched: Option<&str>,
) -> anyhow::Result<bool> {
    if let Some(seen) = branch_config_value(repo, branch, REVISION_KEY)? {
        return Ok(seen == fresh_head);
    }
    let pushed = branch_config_value(repo, branch, PUSHED_KEY)?;
    let tip_is_ours = match (&pushed, fetched) {
        (Some(pushed), Some(fetched)) => is_same_revision(repo, pushed, fetched),
        _ => true,
    };
    Ok(listed_head == fresh_head && tip_is_ours)
}
