use crate::{RequestActorSummaryResponse, RequestMergeabilityStatus};

contract_types! {
    pub struct LinkedRequestResponse {
        pub id: String,
        pub handle: String,
        pub title: String,
        pub author: Option<RequestActorSummaryResponse>,
        pub status: RequestMergeabilityStatus,
    }

    #[derive(Default)]
    pub struct RequestLinksResponse {
        pub resolves: Vec<LinkedRequestResponse>,
        pub resolved_by: Vec<LinkedRequestResponse>,
        pub close_named: Option<LinkedRequestResponse>,
    }

    pub struct EditRequestLinksRequest {
        pub resolve: Vec<String>,
        pub stop_resolving: Vec<String>,
    }
}
