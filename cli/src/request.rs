use crate::api::ApiSession;
use crate::{
    api::{
        RequestTarget, add_request_invitee, attach_request_change, authorize_request_auto_merge,
        cancel_request_auto_merge, close_request as api_close_request, create_request_discussion,
        edit_request_identity, get_request, get_request_activity, get_request_auto_merge,
        leave_request, merge_request, rate_request, remove_request_invitee,
        reply_to_request_discussion, resolve_request_discussion,
        start_request as api_start_request, submit_request as api_submit_request,
    },
    git_repo::{
        GitRepo, branch_and_head, current_branch, ensure_clean_working_tree, ensure_git_repo_ready,
        head_oid, run_git_in_repo, try_run_git_in_repo, warn_if_dirty_working_tree,
    },
};
use anyhow::{Context, bail};
use scope_api_contract::{
    ErrorCode, ErrorResponse, RequestDiscussionAnchorInput, RequestDiscussionLineRange, ViewId,
};
use scope_domain::views::Views;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

mod actions;
mod alternatives;
mod args;
mod attachments;
mod branches;
mod change;
mod checks_wait;
mod confirm;
mod diff;
mod discussion;
mod stack;
use discussion::{DiscussionMutation, discussion_mutation, list_request_discussions_command};
mod inspect;
mod line_counts;
mod local;
mod native;
mod native_git;
mod opening;
pub(crate) use local::{RequestComparison, RequestContext, resolve_request_comparison_ref};
mod outcome;
mod presentation;
mod queue;
mod recovery;
mod render;
#[cfg(test)]
mod tests;
mod text;
use crate::display::short_oid;
use actions::*;
pub use args::RequestArgs;
use args::{
    RequestCommand, RequestDiscussionArgs, RequestDiscussionCommand, RequestDiscussionResolveArgs,
    RequestDiscussionStartArgs, RequestStartArgs, RequestTargetArgs,
};
use branches::*;
pub(crate) use confirm::require_confirmation;
pub(crate) use local::REQUEST_REMOTE_KEY;
use local::{
    load_context, load_context_and_request_id, maybe_request_id_for_context,
    refresh_main_projection, request_id_for_context, store_request_metadata,
};
use outcome::*;
use queue::{AttentionCommand, change_attention, list_request_queue, queue_outcome};
use render::view_label;
use render::{
    auto_merge_receipt_lines, auto_merge_status_lines, close_receipt, discussion_reopened_receipt,
    discussion_replied_receipt, discussion_resolved_receipt, discussion_started_receipt,
    invitee_added_receipt, invitee_removed_receipt, leave_receipt, repo_access_lines,
    request_activity_lines_for_response, request_detail_lines, request_mutation_receipt_lines,
};
use text::discussion_body;

static CLIENT_MUTATION_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub struct PreparedRequestCommand {
    args: RequestArgs,
    git_repo: Option<GitRepo>,
    native: Option<std::path::PathBuf>,
}

pub fn prepare_request_command(args: RequestArgs) -> anyhow::Result<PreparedRequestCommand> {
    if let Some(repository) = crate::context::explicit_repository() {
        crate::clone::parse_repo_spec(repository)?;
    }
    let cwd = std::env::current_dir().context("inspect current directory")?;
    if let Some(native_root) = crate::native_vcs::workspace_root(&cwd)
        && crate::context::discover_optional()?.is_none_or(|git| native_root.starts_with(&git.root))
    {
        return Ok(PreparedRequestCommand {
            args,
            git_repo: None,
            native: Some(cwd),
        });
    }
    let local_command = match &args.command {
        RequestCommand::Start(_) => Some(("scope request start", true)),
        RequestCommand::Push(_) => Some(("scope request push", false)),
        RequestCommand::Checkout(_) => Some(("scope request checkout", true)),
        RequestCommand::Restack(_) => Some(("scope request restack", false)),
        RequestCommand::Ask(_)
        | RequestCommand::Submit(_)
        | RequestCommand::Close(_)
        | RequestCommand::Reopen(_)
        | RequestCommand::Edit(_)
        | RequestCommand::Invite(_)
        | RequestCommand::Uninvite(_)
        | RequestCommand::Leave(_)
        | RequestCommand::Merge(_)
        | RequestCommand::Rate(_)
        | RequestCommand::Discussion(_)
        | RequestCommand::Presentation(_)
        | RequestCommand::Show(_)
        | RequestCommand::List(_)
        | RequestCommand::Claim(_)
        | RequestCommand::Release(_)
        | RequestCommand::Wait(_)
        | RequestCommand::Settle(_)
        | RequestCommand::Snooze(_)
        | RequestCommand::Restore(_)
        | RequestCommand::Status(_)
        | RequestCommand::Diff(_)
        | RequestCommand::Ci(_) => None,
    };
    let git_repo = if let Some((name, clean)) = local_command {
        let repo = ensure_git_repo_ready(name)?;
        if clean {
            ensure_clean_working_tree(&repo, name)?;
        }
        Some(repo)
    } else {
        let repo = crate::context::discover_optional()?;
        if repo.is_none() && crate::context::explicit_repository().is_none() {
            return Err(crate::error::CliError::usage(
                "outside a Git checkout, pass --repo <owner/repo>",
            )
            .into());
        }
        repo
    };
    Ok(PreparedRequestCommand {
        args,
        git_repo,
        native: None,
    })
}

pub fn run_request_command(
    command: PreparedRequestCommand,
    api: ApiSession<'_>,
) -> anyhow::Result<RequestCommandOutcome> {
    let PreparedRequestCommand {
        args,
        git_repo,
        native,
    } = command;
    let git_repo = git_repo.as_ref();
    match (args.command, native) {
        (RequestCommand::Start(args), Some(root)) => native::start(&root, api, args),
        (RequestCommand::Push(args), Some(root)) => native::push(&root, api, args),
        (RequestCommand::Checkout(_) | RequestCommand::Restack(_), Some(_)) => {
            Err(crate::error::CliError::usage(
                "checkout and restack need a Git checkout; native workspaces push revisions with scope request push",
            )
            .into())
        }
        (command, _) => run_git_request_command(command, git_repo, api),
    }
}

fn run_git_request_command(
    command: RequestCommand,
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
) -> anyhow::Result<RequestCommandOutcome> {
    match command {
        RequestCommand::Ask(args) => ask_for_change(git_repo, api, args),
        #[expect(clippy::expect_used)]
        RequestCommand::Start(args) => start_request_branch(
            git_repo.expect("prepare_request_command opens the repository for local commands"),
            api,
            args,
        ),
        RequestCommand::Push(args) if args.replace_head.is_some() => {
            Err(crate::error::CliError::usage(
                "--replace-head only applies to native workspaces; push a Git checkout without it",
            )
            .into())
        }
        #[expect(clippy::expect_used)]
        RequestCommand::Push(args) => push_request_branch(
            git_repo.expect("prepare_request_command opens the repository for local commands"),
            api,
            args.target.remote,
            args.target.request,
            args.base,
            args.base_revision,
        ),
        #[expect(clippy::expect_used)]
        RequestCommand::Restack(args) => restack(
            git_repo.expect("prepare_request_command opens the repository for local commands"),
            api,
            args,
        ),
        RequestCommand::Submit(args) => {
            submit_request_command(git_repo, api, args.target, args.yes)
        }
        RequestCommand::Close(args) => close_request_branch(git_repo, api, args),
        RequestCommand::Reopen(target) => reopen_request_command(git_repo, api, target),
        RequestCommand::Edit(args) => edit_request(git_repo, api, args),
        RequestCommand::Invite(args) => {
            invite_request(git_repo, api, args.target, args.handle, true)
        }
        RequestCommand::Uninvite(args) => {
            invite_request(git_repo, api, args.target, args.handle, false)
        }
        RequestCommand::Leave(args) => leave_invited_request(git_repo, api, args),
        RequestCommand::Merge(args) => merge_request_command(git_repo, api, args),
        RequestCommand::Rate(args) => {
            rate_request_command(git_repo, api, args.target, args.score, args.reason)
        }
        RequestCommand::Discussion(args) => run_request_discussion_command(git_repo, api, args),
        RequestCommand::Presentation(command) => presentation::run(git_repo, api, command),
        RequestCommand::Show(args) => show_one_request(git_repo, api, args.into()),
        RequestCommand::List(args) => list_request_queue(git_repo, api, args),
        RequestCommand::Claim(target) => {
            change_attention(git_repo, api, target, AttentionCommand::Claim)
        }
        RequestCommand::Release(target) => {
            change_attention(git_repo, api, target, AttentionCommand::Release)
        }
        RequestCommand::Wait(target) => {
            change_attention(git_repo, api, target, AttentionCommand::Wait)
        }
        RequestCommand::Settle(target) => {
            change_attention(git_repo, api, target, AttentionCommand::Settle)
        }
        RequestCommand::Snooze(args) => change_attention(
            git_repo,
            api,
            args.target,
            AttentionCommand::Snooze(args.until),
        ),
        RequestCommand::Restore(target) => {
            change_attention(git_repo, api, target, AttentionCommand::Restore)
        }
        #[expect(clippy::expect_used)]
        RequestCommand::Checkout(args) => inspect::checkout_request(
            git_repo.expect("prepare_request_command opens the repository for local commands"),
            api,
            args,
        ),
        RequestCommand::Diff(args) => inspect::diff_request(git_repo, api, args),
        RequestCommand::Ci(args) => inspect::request_ci(git_repo, api, args),
        RequestCommand::Status(args) => {
            show_request_status(git_repo, api, args.remote, args.request)
        }
    }
}

fn restack(
    repo: &GitRepo,
    api: ApiSession<'_>,
    args: args::RequestRestackArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    if args.continue_rebase || args.abort {
        let branch = native_git::restacking_branch(repo)?
            .ok_or_else(|| crate::error::CliError::usage("there is no restack in progress"))?;
        return native_git::resume(repo, api, args.remote.as_deref(), branch, args.abort);
    }
    ensure_clean_working_tree(repo, "scope request restack")?;
    let branch = current_branch(repo).map_err(|_| {
        crate::error::CliError::usage("restack requires an attached request branch")
    })?;
    let context = load_context(Some(repo), api, args.remote.as_deref())?;
    local::require_git_remote(&context)?;
    native_git::restack(repo, api, context, branch, args.onto)
}

fn show_request_status(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    remote: Option<String>,
    request_id: Option<String>,
) -> anyhow::Result<RequestCommandOutcome> {
    let context = load_context(git_repo, api, remote.as_deref())?;
    let mut human_lines = repo_access_lines(&context.repo);
    if let Some(request_id) = maybe_request_id_for_context(api, &context, request_id)? {
        let detail = get_request(api, api_target(&context, &request_id))?;
        human_lines.extend(request_detail_lines(&detail, &context.views));
        return Ok(RequestCommandOutcome::new(
            "request.status",
            DetailResult {
                repo: context.repo,
                detail,
                activity: None,
                auto_merge: None,
                review_bots: None,
                dependencies: None,
            },
            human_lines,
        ));
    }

    queue_outcome(
        "request.status",
        api,
        context,
        None,
        None,
        queue::QUEUE_SECTION_LIMIT,
    )
}

fn run_request_discussion_command(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    args: RequestDiscussionArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    match args.command {
        RequestDiscussionCommand::List(args) => {
            list_request_discussions_command(git_repo, api, args)
        }
        RequestDiscussionCommand::Start(args) => start_request_discussion(git_repo, api, args),
        RequestDiscussionCommand::Reply(args) => discussion_mutation(
            git_repo,
            api,
            args.target,
            args.content,
            DiscussionMutation::Reply(args.discussion_id),
        ),
        RequestDiscussionCommand::Resolve(args) => {
            resolve_one_request_discussion(git_repo, api, args)
        }
        RequestDiscussionCommand::Reopen(args) => discussion_mutation(
            git_repo,
            api,
            args.target,
            args.content,
            DiscussionMutation::Reopen(args.discussion_id),
        ),
    }
}

fn start_request_discussion(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    args: RequestDiscussionStartArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    let anchor = discussion_start_anchor(&args);
    discussion_mutation(
        git_repo,
        api,
        args.target,
        args.content,
        DiscussionMutation::Start(anchor),
    )
}

fn discussion_start_anchor(
    args: &RequestDiscussionStartArgs,
) -> Option<RequestDiscussionAnchorInput> {
    let lines = args.line.map(|end_line| RequestDiscussionLineRange {
        side: args.side.into(),
        start_line: args.start_line.unwrap_or(end_line),
        end_line,
    });
    args.revision
        .clone()
        .map(|revision_id| RequestDiscussionAnchorInput {
            revision_id,
            commit_oid: args.commit.clone(),
            path: args.path.clone(),
            lines,
        })
}

fn resolve_one_request_discussion(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    args: RequestDiscussionResolveArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    let (context, request_id) =
        load_context_and_request_id(git_repo, api, args.target.remote, args.target.request)?;
    let response =
        resolve_request_discussion(api, api_target(&context, &request_id), &args.discussion_id)?;
    let human_lines = vec![discussion_resolved_receipt(&response)];
    Ok(RequestCommandOutcome::new(
        "request.discussion.resolve",
        DiscussionResult {
            repo: context.repo,
            request_id,
            discussion: response.discussion,
            reply: None,
            attachments: Vec::new(),
        },
        human_lines,
    ))
}

fn new_client_mutation_id(kind: &str) -> anyhow::Result<String> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("system clock is before Unix epoch")?
        .as_nanos();
    Ok(format!(
        "client_{kind}_{}_{}_{}",
        std::process::id(),
        nanos,
        CLIENT_MUTATION_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ))
}

fn close_request_branch(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    args: args::RequestCloseArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    let query = close_query(args.reason, args.duplicate_of, args.fixed_by)?;
    let yes = args.yes;
    let (context, request_id, before) = load_exact_request(git_repo, api, args.target)?;
    let prompt = if before.request.submitted_at_unix.is_none() && before.request.ask.is_none() {
        format!("Permanently delete draft request {}", before.request.handle)
    } else {
        format!("Close request {}", before.request.handle)
    };
    require_confirmation(&prompt, yes)?;
    let response = api_close_request(api, api_target(&context, &request_id), query)?;
    let human_line = close_receipt(&request_id, &response);
    Ok(RequestCommandOutcome::new(
        "request.close",
        TargetResponse {
            repo: context.repo,
            request_id,
            response,
        },
        vec![human_line],
    ))
}

fn close_query(
    reason: Option<crate::api::RequestCloseReason>,
    duplicate_of: Option<String>,
    fixed_by: Option<String>,
) -> anyhow::Result<crate::api::CloseRequestQuery> {
    use crate::api::RequestCloseReason::{Completed, Duplicate, NotPlanned};
    let named_request = match (reason, duplicate_of, fixed_by) {
        (_, None, None) => None,
        (Some(Duplicate), Some(duplicate_of), None) => Some(duplicate_of),
        (Some(Completed), None, Some(fixed_by)) => Some(fixed_by),
        (None | Some(Completed | NotPlanned), Some(_), _) => {
            return Err(
                crate::error::CliError::usage("--duplicate-of needs --reason duplicate").into(),
            );
        }
        (None | Some(Duplicate | NotPlanned), _, Some(_)) => {
            return Err(
                crate::error::CliError::usage("--fixed-by needs --reason completed").into(),
            );
        }
    };
    Ok(crate::api::CloseRequestQuery {
        reason,
        named_request,
    })
}

fn start_view(
    access: &crate::api::RepositoryAccessResponse,
    views: &Views,
    requested: Option<ViewId>,
) -> anyhow::Result<ViewId> {
    let author_view = access.view.clone().ok_or_else(|| {
        crate::error::CliError::usage("you cannot read any view of this repository")
    })?;
    let view = requested.unwrap_or_else(|| author_view.clone());
    let author_role = match access.actor {
        crate::api::RepositoryActor::Public => crate::api::RequestActorRole::Public,
        crate::api::RepositoryActor::Member => crate::api::RequestActorRole::Member,
        crate::api::RepositoryActor::Owner => crate::api::RequestActorRole::Owner,
    };
    scope_domain::requests::validate_start_request_view(
        author_role.into(),
        &author_view.into(),
        &view.clone().into(),
        views,
    )
    .map_err(|error| crate::error::CliError::usage(error.message))?;
    Ok(view)
}

pub(crate) fn inspect_current_request(
    api: ApiSession<'_>,
    context: &RequestContext,
) -> anyhow::Result<Option<crate::api::RequestSummaryResponse>> {
    let Some(request_id) = maybe_request_id_for_context(api, context, None)? else {
        return Ok(None);
    };
    Ok(Some(
        get_request(api, api_target(context, &request_id))?.request,
    ))
}
