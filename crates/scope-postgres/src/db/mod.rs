macro_rules! db_span {
    ($operation:literal $(, $($field:tt)+)?) => {
        tracing::info_span!(
            $operation,
            otel.kind = "client",
            db.system.name = "postgresql",
            db.operation.name = $operation
            $(, $($field)+)?
        )
    };
}

mod account_deletion;
mod agent_connections;
mod auth;
mod auth_invalidations;
#[cfg(any(test, feature = "seeding"))]
mod catalog_fixture;
mod clerk_user_deletions;
mod clerk_users;
mod cli_auth;
mod cli_sessions;
mod collaboration_rows;
mod connection;
pub(crate) mod dependency_analysis;
pub(crate) mod entities;
pub(crate) mod generated_ids;
mod git_push_reads;
mod git_transport_reads;
mod github;
mod homes;
#[cfg(test)]
mod transaction_cancellation_tests;
pub use github::webhook_deliveries::GitHubWebhookDelivery;
pub use github::workflow_jobs::{GitHubLogSearchRow, GitHubWorkflowJobReadJob};
mod locks;
mod maintenance;
#[cfg(test)]
mod migration_tests;
mod native_vcs;
mod repo_change_notifications;
mod repo_collaboration;
mod repo_invite_emails;
mod repo_lifecycle;
mod repo_reads;
mod repository_access;
pub(crate) mod repository_rows;
mod request_access;
mod request_asks;
pub(crate) mod sql;
pub use request_asks::{OpenNativeAskCommand, OpenRequestFromAskCommand};
mod request_approaches;
mod request_attention;
mod request_auto_merge;
mod request_backlog;
mod request_check_commits;
mod request_checks;
mod request_diff_stats;
mod request_discussion_actors;
mod request_discussion_rows;
mod request_discussions;
mod request_invitees;
mod request_lifecycle_effects;
pub use request_approaches::StartRequestLinks;
mod request_links;
mod request_media;
mod request_merge;
mod request_navigation;
mod request_queue;
mod request_ratings;
mod request_revision_rows;
mod request_rows;
mod request_search;
mod request_stack;
pub use request_navigation::RequestChildrenPage;
mod request_state;
mod request_transaction;
pub use request_transaction::{
    LockedAutoMerge, RequestCloseFacts, RequestPresentationRead, RequestTransaction,
};
mod requests;
mod stores;
#[cfg(any(test, feature = "seeding"))]
mod test_support;
mod themes;
mod visibility;
pub use visibility::{VisibilityChange, VisibilityDecision, VisibilityProposal, VisibilityRequest};

pub use crate::migrations::{MigrationLimits, MigrationPlan, PendingMigration};
pub use account_deletion::{AccountDeletionChange, AccountDeletionError, DeletedAccount};
pub use agent_connections::{AgentConnection, AgentUser};
pub use auth_invalidations::{AuthInvalidation, AuthInvalidationFeed};
#[cfg(any(test, feature = "seeding"))]
pub use catalog_fixture::CatalogFixture;
pub use clerk_users::{
    DEV_CONTRIBUTOR_ID, DEV_MAINTAINER_ID, DEV_SEED_USER_ID, scope_user_id_for_auth_identity,
};
pub use cli_auth::{
    BrowserLoginCompletion, CliSessionRotation, CliSessionSummary, CreateCliExchangeGrantCommand,
    DeviceLoginPoll, NewCliSession, StartBrowserLoginCommand, StartDeviceLoginCommand,
    VerifiedCliSession,
};
use connection::begin_metadata_read_snapshot;
#[cfg(test)]
use connection::connect_postgres_store;
pub use connection::{DEFAULT_METADATA_POOL_MAX_CONNECTIONS, MetadataPoolConfig};
pub use dependency_analysis::{
    DependencyAnalysisClaim, DependencyCompletion, DependencyFailureKind, DependencyGraphCacheKey,
    DependencySnapshotFile, MaintainerDependencyGraphState, ProjectedViewGraphState,
    StoredRequestDependencyDiff, ViewDependencyProjectionRecord, ViewProjectionIdentity,
    ViewProjectionWriteInput, native_snapshot_files,
};
use generated_ids::GeneratedIdKind;
pub use git_push_reads::GitPushState;
pub use git_transport_reads::GitReadSource;
pub use github::check_runs::{
    AppliedGitHubCheckRead, GitHubCheckChanges, GitHubCheckCommit, GitHubCheckRefreshCandidate,
    SettledGitHubCheck,
};
pub use github::connections::GitHubConnectionRead;
pub use github::issue_imports::{
    GitHubIssueToImport, ImportGitHubIssuesCommand, SkippedGitHubIssue,
};
pub use github::pull_requests::GitHubPullRequestFinish;
pub use github::pushes::GitHubPushStanding;
pub use github::read_queue::GitHubJobOutcome;
pub use github::repo_imports::ImportGitHubRepositoryCommand;
pub use github::review_bot_statuses::GitHubReviewBotReconcile;
pub use github::review_imports::thread_resolutions::GitHubThreadSync;
pub use github::review_imports::{
    GitHubImportedComment, GitHubReviewImport, GitHubReviewImportFinish, GitHubReviewImportJob,
    GitHubThreadTransition, ImportGitHubReviewCommand, QueueGitHubReviewImport,
    TransitionGitHubDiscussionCommand,
};
pub use github::skipped_reviews::{GitHubUnlistedReviewBot, SkipGitHubReview};
pub use github::workflow_job_log_reads::GitHubJobLogReadJob;
pub use github::workflow_retention::{
    GitHubWorkflowRetentionCursor, GitHubWorkflowRetentionPage, GitHubWorkflowRunKey,
};
pub use github::workflow_runs::{
    GitHubWorkflowRunCursor, GitHubWorkflowRunDetailRead, GitHubWorkflowRunPageQuery,
    GitHubWorkflowRunRead, GitHubWorkflowRunReadJob, GitHubWorkflowRunReference,
};
pub use homes::{HomeRead, HomeTarget};
use locks::acquire_aggregate_lock;
pub use maintenance::{
    apply_maintenance_migrations, migration_plan, migration_preflight, verify_schema,
};
pub use native_vcs::integrity as native_integrity;
pub use native_vcs::{
    GitHubMainClaim, GitHubMainLanding, GitHubMergeParents, LandedGitHubMain, NativeAnchorQuery,
    NativeAnchorScope, NativeAnchorTarget, NativeArchiveLocation, NativeAuthorFilter, NativeChange,
    NativeChangeQuery, NativeChangeSummary, NativeChangeWindow, NativeChangeZone,
    NativeCheckoutSnapshot, NativeCommit, NativeDeltaPage, NativeDeltaPageLimit, NativeDeltaSource,
    NativeExportSnapshot, NativeExportZone, NativeGitAnchor, NativeGitAnchors, NativeGitCommit,
    NativeHistoryCoverage, NativeHistoryPrune, NativeHistoryRetention, NativeHistorySegment,
    NativeInlineCandidate, NativeInlineReplacement, NativeMainPosition, NativeMainState,
    NativeManifestChunkMeta, NativeManifestIndex, NativeMergeHistory, NativeObjectLocation,
    NativeObjectPayload, NativeObjectWrite, NativePathState, NativePendingSlab, NativePushAttempt,
    NativePushResult, NativeReplayLimits, NativeRequestGitTip, NativeRequestRevision,
    NativeRequestTipScope, NativeRequestUpload, NativeRotationCursor, NativeSlabRecord,
    NativeSlabReplacement, NativeSlabWrite, NativeStoredObject, NativeUploadTicket,
    NativeZoneCommit, NativeZoneFrontier, NativeZoneHead, NativeZoneOps, NativeZoneSeqs,
    compose_ops, native_state_key,
};
pub use native_vcs::{NativePathAt, NativeRevisionPage};
pub use repo_change_notifications::RepoChangeListener;
pub use repo_collaboration::{
    CreateRepositoryInviteMutation, IssueRepositoryInviteLinkCommand,
    RepositoryCollaborationMutation, RepositoryCollaborationRead,
    UpdateRepositoryMemberPermissionsCommand,
};
pub use repo_invite_emails::{RepositoryInviteEmailDelivery, RequestRepositoryInviteEmailCommand};
pub use repo_lifecycle::CreateRepositoryCommand;
pub use repo_lifecycle::RepositoryMetadataUpdate;
pub use repo_reads::RepoSummaryRead;
pub use repository_access::RepositoryReadPolicy;
use repository_rows::repository_from_model;
pub use request_attention::{ApplyRequestAttentionCommand, RequestAttentionResult};
pub use request_auto_merge::{
    AuthorizeRequestAutoMergeCommand, CancelRequestAutoMergeCommand,
    ClaimDueRequestAutoMergesCommand, ClaimedRequestAutoMerge, ReleaseRequestAutoMergeClaimCommand,
    StopClaimedRequestAutoMergeCommand,
};
pub use request_backlog::{
    RequestBacklogCursor, RequestBacklogPage, RequestBacklogPageQuery, RequestBacklogRow,
};
pub use request_check_commits::RebuildCheckCommitCommand;
pub use request_checks::{
    ApproveRequestChecksCommand, RecordRequestChecksCommand, RequestChecksMutation,
};
pub use request_discussion_actors::RequestDiscussionActors;
pub use request_discussion_rows::RequestDiscussionReplyReadModel;
pub use request_discussions::{
    RequestDiscussionReadBatch, RequestDiscussionReadModel, RequestDiscussionsPageQuery,
};
pub use request_invitees::{
    AddRequestInviteeCommand, LeaveRequestCommand, RemoveRequestInviteeCommand, RequestInviteeRead,
};
pub use request_media::{
    AttachmentUploadSession, CompleteRequestAttachmentProcessingCommand,
    CompletedRequestAttachmentDerivative, FailRequestAttachmentProcessingCommand,
    FinishRequestAttachmentUploadCommand, MediaLeaseMutation, PrepareRequestAttachmentCommand,
    PreparedRequestAttachment, RequestMediaObjectTarget, ReserveUploadPartResult, StorePartResult,
    ValidateRequestAttachmentSourceCommand,
};
pub use request_merge::{
    ExpectedGitHubCheckRead, ExpectedRequestAutoMerge, ExpectedRequestCheckEvaluation,
    ExpectedRequestMergeEvidence,
};
pub use request_merge::{
    MergerView, NativeRequestMergeCommand, NativeRequestMergeMutation, RejectedMerge,
};
pub use request_queue::{
    RequestQueueBootstrapPages, RequestQueueBootstrapQuery, RequestQueueCursor, RequestQueuePage,
    RequestQueuePageQuery, RequestQueueRow,
};
pub use request_rows::{RequestListCursor, RequestListPageQuery, RequestListRow};
pub use request_stack::{
    RequestBasePublicationFacts, RequestParentPublicationFacts, RequestStackChildFacts,
};
pub use request_state::RequestStateSnapshot;
use sql::{decode_json, encode_json};
pub use stores::{
    AdminStore, AuthStore, JobStore, MediaStore, MetadataStore, NativeVcsStore, RepositoryStore,
    RequestStore,
};
#[cfg(any(test, feature = "test-support"))]
pub use test_support::{
    HeldRemoval, TestDatabaseTarget, public_request_catalog, public_start_input,
    start_public_request,
};
pub use themes::{RepoThemeTarget, ThemeRead};
