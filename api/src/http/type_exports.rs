use crate::http::responses::*;
use schemars::JsonSchema;
use scope_api_contract::routes;
use scope_api_contract::{
    AccountSessionResponse, AddRequestInviteeRequest, ApproveRequestChecksRequest,
    AttachRequestChangeRequest, AuthorizeRequestAutoMergeRequest, BrowserLoginExchangeRequest,
    BrowserLoginStartRequest, BrowserLoginStartResponse, CancelRequestAutoMergeRequest,
    CliExchangeGrantExchangeRequest, CliSessionRotationRequest, CliSessionStatusResponse,
    CliSessionTokenResponse, CreateRepoRequest, CreateRepoResponse, CreateRequestAskRequest,
    CreateRequestDiscussionReplyRequest, CreateRequestDiscussionRequest,
    CreateRequestRatingRequest, DeviceLoginPollResponse, DeviceLoginStartResponse,
    DeviceLoginStatus, EditRequestIdentityRequest, EditRequestLinksRequest, ErrorCode, ErrorFields,
    ErrorResponse, FileChangeKind, FileLineChangesResponse, FinishRequestAttachmentRequest,
    GitHubAccountResponse, GitHubAccountType, GitHubCheckConclusion, GitHubCheckStatus,
    GitOidSchema, HistoryRewriteAction, HistoryRewriteRequest, LeaveRequestResponse,
    LinkedRequestResponse, MarkRequestDiscussionReadRequest, MergeRequestRequest,
    OwnerProfileResponse, PrepareRequestAttachmentRequest, PrepareRequestAttachmentResponse,
    RemoveRequestInviteeRequest, RepoChangeEvent, RepoChangeKind, RepoConfig, RepoConfigFileRule,
    RepoConfigFiles, RepoConfigHistory, RepoConfigResponse, RepoInitResponse, RepoLifecycleState,
    RepoSummaryResponse, RepositoryAccessResponse, RepositoryActor, RepositoryInviteState,
    RepositoryMemberPermissions, RequestActivityPageResponse, RequestActorRole,
    RequestActorSummaryResponse, RequestAskOriginResponse, RequestAskResponse,
    RequestAskerResponse, RequestAttachmentDerivativeKind, RequestAttachmentDerivativeResponse,
    RequestAttachmentFailureCode, RequestAttachmentFailureResponse,
    RequestAttachmentImageMetadataResponse, RequestAttachmentKind, RequestAttachmentLimitsResponse,
    RequestAttachmentListResponse, RequestAttachmentPartReceiptResponse, RequestAttachmentResponse,
    RequestAttachmentState, RequestAttachmentTargetInput, RequestAttachmentTargetKind,
    RequestAttachmentTransferResponse, RequestAttachmentUploadGrantClaims,
    RequestAttachmentVideoMetadataResponse, RequestAttentionActionRequest,
    RequestAttentionMutationResponse, RequestAttentionReason, RequestAttentionResponse,
    RequestAttentionState, RequestAuthorRatingResponse, RequestAuthorRecordResponse,
    RequestAutoMergeIntentResponse, RequestAutoMergeIntentStatus, RequestAutoMergeResponse,
    RequestAutoMergeStopReason, RequestBacklogItemResponse, RequestBacklogPageResponse,
    RequestBacklogSort, RequestBacklogWorking, RequestBase, RequestChangeResponse,
    RequestCheckEvaluationState, RequestCheckResponse, RequestCheckRunResponse,
    RequestChecksOutcome, RequestChecksResponse, RequestChildrenPageResponse, RequestCloseReason,
    RequestCloseResponse, RequestComparisonMode, RequestComparisonResponse, RequestDetailResponse,
    RequestDiffSide, RequestDiffStatResponse, RequestDiscussionAnchor,
    RequestDiscussionAnchorInput, RequestDiscussionAuthorResponse,
    RequestDiscussionChangesResponse, RequestDiscussionLatestPosition, RequestDiscussionLineRange,
    RequestDiscussionMutationResponse, RequestDiscussionPageResponse,
    RequestDiscussionReadResponse, RequestDiscussionRepliesPageResponse,
    RequestDiscussionReplyMutationResponse, RequestDiscussionReplyReferenceResponse,
    RequestDiscussionReplyResponse, RequestDiscussionResolverResponse, RequestDiscussionStatus,
    RequestDiscussionSummaryResponse, RequestEventKind, RequestEventPayload, RequestEventResponse,
    RequestGitHubPullRequestResponse, RequestGitHubPullRequestState, RequestGitHubPushResponse,
    RequestGitHubPushState, RequestIdentityAuditFact, RequestInviteeMutationResponse,
    RequestInviteeResponse, RequestLinksResponse, RequestListItemResponse, RequestListResponse,
    RequestMergeabilityResponse, RequestMergeabilityStatus, RequestMutationResponse,
    RequestPermissionsResponse, RequestQueueGroup, RequestQueueItemResponse, RequestQueueNextStep,
    RequestQueuePageResponse, RequestQueueSection, RequestRatingResponse, RequestRatingsResponse,
    RequestResolutionRollupResponse, RequestReviewBotResponse, RequestReviewBotState,
    RequestRevisionCommitResponse, RequestRevisionInspectionState, RequestRevisionListResponse,
    RequestRevisionResponse, RequestStackNavigationResponse, RequestStackNodeResponse,
    RequestStackParentResponse, RequestStackStatus, RequestState, RequestStateResponse,
    RequestSummaryResponse, RetryRequestAttachmentRequest, SessionIdentity, StartRequestRequest,
    SubmitRequestRequest, UpdateRepoMetadataRequest, UserResponse, VcsBackend, ViewDefinition,
    ViewId, ViewReaders, ViewZones, Views, ZoneId,
};
use scope_api_contract::{
    RepoConfigDependencies, RepositoryBlastRadiusEntryResponse, RepositoryBlastRadiusResponse,
    RepositoryDependencyCheckStatus, RepositoryDependencyCrossingSeverity,
    RepositoryDependencyDiffEdgeResponse, RepositoryDependencyEdgeKind,
    RepositoryDependencyEdgePrecision, RepositoryDependencyFindingResponse,
    RepositoryDependencyGapResponse, RepositoryDependencyNeighborResponse,
    RepositoryDependencyNodeCoverage, RepositoryDependencyNodeKind,
    RepositoryDependencyProjectionsResponse, RepositoryDependencyReachabilityDetailResponse,
    RepositoryDependencyReachabilityResponse, RepositoryDependencyRootKind,
    RepositoryDependencyRootResponse, RepositoryDivergentResolutionResponse,
    RepositoryFileDependencyDetailResponse, RepositoryFileDependencyMapResponse,
    RepositoryFileReachabilityEntryResponse, RepositoryFileReachabilityStatus,
    RepositoryReachabilityProfile, RepositoryRequestDependencyDiffDetailResponse,
    RepositoryRequestDependencyDiffResponse, RepositoryViewClosureCellResponse,
    RepositoryViewClosureColumnResponse, RepositoryViewClosureMatrixDetailResponse,
    RepositoryViewClosureMatrixResponse, RepositoryViewFileDependencyMapResponse,
    RepositoryViewProjectionSummaryResponse, RepositoryViewSafeFlowResponse,
    RepositoryVisibilityMoveRequest, RepositoryVisibilityWhatIfDetailResponse,
    RepositoryVisibilityWhatIfRequest, RepositoryVisibilityWhatIfResponse,
};
use std::{collections::BTreeMap, fs, path::Path};
use ts_rs::TS;

macro_rules! contract_declarations {
    ($config:expr; $($contract:ty),+ $(,)?) => {{
        vec![$(declaration::<$contract>($config)),+]
    }};
}

macro_rules! response_schemas {
    ($($response:ty),+ $(,)?) => {{
        let mut schemas = BTreeMap::new();
        $(
            let (name, response_schema) = schema::<$response>();
            assert!(
                schemas.insert(name.clone(), response_schema).is_none(),
                "duplicate API response schema {name}",
            );
        )+
        schemas
    }};
}

pub(crate) fn export_api_contract(output_path: &Path, schema_output_path: &Path) {
    let ts_config = ts_rs::Config::new().with_large_int("number");
    let type_declarations = contract_declarations!(
        &ts_config;
        ErrorCode,
        ErrorFields,
        ErrorResponse,
        ViewId,
        ZoneId,
        RepositoryActor,
        RepositoryMemberPermissions,
        RepositoryInviteState,
        RepoLifecycleState,
        VcsBackend,
        RepoChangeEvent,
        RepositoryDependencyCheckStatus,
        RepositoryDependencyCrossingSeverity,
        RepositoryDependencyGapResponse,
        RepositoryDependencyFindingResponse,
        RepositoryDependencyNodeKind,
        RepositoryDependencyEdgePrecision,
        RepositoryDependencyNodeCoverage,
        RepositoryDependencyEdgeKind,
        RepositoryDependencyNeighborResponse,
        RepositoryBlastRadiusEntryResponse,
        RepositoryBlastRadiusResponse,
        RepositoryFileDependencyDetailResponse,
        RepositoryFileDependencyMapResponse,
        RepositoryViewFileDependencyMapResponse,
        RepositoryViewSafeFlowResponse,
        RepositoryViewClosureColumnResponse,
        RepositoryViewClosureCellResponse,
        RepositoryViewClosureMatrixDetailResponse,
        RepositoryViewClosureMatrixResponse,
        RepositoryDependencyRootKind,
        RepositoryReachabilityProfile,
        RepositoryFileReachabilityStatus,
        RepositoryDependencyRootResponse,
        RepositoryFileReachabilityEntryResponse,
        RepositoryDependencyReachabilityDetailResponse,
        RepositoryDependencyReachabilityResponse,
        RepositoryVisibilityMoveRequest,
        RepositoryVisibilityWhatIfRequest,
        RepositoryVisibilityWhatIfDetailResponse,
        RepositoryVisibilityWhatIfResponse,
        RepositoryDependencyDiffEdgeResponse,
        RepositoryRequestDependencyDiffDetailResponse,
        RepositoryRequestDependencyDiffResponse,
        RepositoryDivergentResolutionResponse,
        RepositoryViewProjectionSummaryResponse,
        RepositoryDependencyProjectionsResponse,
        FileChangeKind,
        RepoConfig,
        ViewDefinition,
        ViewZones,
        ViewReaders,
        Views,
        ViewsTransition,
        RepoConfigFiles,
        RepoConfigFileRule,
        RepoConfigHistory,
        RepoConfigDependencies,
        HistoryRewriteRequest,
        HistoryRewriteAction,
        RequestActorRole,
        RequestState,
        RequestAttachmentTargetKind,
        RequestAttachmentTargetInput,
        RequestAttachmentKind,
        RequestAttachmentState,
        RequestAttachmentDerivativeKind,
        RequestAttachmentFailureCode,
        RequestAttachmentLimitsResponse,
        PrepareRequestAttachmentRequest,
        PrepareRequestAttachmentResponse,
        RequestAttachmentTransferResponse,
        RequestAttachmentPartReceiptResponse,
        FinishRequestAttachmentRequest,
        RetryRequestAttachmentRequest,
        RequestAttachmentListResponse,
        RequestAttachmentResponse,
        RequestAttachmentImageMetadataResponse,
        RequestAttachmentVideoMetadataResponse,
        RequestAttachmentDerivativeResponse,
        RequestAttachmentFailureResponse,
        RequestAttachmentUploadGrantClaims,
        GitOidSchema,
        RequestEventKind,
        AccountSessionResponse,
        UserResponse,
        SessionIdentity,
        DeviceLoginStatus,
        DeviceLoginStartResponse,
        DeviceLoginPollResponse,
        DeviceLoginCompleteResponse,
        BrowserLoginStartRequest,
        BrowserLoginStartResponse,
        BrowserLoginCompleteResponse,
        BrowserLoginExchangeRequest,
        CliSessionTokenResponse,
        CliSessionStatusResponse,
        CliSessionRotationRequest,
        CliExchangeGrantResponse,
        CliExchangeGrantExchangeRequest,
        CliSessionsResponse,
        CliSessionResponse,
        RepoSummaryResponse,
        OwnerProfileResponse,

        CreateRepoRequest,
        UpdateRepoMetadataRequest,
        CreateRepoResponse,
        DeleteRepoResponse,
        RepoInitResponse,
        RepoConfigResponse,

        RepoFileResponse,
        RepoFileContentRequest,
        RepoFilesRequest,
        RepoLanguagesRequest,
        RepoLanguageResponse,
        RepoFileContentResponse,
        RepositoryAccessResponse,
        RepositoryCollaborationResponse,
        RepositoryMemberResponse,
        RepositoryInviteResponse,
        RepositoryInviteEmailResponse,
        RepositoryInviteEmailStateResponse,
        CreateRepositoryInviteRequest,
        UpdateRepositoryMemberRequest,
        RepositoryInviteLinkResponse,
        RepositoryInviteLandingResponse,
        RepositoryInviteViewerResponse,
        AcceptRepositoryInviteResponse,
        GitHubConnectionResponse,
        GitHubConnectionDetailsResponse,
        GitHubDisconnectionResponse,
        GitHubMainPublicationResponse,
        GitHubMainPushResponse,
        GitHubMainPushStateResponse,
        SetGitHubMainPublicationRequest,
        GitHubDisconnectReasonResponse,
        GitHubAuthorizeRequest,
        GitHubAuthorizeResponse,
        GitHubSetupRequest,
        GitHubSetupResponse,
        GitHubRepositoryResponse,
        ConnectGitHubRepositoryRequest,
        SetGitHubRequiredChecksRequest,
        GitHubReviewBotResponse,
        GitHubUnlistedReviewBotResponse,
        SetGitHubReviewBotsRequest,
        GitHubReviewBotRequest,
        SetGitHubReviewBotPullRequestsRequest,
        SetGitHubReviewRequestCommentRequest,
        SetGitHubRunImportCountRequest,
        GitHubImportStateResponse,
        GitHubRunImportResponse,
        StartGitHubIssueImportRequest,
        GitHubIssueImportResponse,
        GitHubConnectionTestStepResponse,
        GitHubConnectionTestResponse,
        GitHubConnectionTestResultResponse,
        GitHubCheckRunsVerdictResponse,
        GitHubCheckRunsResponse,
        GitHubChecksResponse,
        GitHubWorkflowSummaryResponse,
        GitHubCatalogCheckResponse,
        GitHubWorkflowRunsResponse,
        GitHubWorkflowNamesResponse,
        GitHubWorkflowRunListResponse,
        GitHubWorkflowRunResponse,
        GitHubWorkflowRunDetailResponse,
        GitHubWorkflowJobResponse,
        GitHubWorkflowStepResponse,
        GitHubWorkflowJobLogResponse,
        HistoryPageRequest,
        HistoryEntryRequest,
        HistoryEntryFileDiffRequest,
        RequestFileDiffRequest,
        ReviewFileContentResponse,
        ReviewFileDiffResponse,
        HistoryPageResponse,
        HistoryEntrySummaryResponse,
        HistoryEntryKind,
        HistoryFeed,
        HistoryEntryDetailResponse,
        HistoryEntryFileResponse,
        HistoryNativeCommitsResponse,
        NativeHistoryCommitResponse,
        HistoryVisibilitySummaryResponse,
        HistoryVisibilityChangeResponse,
        CommitFileResponse,
        FileLineChangesResponse,
        RequestQueueSection,
        RequestQueueGroup,
        RequestQueueNextStep,
        RequestAttentionState,
        RequestAttentionReason,
        RequestAttentionResponse,
        RequestAttentionActionRequest,
        RequestAttentionMutationResponse,
        RequestQueueItemResponse,
        RequestQueuePageResponse,
        RequestBacklogWorking,
        RequestBacklogSort,
        RequestBacklogItemResponse,
        RequestBacklogPageResponse,
        RequestListResponse,
        RequestDetailResponse,
        RequestDiffStatResponse,
        RequestStateResponse,
        CreateRequestRatingRequest,
        RequestAuthorRatingResponse,
        RequestAuthorRecordResponse,
        RequestRatingResponse,
        RequestRatingsResponse,
        RequestMutationResponse,
        RequestListItemResponse,
        RequestBase,
        RequestStackStatus,
        RequestStackNodeResponse,
        RequestStackParentResponse,
        RequestStackNavigationResponse,
        RequestChildrenPageResponse,
        RequestComparisonMode,
        RequestComparisonResponse,
        RequestCloseReason,
        RequestAskOriginResponse,
        RequestAskerResponse,
        RequestAskResponse,
        RequestChangeResponse,
        RequestResolutionRollupResponse,
        LinkedRequestResponse,
        RequestLinksResponse,
        RequestSummaryResponse,
        RequestInviteeResponse,
        AddRequestInviteeRequest,
        RemoveRequestInviteeRequest,
        RequestInviteeMutationResponse,
        LeaveRequestResponse,
        RequestPermissionsResponse,
        RequestMergeabilityStatus,
        RequestMergeabilityResponse,
        RequestCheckEvaluationState,
        RequestChecksOutcome,
        RequestAutoMergeIntentStatus,
        RequestAutoMergeStopReason,
        AuthorizeRequestAutoMergeRequest,
        CancelRequestAutoMergeRequest,
        RequestAutoMergeIntentResponse,
        RequestAutoMergeResponse,
        GitHubCheckStatus,
        GitHubCheckConclusion,
        RequestGitHubPushState,
        RequestGitHubPushResponse,
        RequestGitHubPullRequestState,
        RequestGitHubPullRequestResponse,
        RequestReviewBotState,
        RequestReviewBotResponse,
        RequestCheckResponse,
        RequestCheckRunResponse,
        RequestChecksResponse,
        RequestEventResponse,
        RequestEventPayload,
        RequestIdentityAuditFact,
        RequestActorSummaryResponse,
        RequestDiscussionStatus,
        RequestDiscussionReplyReferenceResponse,
        RequestDiscussionReplyResponse,
        RequestDiscussionSummaryResponse,
        RequestDiscussionAnchor,
        RequestDiscussionAnchorInput,
        RequestDiffSide,
        RequestDiscussionLineRange,
        RequestDiscussionLatestPosition,
        GitHubAccountType,
        GitHubAccountResponse,
        RequestDiscussionAuthorResponse,
        RequestDiscussionResolverResponse,
        RequestRevisionCommitResponse,
        RequestRevisionInspectionState,
        RequestRevisionResponse,
        RequestRevisionListResponse,
        RequestDiscussionPageResponse,
        RequestDiscussionRepliesPageResponse,
        RequestDiscussionMutationResponse,
        RequestDiscussionReplyMutationResponse,
        RequestDiscussionChangesResponse,
        RequestDiscussionReadResponse,
        RequestActivityPageResponse,
        RequestCloseResponse,
        StartRequestRequest,
        CreateRequestAskRequest,
        AttachRequestChangeRequest,
        EditRequestLinksRequest,
        SubmitRequestRequest,
        MergeRequestRequest,
        ApproveRequestChecksRequest,
        EditRequestIdentityRequest,
        CreateRequestDiscussionRequest,
        CreateRequestDiscussionReplyRequest,
        MarkRequestDiscussionReadRequest,
        RepoChangeKind,
    );
    let schemas = response_schemas!(
        RepositoryFileDependencyMapResponse,
        RepositoryViewFileDependencyMapResponse,
        RepositoryViewClosureMatrixResponse,
        RepositoryDependencyReachabilityResponse,
        RepositoryVisibilityWhatIfRequest,
        RepositoryVisibilityWhatIfResponse,
        RepositoryRequestDependencyDiffResponse,
        RepositoryDependencyProjectionsResponse,
        ApproveRequestChecksRequest,
        AuthorizeRequestAutoMergeRequest,
        CancelRequestAutoMergeRequest,
        MergeRequestRequest,
        PrepareRequestAttachmentRequest,
        FinishRequestAttachmentRequest,
        RetryRequestAttachmentRequest,
        RequestAttachmentLimitsResponse,
        PrepareRequestAttachmentResponse,
        RequestAttachmentListResponse,
        RequestAttachmentResponse,
        AcceptRepositoryInviteResponse,
        AccountSessionResponse,
        BrowserLoginCompleteResponse,
        CliExchangeGrantResponse,
        CliSessionsResponse,
        DeleteRepoResponse,
        DeviceLoginCompleteResponse,
        ErrorResponse,
        GitHubConnectionResponse,
        GitHubConnectionTestResponse,
        GitHubChecksResponse,
        GitHubAuthorizeResponse,
        GitHubSetupResponse,
        GitHubWorkflowRunsResponse,
        GitHubWorkflowNamesResponse,
        GitHubWorkflowRunDetailResponse,
        GitHubWorkflowJobLogResponse,
        HistoryEntryDetailResponse,
        HistoryPageResponse,
        LeaveRequestResponse,
        OwnerProfileResponse,
        RepoChangeEvent,
        RepoFileContentResponse,
        RepoFileResponse,
        RepoLanguageResponse,
        RepoSummaryResponse,
        RepositoryCollaborationResponse,
        RepositoryInviteLandingResponse,
        RepositoryInviteLinkResponse,
        RepositoryInviteResponse,
        RepositoryMemberResponse,
        RequestActivityPageResponse,
        RequestAutoMergeResponse,
        RequestChecksResponse,
        RequestChildrenPageResponse,
        RequestCloseResponse,
        RequestDetailResponse,
        RequestStateResponse,
        RequestDiscussionChangesResponse,
        RequestDiscussionMutationResponse,
        RequestDiscussionPageResponse,
        RequestDiscussionReadResponse,
        RequestDiscussionRepliesPageResponse,
        RequestDiscussionReplyMutationResponse,
        RequestInviteeMutationResponse,
        RequestListResponse,
        RequestQueuePageResponse,
        RequestBacklogPageResponse,
        RequestAttentionActionRequest,
        RequestAttentionMutationResponse,
        RequestMutationResponse,
        RequestRatingResponse,
        RequestRatingsResponse,
        RequestRevisionListResponse,
        ReviewFileDiffResponse,
    );
    let declarations = [
        vec![generated_header()],
        type_declarations,
        vec![
            api_route_template_declarations(),
            api_path_builder_declaration(),
        ],
    ]
    .concat()
    .join("\n\n");

    fs::write(output_path, format!("{declarations}\n")).expect("write generated API types");
    let schema_document = with_sorted_keys(serde_json::json!({
        "generated_from": "Rust API response/request types",
        "schemas": schemas,
    }));
    fs::write(
        schema_output_path,
        format!(
            "{}\n",
            serde_json::to_string_pretty(&schema_document)
                .expect("serialize generated API schemas"),
        ),
    )
    .expect("write generated API schemas");
}

fn with_sorted_keys(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(fields) => serde_json::Value::Object(
            fields
                .into_iter()
                .collect::<std::collections::BTreeMap<_, _>>()
                .into_iter()
                .map(|(name, field)| (name, with_sorted_keys(field)))
                .collect(),
        ),
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(with_sorted_keys).collect())
        }
        scalar => scalar,
    }
}

fn api_route_template_declarations() -> String {
    let body = routes::WEB_ROUTE_TEMPLATES
        .iter()
        .map(|(name, path)| format!("  {name}: \"{path}\","))
        .collect::<Vec<_>>()
        .join("\n");
    format!("export const ApiRouteTemplates = {{\n{body}\n}} as const;")
}

fn api_path_builder_declaration() -> String {
    r#"export function buildApiPath(
  template: string,
  params: Readonly<Record<string, string>> = {},
): string {
  return template.replace(/\{([^}]+)\}/g, (_match, key: string) => {
    const value = params[key]
    if (value === undefined) throw new Error(`Missing API route parameter: ${key}`)
    return encodeURIComponent(value)
  })
}"#
    .to_string()
}

fn declaration<T: TS>(config: &ts_rs::Config) -> String {
    format!("export {}", T::decl(config))
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
}

fn schema<T: JsonSchema>() -> (String, serde_json::Value) {
    let name = T::schema_name().into_owned();
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<T>();
    let mut schema = serde_json::to_value(schema).expect("serialize generated API schema");
    schema
        .as_object_mut()
        .expect("root API schema must be an object")
        .insert(
            "$id".to_string(),
            serde_json::Value::String(format!("scope://api/{name}")),
        );
    (name, schema)
}

fn generated_header() -> String {
    [
        "// This file is generated from Rust API response/request types.",
        "// Run `pnpm generate:api-contract` from web/ to update it.",
        "// Do not edit this file by hand.",
    ]
    .join("\n")
}
