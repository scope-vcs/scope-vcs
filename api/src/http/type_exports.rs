use crate::http::responses::*;
use schemars::JsonSchema;
use scope_api_contract::*;
use std::{collections::BTreeMap, fs, path::Path};
use ts_rs::{TS, TypeVisitor};

#[derive(Default)]
struct Declarations {
    config: ts_rs::Config,
    types: BTreeMap<String, String>,
}

impl TypeVisitor for Declarations {
    fn visit<T: TS + ?Sized + 'static>(&mut self) {
        if T::output_path().is_none() {
            return;
        }
        let name = T::ident(&self.config);
        let declaration = format!("export {}", T::decl(&self.config));
        if let Some(existing) = self.types.get(&name) {
            assert_eq!(
                existing, &declaration,
                "conflicting declarations for {name}"
            );
            return;
        }
        self.types.insert(name, declaration);
        T::visit_dependencies(self);
    }
}

pub(crate) fn export_api_contract(output_path: &Path, schema_output_path: &Path) {
    let mut declarations = Declarations {
        config: ts_rs::Config::new().with_large_int("number"),
        ..Default::default()
    };
    let mut generator = schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator();
    let mut schemas = BTreeMap::new();
    macro_rules! contract {
        (validated { $($validated:ty),+ $(,)? } types { $($other:ty),+ $(,)? }) => {
            $(
                declarations.visit::<$validated>();
                let name = <$validated>::schema_name();
                let schema = generator.subschema_for::<$validated>();
                assert!(schemas.insert(name, schema).is_none(), "duplicate API schema");
            )+
            $(declarations.visit::<$other>();)+
        };
    }
    contract! {
        validated {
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
            RequestQueueBootstrapResponse,
            RequestBacklogPageResponse,
            RequestAttentionActionRequest,
            RequestAttentionMutationResponse,
            RequestMutationResponse,
            RequestRatingResponse,
            RequestRatingsResponse,
            RequestRevisionListResponse,
            ReviewFileDiffResponse,
        }
        types {
            RequestAttachmentUploadGrantClaims,
            DeviceLoginStartResponse,
            DeviceLoginPollResponse,
            BrowserLoginStartRequest,
            BrowserLoginStartResponse,
            BrowserLoginExchangeRequest,
            CliSessionTokenResponse,
            CliSessionStatusResponse,
            CliSessionRotationRequest,
            CliExchangeGrantExchangeRequest,
            CreateRepoRequest,
            UpdateRepoMetadataRequest,
            CreateRepoResponse,
            RepoConfigResponse,
            RepoFileContentRequest,
            RepoFilesRequest,
            RepoLanguagesRequest,
            CreateRepositoryInviteRequest,
            UpdateRepositoryMemberRequest,
            SetGitHubMainPublicationRequest,
            GitHubAuthorizeRequest,
            GitHubSetupRequest,
            ConnectGitHubRepositoryRequest,
            SetGitHubRequiredChecksRequest,
            SetGitHubReviewBotsRequest,
            SetGitHubReviewBotPullRequestsRequest,
            SetGitHubReviewRequestCommentRequest,
            SetGitHubRunImportCountRequest,
            StartGitHubIssueImportRequest,
            HistoryPageRequest,
            HistoryEntryRequest,
            HistoryEntryFileDiffRequest,
            RequestFileDiffRequest,
            RequestQueueSection,
            RequestBacklogWorking,
            RequestBacklogSort,
            CreateRequestRatingRequest,
            AddRequestInviteeRequest,
            RemoveRequestInviteeRequest,
            StartRequestRequest,
            CreateRequestAskRequest,
            AttachRequestChangeRequest,
            EditRequestLinksRequest,
            SubmitRequestRequest,
            EditRequestIdentityRequest,
            CreateRequestDiscussionRequest,
            CreateRequestDiscussionReplyRequest,
            MarkRequestDiscussionReadRequest,
        }
    }

    let declarations = std::iter::once(generated_header())
        .chain(declarations.types.into_values())
        .chain([
            api_route_template_declarations(),
            api_path_builder_declaration(),
        ])
        .collect::<Vec<_>>()
        .join("\n\n");
    fs::write(output_path, format!("{declarations}\n")).expect("write generated API types");

    let mut document = serde_json::json!({
        "$defs": generator.take_definitions(true),
        "schemas": schemas,
    });
    document.sort_all_objects();
    fs::write(schema_output_path, document.to_string()).expect("write generated API schemas");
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

fn generated_header() -> String {
    [
        "// This file is generated from Rust API response/request types.",
        "// Run `pnpm generate:api-contract` from web/ to update it.",
        "// Do not edit this file by hand.",
    ]
    .join("\n")
}
