use super::unconfirmed::{landed_without_reply, unchanged_since_last_push};
use super::*;
use crate::{
    git_repo::write_commit_object,
    push::{SPLIT_REQUEST, refuse_unstorable_push},
};
use scope_domain::git_commit::pruned_revision_commit;

pub(super) fn record_seen(repo: &GitRepo, branch: &str, revision: &str) -> anyhow::Result<()> {
    set_branch_config_value(repo, branch, REVISION_KEY, revision)?;
    set_branch_config_value(repo, branch, SEEN_KEY, revision)
}

fn unseen_revision(context: &local::RequestContext, view: &ViewId, name: &str) -> anyhow::Error {
    let url = view_url(context, view);
    CliError::conflict(format!(
        "Git no longer serves this request's last revision, and this branch has no record of having seen it, so it may hold someone else's work. To replace it anyway, run: git push --force {url} HEAD:refs/requests/{name}"
    ))
    .into()
}

pub(super) fn push_ref(
    repo: &GitRepo,
    api: ApiSession<'_>,
    (context, request): (&local::RequestContext, &RequestSummaryResponse),
    (branch, head, fork): (&str, &str, &str),
    (fetched_tip, headers): (Option<String>, &[String]),
) -> anyhow::Result<PushedState> {
    let max_bytes = context.repo.max_push_bytes;
    refuse_unstorable_push(repo, max_bytes, (Some(fork), head), SPLIT_REQUEST)?;
    let change = change::request_change(request)?;
    let name = &change.branch_name;
    let first_push_onto_main = change.pushed_at_unix.is_none()
        && matches!(change.base, RequestBase::Main { .. })
        && headers.is_empty();
    let had_tip = fetched_tip.is_some();
    let fetched = if had_tip || first_push_onto_main {
        fetched_tip
    } else {
        fetch_request(repo, context, &request.view, name, api.bearer)?
    };
    let server_head = change.head_oid.as_str();
    if let Some(tip) = &fetched {
        recover_unconfirmed_push(repo, branch, server_head, tip)?;
    }
    let fresh = get_request(api, api_target(context, &request.id))?.request;
    let fresh_head = change::request_change(&fresh)?.head_oid.as_str();
    let hides_revision = fetched.is_none() && change.pushed_at_unix.is_some();
    if !unchanged_since_last_push(repo, branch, (server_head, fresh_head), fetched.as_deref())? {
        if !hides_revision {
            return Err(local::request_moved_on_server().into());
        }
        set_branch_config_value(repo, branch, SENDING_KEY, head)?;
        return Err(unseen_revision(context, &request.view, name));
    }
    let saw_revision = branch_config_value(repo, branch, SEEN_KEY)?.as_deref() == Some(fresh_head);
    if saw_revision || !hides_revision {
        set_branch_config_value(repo, branch, REVISION_KEY, fresh_head)?;
    }
    set_branch_config_value(repo, branch, SENDING_KEY, head)?;
    let replace = |expected: &str| {
        push_head_to_ref_with_bearer(
            &view_url(context, &request.view),
            head,
            &format!("refs/requests/{name}"),
            expected,
            api.bearer,
            headers,
        )
    };
    let mut pushed = replace(fetched.as_deref().unwrap_or_default());
    if hides_revision
        && pushed
            .as_ref()
            .is_err_and(|error| error.is::<StaleRefLease>())
    {
        if !saw_revision {
            return Err(unseen_revision(context, &request.view, name));
        }
        pushed = replace(&write_commit_object(
            repo,
            &pruned_revision_commit(fresh_head),
        )?);
    }
    if let Err(error) = pushed
        && !landed_without_reply(repo, api, (context, request), (head, fresh_head), &error)
    {
        if had_tip && error.is::<StaleRefLease>() {
            let pushed = (branch, head, fork);
            return push_ref(repo, api, (context, request), pushed, (None, headers));
        }
        return Err(local::request_push_error(error, &request.id));
    }
    let replaced = (fetched.as_deref() != Some(head)).then_some(&fresh);
    Ok(record_push(
        repo,
        api,
        (context, request),
        (branch, head, fork),
        replaced,
    ))
}

fn record_push(
    repo: &GitRepo,
    api: ApiSession<'_>,
    (context, request): (&local::RequestContext, &RequestSummaryResponse),
    (branch, head, fork): (&str, &str, &str),
    replaced: Option<&RequestSummaryResponse>,
) -> PushedState {
    set_branch_config_value(repo, branch, PUSHED_KEY, head)?;
    set_branch_config_value(repo, branch, BASE_KEY, fork)?;
    let state = get_request_state(api, api_target(context, &request.id))?;
    let now = &state.detail.request;
    let only_ours_landed =
        replaced.is_some_and(|before| now.activity_version == before.activity_version + 1);
    if only_ours_landed {
        let revision = &change::request_change(now)?.head_oid;
        record_seen(repo, branch, revision.as_str())?;
        unset_branch_config_value(repo, branch, SENDING_KEY)?;
    }
    Ok(state)
}
