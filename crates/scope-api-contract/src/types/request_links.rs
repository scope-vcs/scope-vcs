use crate::{RequestActorSummaryResponse, RequestMergeabilityStatus, RequestState};

contract_types! {
    pub struct LinkedRequestResponse {
        pub id: String,
        pub handle: String,
        pub title: String,
        pub author: Option<RequestActorSummaryResponse>,
        pub status: RequestMergeabilityStatus,
        pub state: Option<RequestState>,
        pub revision_id: Option<String>,
    }

    pub struct RequestSourceInput {
        pub request_id: String,
        pub revision_id: String,
    }

    pub struct RequestSourceResponse {
        pub request: LinkedRequestResponse,
        pub revision_id: String,
    }

    #[derive(Default)]
    pub struct RequestLinksResponse {
        pub resolves: Vec<LinkedRequestResponse>,
        pub resolved_by: Vec<LinkedRequestResponse>,
        pub revision_id: Option<String>,
        #[serde(default)]
        pub alternatives: Vec<LinkedRequestResponse>,
        #[serde(default)]
        pub derived_from: Vec<RequestSourceResponse>,
        pub close_named: Option<LinkedRequestResponse>,
    }

    pub struct EditRequestLinksRequest {
        pub resolve: Vec<String>,
        pub stop_resolving: Vec<String>,
    }
}
