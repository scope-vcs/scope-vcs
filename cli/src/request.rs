use crate::{
    api::{ApiSession, RequestTarget, StartRequestRequest, start_request},
    execution::emit,
    git_repo::{
        GitRepo, current_branch, ensure_clean_working_tree, ensure_git_repo_ready, head_oid,
        run_git_in_repo, try_run_git_in_repo, warn_if_dirty_working_tree,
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
mod args;
mod attachments;
mod branches;
mod change;
mod confirm;
mod diff;
mod discussion;
mod restack;
mod stack;
use discussion::{DiscussionMutation, discussion_mutation, list_request_discussions_command};
mod inspect;
mod line_counts;
mod local;
mod native;
mod native_git;
pub(crate) use local::{RequestComparison, RequestContext, resolve_request_comparison_ref};
mod outcome;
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
    RequestStartArgs, RequestTargetArgs,
};
use branches::*;
use confirm::require_confirmation;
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

pub fn run(args: RequestArgs) -> anyhow::Result<()> {
    use RequestCommand::*;
    if let Some(repository) = crate::context::explicit_repository() {
        crate::clone::parse_repo_spec(repository)?;
    }
    let cwd = std::env::current_dir().context("inspect current directory")?;
    let native = if let Some(root) = crate::native_vcs::workspace_root(&cwd) {
        crate::context::discover_optional()?.is_none_or(|git| root.starts_with(&git.root))
    } else {
        false
    };
    let clean_checkout = |name| -> anyhow::Result<_> {
        let repo = ensure_git_repo_ready(name)?;
        ensure_clean_working_tree(&repo, name)?;
        Ok(repo)
    };
    let git_repo = if native {
        None
    } else if let Start(_) = args.command {
        Some(clean_checkout("scope request start")?)
    } else if let Checkout(_) = args.command {
        Some(clean_checkout("scope request checkout")?)
    } else if let Push(_) = args.command {
        Some(ensure_git_repo_ready("scope request push")?)
    } else if let Restack(_) = args.command {
        Some(ensure_git_repo_ready("scope request restack")?)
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
    let url = crate::api::api_url()?;
    let client = crate::api::http_client()?;
    let session = crate::login::session_from_cache_or_browser(&client, &url)?;
    let api = session.api();
    let git_repo = git_repo.as_ref();
    let local = || git_repo.context("request command needs a Git checkout");
    match args.command {
        Start(args) if native => native::start(&cwd, api, args),
        Push(args) if native => native::push(&cwd, api, args),
        Checkout(_) | Restack(_) if native => Err(crate::error::CliError::usage(
            "checkout and restack need a Git checkout; native workspaces push revisions with scope request push",
        ).into()),
        Start(args) => start_request_branch(local()?, api, args),
        Push(args) => push_request_branch(local()?, api, args),
        Checkout(args) => inspect::checkout_request(local()?, api, args),
        Restack(args) => restack::run(local()?, api, args),
        Ask(args) => ask_for_change(git_repo, api, args),
        Submit(args) => {
            submit_request_command(git_repo, api, args.target, args.yes)
        }
        Close(args) => close_request_branch(git_repo, api, args),
        Reopen(target) => reopen_request_command(git_repo, api, target),
        Edit(args) => edit_request(git_repo, api, args),
        Invite(args) => {
            invite_request(git_repo, api, args.target, args.handle, true)
        }
        Uninvite(args) => {
            invite_request(git_repo, api, args.target, args.handle, false)
        }
        Leave(args) => leave_invited_request(git_repo, api, args),
        Merge(args) => merge_request_command(git_repo, api, args),
        Rate(args) => {
            rate_request_command(git_repo, api, args.target, args.score, args.reason)
        }
        Discussion(args) => run_request_discussion_command(git_repo, api, args),
        Show(args) => show_one_request(git_repo, api, args),
        List(args) => list_request_queue(git_repo, api, args),
        Claim(target) => {
            change_attention(git_repo, api, target, AttentionCommand::Claim)
        }
        Release(target) => {
            change_attention(git_repo, api, target, AttentionCommand::Release)
        }
        Wait(target) => {
            change_attention(git_repo, api, target, AttentionCommand::Wait)
        }
        Settle(target) => {
            change_attention(git_repo, api, target, AttentionCommand::Settle)
        }
        Snooze(args) => change_attention(
            git_repo,
            api,
            args.target,
            AttentionCommand::Snooze(args.until),
        ),
        Restore(target) => {
            change_attention(git_repo, api, target, AttentionCommand::Restore)
        }
        Diff(args) => inspect::diff_request(git_repo, api, args),
        Ci(args) => inspect::request_ci(git_repo, api, args),
        Status(args) => {
            show_request_status(git_repo, api, args.remote, args.request)
        }
    }
}

fn show_request_status(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    remote: Option<String>,
    request_id: Option<String>,
) -> anyhow::Result<()> {
    let context = load_context(git_repo, api, remote.as_deref())?;
    let mut human_lines = repo_access_lines(&context.repo);
    if let Some(request_id) = maybe_request_id_for_context(api, &context, request_id)? {
        let detail = context.request(api, &request_id).detail()?;
        human_lines.extend(request_detail_lines(&detail, &context.views));
        return emit(
            "request.status",
            &DetailResult {
                repo: context.repo,
                detail,
                activity: None,
                auto_merge: None,
                review_bots: None,
            },
            human_lines,
        );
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
) -> anyhow::Result<()> {
    let (target, content, mutation) = match args.command {
        RequestDiscussionCommand::List(args) => {
            return list_request_discussions_command(git_repo, api, args);
        }
        RequestDiscussionCommand::Resolve(args) => {
            return resolve_one_request_discussion(git_repo, api, args);
        }
        RequestDiscussionCommand::Start(args) => {
            let anchor = args
                .revision
                .map(|revision_id| RequestDiscussionAnchorInput {
                    revision_id,
                    commit_oid: args.commit,
                    path: args.path,
                    lines: args.line.map(|end_line| RequestDiscussionLineRange {
                        side: args.side.into(),
                        start_line: args.start_line.unwrap_or(end_line),
                        end_line,
                    }),
                });
            (args.target, args.content, DiscussionMutation::Start(anchor))
        }
        RequestDiscussionCommand::Reply(args) => (
            args.target,
            args.content,
            DiscussionMutation::Reply(args.discussion_id),
        ),
        RequestDiscussionCommand::Reopen(args) => (
            args.target,
            args.content,
            DiscussionMutation::Reopen(args.discussion_id),
        ),
    };
    discussion_mutation(git_repo, api, target, content, mutation)
}

fn resolve_one_request_discussion(
    git_repo: Option<&GitRepo>,
    api: ApiSession<'_>,
    args: RequestDiscussionResolveArgs,
) -> anyhow::Result<()> {
    let (context, request_id) = load_context_and_request_id(git_repo, api, args.target)?;
    let response = context
        .request(api, &request_id)
        .resolve_discussion(&args.discussion_id)?;
    let human_lines = vec![discussion_resolved_receipt(&response)];
    emit(
        "request.discussion.resolve",
        &DiscussionResult {
            repo: context.repo,
            request_id,
            discussion: response.discussion,
            reply: None,
            attachments: Vec::new(),
        },
        human_lines,
    )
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
) -> anyhow::Result<()> {
    let query = close_query(args.reason, args.duplicate_of, args.fixed_by)?;
    let yes = args.yes;
    let (context, request_id, before) = load_exact_request(git_repo, api, args.target)?;
    let prompt = if before.request.submitted_at_unix.is_none() && before.request.ask.is_none() {
        format!("Permanently delete draft request {}", before.request.handle)
    } else {
        format!("Close request {}", before.request.handle)
    };
    require_confirmation(&prompt, yes)?;
    let response = context.request(api, &request_id).close(query)?;
    let human_line = close_receipt(&request_id, &response);
    emit_target(
        "request.close",
        context.repo,
        request_id,
        response,
        human_line,
    )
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
    Ok(Some(context.request(api, &request_id).detail()?.request))
}
