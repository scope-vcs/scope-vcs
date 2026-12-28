use crate::{
    RequestActorSummaryResponse, RequestAttentionReason, RequestAttentionState,
    RequestListItemResponse, RequestQueueGroup, RequestQueueNextStep,
};

contract_types! {
    pub struct RequestQueuePageResponse {
        pub requests: Vec<RequestQueueItemResponse>,
        pub next_cursor: Option<String>,
        pub next_attention_at_unix: Option<u64>,
    }

    pub struct RequestQueueBootstrapResponse {
        pub active: RequestQueuePageResponse,
        pub unclaimed: RequestQueuePageResponse,
        pub set_aside: RequestQueuePageResponse,
        pub done: RequestQueuePageResponse,
    }

    pub struct RequestCheckTriageResponse {
        pub can_approve: bool,
        pub changes_github_workflows: bool,
        pub changes_build_scripts: bool,
        pub private_request_on_public_github: bool,
    }

    pub struct RequestQueueItemResponse {
        pub attention_at_unix: u64,
        #[serde(default)]
        pub approach_ids: Vec<String>,
        pub approach_title: Option<String>,
        #[serde(default)]
        pub open_approaches: u32,
        pub request: RequestListItemResponse,
        pub author: Option<RequestActorSummaryResponse>,
        pub author_record: Option<RequestAuthorRecordResponse>,
        pub attention: RequestAttentionResponse,
        pub claimer: Option<RequestActorSummaryResponse>,
        pub next_step: RequestQueueNextStep,
        pub check_triage: Option<RequestCheckTriageResponse>,
    }

    #[serde(tag = "kind", rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(tag = "kind", rename_all = "snake_case"))]
    pub enum RequestAuthorRecordResponse {
        FirstRequest,
        History {
            merged: u64,
            closed: u64,
            withdrawn: u64,
            other_open: u64,
            rating: Option<RequestAuthorRatingResponse>,
        },
    }

    pub struct RequestAuthorRatingResponse {
        pub score_sum: u64,
        pub count: u64,
    }

    pub struct RequestAttentionResponse {
        pub group: RequestQueueGroup,
        pub stack_group: RequestQueueGroup,
        pub state: RequestAttentionState,
        pub reason: RequestAttentionReason,
        pub activity_version: u64,
        pub through_activity_version: u64,
        pub snoozed_until_unix: Option<u64>,
        pub revision: u64,
        pub can_claim: bool,
        pub can_set_aside: bool,
        pub can_restore: bool,
        pub can_release: bool,
    }

    pub struct RequestAttentionMutationResponse {
        pub attention: RequestAttentionResponse,
        pub claimer: Option<RequestActorSummaryResponse>,
        pub next_step: RequestQueueNextStep,
    }

    #[serde(tag = "action", rename_all = "snake_case")]
    #[cfg_attr(feature = "ts", ts(tag = "action", rename_all = "snake_case"))]
    pub enum RequestAttentionActionRequest {
        Claim {
            expected_activity_version: u64,
        },
        Wait {
            expected_activity_version: u64,
        },
        Settle {
            expected_activity_version: u64,
        },
        Snooze {
            expected_activity_version: u64,
            until_unix: u64,
        },
        Restore {
            expected_activity_version: u64,
        },
        Release {
            expected_activity_version: u64,
        },
        Acknowledge {
            expected_activity_version: u64,
        },
    }
}
