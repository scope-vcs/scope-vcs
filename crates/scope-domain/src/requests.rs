mod git_fetch;
pub use git_fetch::{
    GitFetchAsk, GitFetchCandidates, GitFetchHead, GitFetchRequest, request_readable_in_git,
    retain_git_fetch_heads,
};
mod navigation;
use crate::error::DomainError;
pub use navigation::*;

mod stack;
pub use stack::*;
mod restack;
pub use restack::{RestackAncestry, RestackLayerBase};
mod base;
pub use base::RequestBase;
pub mod comparison;
pub use comparison::{
    RequestCommitMembershipFacts, RequestCommitRange, RequestComparison, RequestComparisonIdentity,
    RequestComparisonMode,
};

#[cfg(test)]
pub(crate) mod fixtures;
mod view_paths;
pub use view_paths::{PathHistory, RequestViewPathError, RequestViewPaths};

mod bot_reviews;
pub use bot_reviews::{
    CodexReviewState, ENDED_PULL_REQUEST_BOT_WATCH_SECS, GitHubBotReaction, GitHubReviewBotSignal,
    GitHubReviewBotState, GitHubReviewBotStatus, ImportedReviews, REVIEW_BOT_START_DEADLINE_SECS,
    RequestBotReviews, RequestReviewsOutcome, github_review_bot_statuses,
    github_reviews_awaiting_import, request_reviews_outcome,
};
pub mod merge_gate;
pub use merge_gate::{
    GITHUB_CHECK_MERGE_FRESHNESS_SECS, MainAdvanceKind, MergeGateAuthority, MergeGateDecision,
    MergeGateInput, RequestMainPushCompletion, RequestMergeSubject, RequestMergeability,
    RequestMergeabilityStatus, evaluate_merge_gate, request_main_push_completion,
};
mod access;
pub use access::{
    REQUEST_BRANCH_MUTABLE_STATES, RequestActor, RequestChangeSubject, RequestListPredicate,
    RequestPermissions, RequestPolicyDecision, RequestViewer, request_actor_role,
    request_change_predicate, request_change_visible, request_list_mergeability,
    request_list_predicate, request_mergeability, request_policy,
    request_visible_to_every_maintainer,
};
mod auto_merge;
mod merge_decision;
pub use auto_merge::{
    AuthorizeRequestAutoMergeInput, CancelRequestAutoMergeInput, RequestAutoMergeIntent,
    RequestAutoMergeIntentStatus, RequestAutoMergeMutation, RequestAutoMergeReadiness,
    RequestAutoMergeStopReason, RequestAutoMergeWaitingReason, StoppedAutoMergeIntent,
    authorize_request_auto_merge, cancel_request_auto_merge, fulfill_request_auto_merge,
    request_auto_merge_can_cancel, request_auto_merge_can_enable, request_auto_merge_event_id,
    request_auto_merge_readiness, stop_request_auto_merge,
    stop_request_auto_merge_for_check_evaluation,
};
pub use merge_decision::{
    ExpectedAutoMergeClaim, MergeAutoMerge, MergeCommitFacts, MergeDecision, MergeFacts,
    MergeGitHead, MergeOutcome, MergeReadinessFacts, MergeRefusal, MergeStep, StoredAutoMergeClaim,
    decide_merge,
};
pub mod attachments;
mod checks;
pub use checks::{
    CheckCommitBase, GITHUB_MAIN_DIVERGED_MESSAGE, GITHUB_MERGE_PENDING_MESSAGE,
    GITHUB_WORKFLOWS_START_WITHIN_SECS, GitHubBranch, GitHubBranchDeletion, GitHubCheckConclusion,
    GitHubCheckResults, GitHubCheckRun, GitHubCheckStatus, GitHubCheckTarget, GitHubHeadRead,
    GitHubMainContainment, GitHubMergeLandingStep, GitHubMergeMainCheck, GitHubMergeOutlook,
    GitHubPullRequest, GitHubPullRequestHead, GitHubPullRequestIntent, GitHubPullRequestJobState,
    GitHubPullRequestMerge, GitHubPullRequestObservation, GitHubPullRequestObservedState,
    GitHubPullRequestState, GitHubPullRequestStatus, GitHubPullRequestStatusState,
    GitHubPullRequestStep, GitHubPullRequestsBasedOnBranch, GitHubPush, GitHubPushDestination,
    GitHubPushFailure, GitHubPushNextAttempt, GitHubPushResult, GitHubPushState, GitHubPushStatus,
    GitHubRequestChecks, GitHubReviewRequest, GitHubTestedCommit, NO_GITHUB_WORKFLOWS_STARTED,
    OpenedGitHubPullRequest, PRIVATE_CODE_CONFLICT_MESSAGE, RequestCheck, RequestCheckContext,
    RequestCheckEvaluation, RequestCheckEvaluationState, RequestCheckPlan, RequestCheckResults,
    RequestCheckReviewer, RequestChecksOutcome, carrier_may_change, carrier_pull_request_base,
    carrier_text_digest, carries_private_request, changes_github_workflows, check_commit_message,
    closes_carrier_pull_request, ensure_approving_reviewed_head, github_recheck_at,
    github_retry_at, main_publication_contains_merge, may_carry_on_github, request_checks_message,
    request_checks_outcome, request_head_awaits_evaluation, retains_request_branch_for_carrier,
    review_delivery_belongs_to_request, review_request_comment_body, review_request_marker,
};
mod diff_stat;
pub use diff_stat::{
    DiffStat, FileDiffStat, FileLineChanges, RenameSource, RenameVisibility, RevisionDiffStat,
    RevisionDiffStatBuilder,
};
mod revisions;
pub use revisions::{RequestRevision, select_request_review_revision};
mod identity;
pub use identity::{EditRequestIdentityInput, edit_request_identity, request_identity_audit_fact};
mod discussion_anchor;
pub use discussion_anchor::{
    RequestDiffSide, RequestDiscussionAnchor, RequestDiscussionLines, RequestLinePosition,
    RequestLineRange, RequestLineTarget, carry_forward_line_range,
};
mod discussion_authors;
pub use discussion_authors::{RequestDiscussionAuthor, RequestDiscussionResolver};
mod github_review_import;
pub use github_review_import::{
    GitHubCommentPosition, GitHubCommentSubject, GitHubReviewImportSubject,
    GitHubReviewThreadState, ImportGitHubDiscussionInput, ImportGitHubReplyInput,
    OpenGitHubDiscussion, accepts_github_reviews, github_comment_anchors, github_comment_body,
    github_review_anchor, github_review_body, github_review_client_id,
    github_review_comment_client_id, github_review_id_from_client_id,
    github_thread_resolutions_to_import, github_thread_status, import_github_discussion,
    import_github_reply, reactivate_author_attention_for_github_review,
    transition_github_discussion,
};
mod github_issue_import;
pub use github_issue_import::{
    GitHubIssue, GitHubIssueComment, GitHubIssueImportResult, ImportGitHubIssueInput,
    ImportedGitHubIssue, github_issue_comment_client_id, import_github_issue,
};
mod discussions;
pub use discussions::{
    CreateRequestDiscussionInput, CreateRequestDiscussionMutation,
    CreateRequestDiscussionReplyInput, CreateRequestDiscussionReplyMutation,
    LINE_COMMENTS_NEED_SUBMISSION, MarkRequestDiscussionReadInput,
    ReopenAndReplyToRequestDiscussionInput, RequestDiscussion, RequestDiscussionMutation,
    RequestDiscussionReadState, RequestDiscussionReply, RequestDiscussionStatus,
    RequestDiscussionTransitionInput, create_request_discussion, create_request_discussion_reply,
    ensure_request_discussion_transition_allowed, mark_request_discussion_read,
    reopen_and_reply_to_request_discussion, reopen_request_discussion, resolve_request_discussion,
};
mod ask;
pub use ask::{
    AttachRequestChangeFacts, AttachRequestChangeInput, DiscardRequestChangeInput,
    GITHUB_ISSUE_REQUEST_NAME_PREFIX, NATIVE_ASK_REQUEST_NAME_PREFIX, OpenNativeAskFacts,
    OpenNativeAskInput, OpenRequestFromAskFacts, OpenRequestFromAskInput, RequestAsk,
    RequestAskOrigin, RequestReference, RequestWorkInput, attach_request_change,
    discard_unsubmitted_change, open_native_ask_request, open_request_from_ask,
    release_request_work, request_ask_handle, start_request_work,
};
mod backlog;
pub use backlog::{
    REQUEST_BACKLOG_HIDDEN_QUEUE_SECTION, RequestBacklogSort, RequestBacklogWorking,
    backlog_request_closable, request_backlog_predicate,
};
mod search;
pub use search::RequestSearch;
mod links;
pub use links::{
    CloseResolvedRequestInput, EditRequestLinksInput, LinkedRequest, NAMED_REQUEST_NOT_FOUND,
    NamedRequest, REQUEST_RESOLVES_LIMIT, RequestLink, RequestLinks, RequestLinksMutation,
    RequestResolutionRollup, ResolvingRequestSummary, StoredRequestLinks, VisibleLinkedRequest,
    can_close_resolved_by_merge, close_request_resolved_by_merge, edit_request_links,
    ensure_named_requests_within_limit,
};
mod lifecycle;
pub use lifecycle::{
    CloseRequestInput, CloseRequestMutation, RecordRequestRevisionInput,
    RecordWorkingRequestUploadInput, RequestCloseAs, RequestRevisionGitFacts,
    RequestRevisionMutation, StartRequestFacts, StartRequestInput, StartRequestMutation,
    WorkingRequestUploadMutation, close_request, record_request_revision,
    record_working_request_upload, request_main_ancestor_after_revision, start_request,
    validate_chosen_request_name, validate_request_name, validate_start_request_view,
};
mod reopen;
pub use reopen::{
    ReopenParentPin, ReopenRequestFacts, ReopenRequestInput, UNREADABLE_REOPEN_HEAD_MESSAGE,
    ensure_request_reopen_allowed, reopen_request, reopened_onto_landed_parent,
};
mod lifecycle_effects;
pub use lifecycle_effects::{
    DELETED_DRAFT_EFFECTS, DISCARDED_CHANGE_EFFECTS, DeletedDraftEffect, DiscardedChangeEffect,
    EndedRequestEffect, PublishedMergeEffect, REOPENED_REQUEST_EFFECTS, ReopenedRequestEffect,
    RequestCarrierFacts, ended_request_effects, published_merge_effect,
};
mod invitees;
pub use invitees::{
    AddRequestInviteeInput, LeaveRequestInput, REQUEST_ACTIVE_INVITEE_LIMIT,
    RemoveRequestInviteeInput, add_request_invitee, leave_request, remove_request_invitee,
};
mod main_push;
pub use main_push::{
    MAIN_PUSH_REQUEST_NAME_PREFIX, MainPushRequestFacts, MainPushRequestMutation,
    MainPushRequestName, MainPushRequestOutcome, StartMainPushRequestInput,
    is_main_push_request_name, main_push_request_attempt, main_push_request_names,
    main_push_request_title, start_main_push_draft, start_main_push_request,
};
mod limits;
pub use limits::{
    PUBLIC_OPEN_ASK_LIMIT, PUBLIC_WORKING_REQUEST_LIMIT, REQUEST_ACTIVITY_PAGE_MAX_EVENTS,
    REQUEST_ASK_TEXT_MAX_BYTES, REQUEST_DESCRIPTION_MAX_BYTES, REQUEST_DISCUSSION_BODY_MAX_BYTES,
    REQUEST_DISCUSSION_CLIENT_ID_MAX_BYTES, REQUEST_LIST_DEFAULT_PAGE_SIZE,
    REQUEST_LIST_MAX_PAGE_SIZE, REQUEST_TITLE_MAX_BYTES,
};
pub(super) use limits::{validate_body_size, validate_git_oid, validate_required};
mod model;
pub use model::{
    MainComparisonBase, Request, RequestActorRole, RequestChange, RequestCloseReason, RequestEvent,
    RequestEventKind, RequestEventPayload, RequestIdentityAuditFact, RequestInvitee,
    RequestLifecycle, RequestState, RequestTimelineMutation, StoredRequest, validate_request_facts,
};
mod queue;
pub use queue::{
    ApplyRequestAttentionInput, REQUEST_QUEUE_RULES, RequestAttention, RequestAttentionAction,
    RequestAttentionMutation, RequestAttentionReason, RequestAttentionState, RequestClaim,
    RequestQueueClassification, RequestQueueFacts, RequestQueueGroup, RequestQueueMembership,
    RequestQueueNextStep, RequestQueuePredicate, RequestQueuePredicateAtom, RequestQueueRule,
    RequestQueueSection, RequestQueueStackMember, apply_request_attention_action,
    classify_request_queue_item, reactivate_request_attention,
    reactivate_request_attention_for_stack_blocker, request_queue_group, request_queue_membership,
    request_queue_next_step, request_queue_stack_groups,
};
mod ratings;
pub use ratings::{
    CreateRequestRatingInput, REQUEST_RATING_REASON_MAX_BYTES, RequestRating,
    create_request_rating, eligible_rating_subject_user_id,
};
mod author_record;
pub use author_record::{
    AUTHOR_OUTCOME_RULES, AUTHOR_RECORD_COUNTS, AuthorHistory, AuthorOutcome, AuthorRating,
    AuthorRecord, AuthorRecordSubject, AuthorRecordTotals, AuthorRequestCondition,
    AuthorRequestFact, AuthorRequestFacts, AuthoredRequest, author_record_subject,
    author_record_viewer_can_read, author_request_outcomes,
};
mod submission;
pub use submission::{
    GitHubMergeLanding, MergeRequestInput, MergeRequestLanding, RequestLifecycleMutation,
    SubmitRequestInput, lands_with_main, merge_request, submit_request,
};

pub const REQUEST_REF_PREFIX: &str = "refs/heads/";
pub fn canonical_request_ref(request_name: &str) -> String {
    format!("{REQUEST_REF_PREFIX}{request_name}")
}

pub(super) fn next_request_activity_position(request: &Request) -> Result<u64, DomainError> {
    request
        .activity_version
        .checked_add(1)
        .ok_or_else(|| DomainError::conflict("request activity version overflow"))
}

pub(super) fn advance_request_activity(request: &mut Request) -> Result<u64, DomainError> {
    request.activity_version = next_request_activity_position(request)?;
    Ok(request.activity_version)
}

pub(super) fn ensure_request_matches(
    request: &Request,
    request_id: &str,
) -> Result<(), DomainError> {
    if request.id == request_id {
        Ok(())
    } else {
        Err(DomainError::not_found("request not found"))
    }
}

pub(super) fn ensure_event_id_available(event_id_exists: bool) -> Result<(), DomainError> {
    if event_id_exists {
        Err(DomainError::conflict("request event already exists"))
    } else {
        Ok(())
    }
}
