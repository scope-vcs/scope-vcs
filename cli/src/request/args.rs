use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum};
use scope_api_contract::{RequestCloseReason, RequestQueueSection, ViewId};
use std::path::PathBuf;

#[derive(Parser)]
pub struct RequestArgs {
    #[command(subcommand)]
    pub(super) command: RequestCommand,
}

#[derive(Subcommand)]
pub(super) enum RequestCommand {
    #[command(
        about = "Ask for a change without code; anyone can start a branch for it with scope request start --for"
    )]
    Ask(RequestAskArgs),
    #[command(about = "Start a draft request and create its local branch")]
    Start(RequestStartArgs),
    #[command(about = "Push the current commit to a request branch")]
    Push(RequestPushArgs),
    #[command(about = "Replay the current request layer onto its parent or an explicit base")]
    Restack(RequestRestackArgs),
    #[command(about = "Submit a request to its maintainers")]
    Submit(RequestSubmitArgs),
    #[command(about = "Close a request")]
    Close(RequestCloseArgs),
    #[command(about = "Reopen a closed request with the head it had when it closed")]
    Reopen(RequestTargetArgs),
    #[command(about = "Edit a request title, description, or what it resolves")]
    Edit(RequestEditArgs),
    #[command(about = "Invite a user to push a request branch in the view anyone can read")]
    Invite(RequestInviteArgs),
    #[command(
        about = "Remove a request invitee",
        mut_arg("handle", |arg| arg.help("Exact Scope handle to remove"))
    )]
    Uninvite(RequestInviteArgs),
    #[command(about = "Leave a request that invited you")]
    Leave(RequestTargetArgs),
    #[command(about = "Merge a request into main")]
    Merge(RequestMergeArgs),
    #[command(about = "Rate the other terminal request participant")]
    Rate(RequestRateArgs),
    #[command(about = "Work with request discussions")]
    Discussion(RequestDiscussionArgs),
    #[command(subcommand, about = "Preview and publish a request presentation")]
    Presentation(super::presentation::Command),
    #[command(about = "Show one request")]
    Show(InspectedRequestArgs),
    #[command(about = "Show the requests that need your attention")]
    List(RequestListArgs),
    #[command(about = "Become the reviewer of a request (maintainers)")]
    Claim(RequestTargetArgs),
    #[command(about = "Give up your claim on a request")]
    Release(RequestTargetArgs),
    #[command(about = "Set a request aside while you wait for a reply")]
    Wait(RequestTargetArgs),
    #[command(about = "Set a request aside as settled until new activity")]
    Settle(RequestTargetArgs),
    #[command(about = "Set a request aside until a later time")]
    Snooze(RequestSnoozeArgs),
    #[command(about = "Return a set-aside or snoozed request to your queue")]
    Restore(RequestTargetArgs),
    #[command(about = "Show the current request or repository request status")]
    Status(RequestTargetArgs),
    #[command(about = "Fetch a request and safely switch to its local branch")]
    Checkout(RequestCheckoutArgs),
    #[command(about = "Inspect the server-visible changes in a request revision")]
    Diff(RequestDiffArgs),
    #[command(about = "Show CI for the current request revision and whether it can merge")]
    Ci(RequestCiArgs),
}

#[derive(Parser)]
pub(super) struct RequestStartArgs {
    #[arg(
        long,
        help = "Open parent request in the same view, by handle, branch name, or req_ ID"
    )]
    pub(super) base: Option<String>,
    #[arg(
        long,
        value_name = "REQUEST",
        conflicts_with_all = ["base", "for_request", "view"],
        help = "Try another approach to an open request, starting from its base in the same view"
    )]
    pub(super) alternative_to: Option<String>,
    #[arg(
        long,
        value_name = "REQUEST",
        requires = "alternative_to",
        help = "Credit an approach at its current revision without copying files. Repeat for each source"
    )]
    pub(super) derived_from: Vec<String>,
    #[arg(
        help = "Stable kebab-case request name, also the Git branch unless --current-branch is set"
    )]
    pub(super) name: String,
    #[arg(long, help = "Scope Git remote for the target repository")]
    pub(super) remote: Option<String>,
    #[arg(long, help = "Display title (defaults to the request name)")]
    pub(super) title: Option<String>,
    #[arg(
        long,
        help = "Attach the request to the current branch and its commits instead of creating a branch from main"
    )]
    pub(super) current_branch: bool,
    #[arg(long, value_parser = parse_view, help = "Request view: any view you can read (defaults to your repository view)")]
    pub(super) view: Option<ViewId>,
    #[arg(
        long = "for",
        value_name = "REQUEST",
        conflicts_with_all = ["base", "title", "view"],
        help = "Add the branch to an existing ask that has no change yet, by handle such as r-42 or gh-142, or by req_ ID"
    )]
    pub(super) for_request: Option<String>,
    #[arg(
        long,
        value_name = "REQUEST",
        conflicts_with = "for_request",
        help = "Start a request of your own that resolves another request, by handle such as r-42 or gh-142, or by req_ ID; repeat for several"
    )]
    pub(super) resolves: Vec<String>,
}

#[derive(Parser)]
#[command(group(
    ArgGroup::new("ask_body")
        .multiple(false)
        .args(["body", "body_file"])
))]
pub(super) struct RequestAskArgs {
    #[arg(help = "Short title for what you are asking for")]
    pub(super) title: String,
    #[arg(long, help = "Literal Markdown details (defaults to none)")]
    pub(super) body: Option<String>,
    #[arg(
        long,
        value_name = "PATH",
        help = "Read the Markdown details from a file, or - for stdin"
    )]
    pub(super) body_file: Option<PathBuf>,
    #[arg(long, value_parser = parse_view, help = "Ask view: any view you can read (defaults to your repository view)")]
    pub(super) view: Option<ViewId>,
    #[arg(long, help = "Scope Git remote for the target repository")]
    pub(super) remote: Option<String>,
}

#[derive(Parser)]
pub(super) struct RequestPushArgs {
    #[arg(
        long,
        conflicts_with = "base_revision",
        help = "Explicitly select an Open request or main as the base"
    )]
    pub(super) base: Option<String>,
    #[command(flatten)]
    pub(super) target: RequestTargetArgs,
    #[arg(
        long,
        help = "Explicitly pin the current revision of the same parent after manual restacking"
    )]
    pub(super) base_revision: Option<String>,
    #[arg(
        long,
        value_name = "HEAD_OID",
        help = "Native workspaces only: replace this newer request head after bringing its edits into your files"
    )]
    pub(super) replace_head: Option<String>,
}

#[derive(Parser)]
pub(super) struct RequestRestackArgs {
    #[arg(long, help = "Scope Git remote for the attached request")]
    pub(super) remote: Option<String>,
    #[arg(long, conflicts_with_all = ["continue_rebase", "abort"], help = "Replay onto an Open request or main")]
    pub(super) onto: Option<String>,
    #[arg(
        long = "continue",
        conflicts_with = "abort",
        help = "Continue after staging resolved conflicts"
    )]
    pub(super) continue_rebase: bool,
    #[arg(long, help = "Abort the active restack and restore its original head")]
    pub(super) abort: bool,
}

#[derive(Args, Clone)]
pub(super) struct RequestTargetArgs {
    #[arg(long, help = "Scope Git remote for the target repository")]
    pub(super) remote: Option<String>,
    #[arg(
        long,
        value_name = "REQUEST",
        help = "Request handle such as r-42, branch name, or req_ ID (defaults to the current branch or request ref)"
    )]
    pub(super) request: Option<String>,
}

#[derive(Args, Clone)]
pub(super) struct InspectedRequestArgs {
    #[arg(
        value_name = "REQUEST",
        conflicts_with = "request",
        help = "The request to inspect, same as --request"
    )]
    named: Option<String>,
    #[command(flatten)]
    target: RequestTargetArgs,
}

impl From<InspectedRequestArgs> for RequestTargetArgs {
    fn from(InspectedRequestArgs { named, target }: InspectedRequestArgs) -> Self {
        Self {
            request: named.or(target.request),
            remote: target.remote,
        }
    }
}

#[derive(Parser)]
pub(super) struct RequestSubmitArgs {
    #[command(flatten)]
    pub(super) target: RequestTargetArgs,
    #[arg(long, help = "Confirm one-way submission")]
    pub(super) yes: bool,
}

#[derive(Parser)]
pub(super) struct RequestCloseArgs {
    #[command(flatten)]
    pub(super) target: RequestTargetArgs,
    #[arg(long, help = "Confirm closing the request")]
    pub(super) yes: bool,
    #[arg(
        long,
        value_parser = parse_close_reason,
        help = "Why a request that was opened from an ask is closed: completed, not-planned, or duplicate"
    )]
    pub(super) reason: Option<RequestCloseReason>,
    #[arg(
        long,
        value_name = "REQUEST",
        conflicts_with = "fixed_by",
        help = "With --reason duplicate: the request this one duplicates, by handle such as r-42 or gh-142, or by req_ ID"
    )]
    pub(super) duplicate_of: Option<String>,
    #[arg(
        long,
        value_name = "REQUEST",
        help = "With --reason completed: the request that fixed this one, by handle such as r-42 or gh-142, or by req_ ID"
    )]
    pub(super) fixed_by: Option<String>,
}

fn parse_close_reason(value: &str) -> Result<RequestCloseReason, String> {
    match value {
        "completed" => Ok(RequestCloseReason::Completed),
        "not-planned" => Ok(RequestCloseReason::NotPlanned),
        "duplicate" => Ok(RequestCloseReason::Duplicate),
        _ => Err("expected completed, not-planned, or duplicate".to_string()),
    }
}

#[derive(Parser)]
#[command(group(
    ArgGroup::new("request_edit")
        .required(true)
        .multiple(true)
        .args(["title", "description_file", "attach", "resolves", "stop_resolving"])
))]
pub(super) struct RequestEditArgs {
    #[command(flatten)]
    pub(super) target: RequestTargetArgs,
    #[arg(
        long,
        value_name = "REQUEST",
        help = "Record that this request resolves another request, by handle such as r-42 or gh-142, or by req_ ID; repeat for several"
    )]
    pub(super) resolves: Vec<String>,
    #[arg(
        long,
        value_name = "REQUEST",
        help = "Remove the record that this request resolves another request; repeat for several"
    )]
    pub(super) stop_resolving: Vec<String>,
    #[arg(long, value_name = "TITLE", help = "New display title")]
    pub(super) title: Option<String>,
    #[arg(
        long,
        value_name = "PATH",
        help = "Read the new Markdown description from a file, or - for stdin"
    )]
    pub(super) description_file: Option<PathBuf>,
    #[command(flatten)]
    pub(super) attachments: RequestAttachmentArgs,
}

#[derive(Parser)]
pub(super) struct RequestInviteArgs {
    #[command(flatten)]
    pub(super) target: RequestTargetArgs,
    #[arg(value_name = "HANDLE", help = "Exact Scope handle to invite")]
    pub(super) handle: String,
}

#[derive(Parser)]
#[command(group(
    ArgGroup::new("request_merge_mode")
        .multiple(false)
        .args(["auto", "cancel_auto"])
))]
pub(super) struct RequestMergeArgs {
    #[command(flatten)]
    pub(super) target: RequestTargetArgs,
    #[arg(long, help = "Confirm the merge")]
    pub(super) yes: bool,
    #[arg(
        long,
        help = "Enable auto-merge for the current revision (approve waiting CI with scope request ci --approve)"
    )]
    pub(super) auto: bool,
    #[arg(long, help = "Cancel the active automatic merge authorization")]
    pub(super) cancel_auto: bool,
}

#[derive(Parser)]
pub(super) struct RequestRateArgs {
    #[command(flatten)]
    pub(super) target: RequestTargetArgs,
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=5), help = "Rating from 1 to 5")]
    pub(super) score: u8,
    #[arg(long, help = "Required reason for the rating")]
    pub(super) reason: String,
}

#[derive(Parser)]
pub(super) struct RequestDiscussionArgs {
    #[command(subcommand)]
    pub(super) command: RequestDiscussionCommand,
}

#[derive(Subcommand)]
pub(super) enum RequestDiscussionCommand {
    #[command(about = "List a request's discussions with their IDs")]
    List(RequestDiscussionListArgs),
    #[command(about = "Start a top-level discussion")]
    Start(RequestDiscussionStartArgs),
    #[command(about = "Reply to an open discussion")]
    Reply(RequestDiscussionReplyArgs),
    #[command(about = "Resolve a discussion")]
    Resolve(RequestDiscussionResolveArgs),
    #[command(about = "Reopen a discussion with a reply")]
    Reopen(RequestDiscussionReplyArgs),
}

#[derive(Args)]
#[group(id = "discussion_body", required = true, multiple = true, args = ["body", "body_file", "attach"])]
pub(super) struct RequestDiscussionBodyArgs {
    #[arg(long, conflicts_with = "body_file", help = "Literal Markdown body")]
    pub(super) body: Option<String>,
    #[arg(
        long,
        value_name = "PATH",
        help = "Read the Markdown body from a file, or - for stdin"
    )]
    pub(super) body_file: Option<PathBuf>,
    #[command(flatten)]
    pub(super) attachments: RequestAttachmentArgs,
}

#[derive(Args)]
pub(super) struct RequestAttachmentArgs {
    #[arg(
        id = "attach",
        long = "attach",
        value_name = "PATH",
        help = "Attach a photo or video; repeat for multiple files"
    )]
    pub(super) paths: Vec<PathBuf>,
    #[arg(
        long,
        requires = "attach",
        help = "Wait a bounded time for attached media processing"
    )]
    pub(super) wait: bool,
}

#[derive(Parser)]
pub(super) struct RequestDiscussionStartArgs {
    #[command(flatten)]
    pub(super) target: RequestTargetArgs,
    #[command(flatten)]
    pub(super) content: RequestDiscussionBodyArgs,
    #[arg(long, value_name = "REVISION", help = "Request revision to reference")]
    pub(super) revision: Option<String>,
    #[arg(
        long,
        value_name = "OID",
        requires = "revision",
        help = "Commit within the referenced revision"
    )]
    pub(super) commit: Option<String>,
    #[arg(
        long,
        value_name = "PATH",
        requires = "revision",
        help = "Changed file in the commit, or in the revision's whole request diff"
    )]
    pub(super) path: Option<String>,
    #[arg(
        long,
        value_name = "SIDE",
        requires = "line",
        default_value = "new",
        help = "Diff side of the lines: old is the base, new is the head"
    )]
    pub(super) side: DiffSideArg,
    #[arg(
        long,
        value_name = "N",
        requires = "path",
        value_parser = clap::value_parser!(u32).range(1..),
        help = "Last line of the referenced range, or the only line"
    )]
    pub(super) line: Option<u32>,
    #[arg(
        long,
        value_name = "M",
        requires = "line",
        value_parser = clap::value_parser!(u32).range(1..),
        help = "First line of a multi-line range"
    )]
    pub(super) start_line: Option<u32>,
}

macro_rules! wire_value_enum {
    ($arg:ident => $wire:ty { $($variant:ident),+ }) => {
        #[derive(Clone, Copy, ValueEnum)]
        pub(super) enum $arg {
            $($variant),+
        }

        impl From<$arg> for $wire {
            fn from(value: $arg) -> Self {
                match value {
                    $($arg::$variant => Self::$variant),+
                }
            }
        }
    };
}

wire_value_enum!(DiffSideArg => scope_api_contract::RequestDiffSide { Old, New });
wire_value_enum!(RequestQueueSectionArg => RequestQueueSection { Active, Unclaimed, SetAside, Done });

#[derive(Parser)]
pub(super) struct RequestDiscussionReplyArgs {
    #[arg(value_name = "DISCUSSION", help = "Discussion ID")]
    pub(super) discussion_id: String,
    #[command(flatten)]
    pub(super) target: RequestTargetArgs,
    #[command(flatten)]
    pub(super) content: RequestDiscussionBodyArgs,
}

#[derive(Parser)]
pub(super) struct RequestDiscussionListArgs {
    #[command(flatten)]
    pub(super) target: InspectedRequestArgs,
    #[arg(long, help = "Show only unresolved discussions")]
    pub(super) open: bool,
}

#[derive(Parser)]
pub(super) struct RequestDiscussionResolveArgs {
    #[arg(value_name = "DISCUSSION", help = "Discussion ID")]
    pub(super) discussion_id: String,
    #[command(flatten)]
    pub(super) target: RequestTargetArgs,
}

#[derive(Parser)]
pub(super) struct RequestListArgs {
    #[arg(long, help = "Scope Git remote for the target repository")]
    pub(super) remote: Option<String>,
    #[arg(
        long,
        value_enum,
        help = "Show one queue section (defaults to active and unclaimed)"
    )]
    pub(super) section: Option<RequestQueueSectionArg>,
    #[arg(long, help = "Match request titles or descriptions")]
    pub(super) search: Option<String>,
    #[arg(long, default_value_t = super::queue::QUEUE_SECTION_LIMIT, value_parser = clap::value_parser!(u32).range(1..), help = "Maximum requests to show per section")]
    pub(super) limit: u32,
}

#[derive(Parser)]
pub(super) struct RequestSnoozeArgs {
    #[command(flatten)]
    pub(super) target: RequestTargetArgs,
    #[arg(
        long = "for",
        value_enum,
        help = "When the request returns, in local time"
    )]
    pub(super) until: SnoozeFor,
}

#[derive(Parser)]
pub(super) struct RequestCheckoutArgs {
    #[command(flatten)]
    pub(super) target: InspectedRequestArgs,
    #[arg(long, help = "Local branch name (defaults to the request's branch)")]
    pub(super) branch: Option<String>,
}

#[derive(Parser)]
pub(super) struct RequestCiArgs {
    #[command(flatten)]
    pub(super) target: InspectedRequestArgs,
    #[arg(
        long,
        help = "Allow CI for the current revision, then show its status (maintainers)"
    )]
    pub(super) approve: bool,
    #[arg(
        long,
        requires = "approve",
        help = "The head you reviewed; approval is refused if the request has moved past it (defaults to the head the server reports now)"
    )]
    pub(super) head: Option<String>,
    #[arg(
        long,
        value_name = "SECONDS",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "540",
        value_parser = clap::value_parser!(u64).range(1..=3600),
        help = "Wait for CI to finish, then show its status once [default: 540 seconds]. Exits 0 if CI passed or is not required, 5 if it failed, 4 if it cannot finish without someone acting, and 6 if it is still running when the time is up"
    )]
    pub(super) wait: Option<u64>,
}

#[derive(Parser)]
pub(super) struct RequestDiffArgs {
    #[arg(
        long,
        value_enum,
        help = "Compare the pinned request layer, one push, or one commit"
    )]
    pub(super) comparison: Option<ComparisonArg>,
    #[command(flatten)]
    pub(super) target: InspectedRequestArgs,
    #[arg(
        long,
        help = "Revision ID (defaults to the server-selected review revision)"
    )]
    pub(super) revision: Option<String>,
    #[arg(
        long,
        requires = "revision",
        help = "Inspect one commit in the selected revision"
    )]
    pub(super) commit: Option<String>,
    #[arg(
        long,
        requires = "revision",
        help = "Show the old and new content for this file"
    )]
    pub(super) path: Option<String>,
    #[arg(
        long,
        help = "Show added and deleted line counts per file instead of file content"
    )]
    pub(super) stat: bool,
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
pub(super) enum ComparisonArg {
    Request,
    Push,
    Commit,
}

impl From<scope_api_contract::RequestComparisonMode> for ComparisonArg {
    fn from(mode: scope_api_contract::RequestComparisonMode) -> Self {
        match mode {
            scope_api_contract::RequestComparisonMode::Request => Self::Request,
            scope_api_contract::RequestComparisonMode::Push => Self::Push,
            scope_api_contract::RequestComparisonMode::Commit => Self::Commit,
        }
    }
}

impl ComparisonArg {
    pub(super) fn wire(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Push => "push",
            Self::Commit => "commit",
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum SnoozeFor {
    #[value(help = "One hour from now")]
    Hour,
    #[value(help = "09:00 tomorrow")]
    Tomorrow,
    #[value(help = "09:00 next Monday")]
    NextWeek,
}

fn parse_view(value: &str) -> Result<ViewId, String> {
    ViewId::parse(value).map_err(|error| error.message)
}
