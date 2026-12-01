use crate::{
    RequestActorSummaryResponse, RequestAskOriginResponse, RequestAskerResponse,
    RequestBacklogSort, RequestBacklogWorking, ViewId,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RequestBacklogPageResponse {
    pub requests: Vec<RequestBacklogItemResponse>,
    pub next_cursor: Option<String>,
    pub total: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct RequestBacklogItemResponse {
    pub id: String,
    pub handle: String,
    pub title: String,
    pub view: ViewId,
    pub origin: RequestAskOriginResponse,
    pub asker: Option<RequestAskerResponse>,
    pub asked_at_unix: u64,
    pub worker: Option<RequestActorSummaryResponse>,
    pub message_count: u64,
    pub resolving_total: u64,
    pub resolving_merged: u64,
    pub can_close: bool,
}

#[derive(Debug, Deserialize)]
pub struct RequestBacklogQuery {
    pub search: Option<String>,
    pub working: Option<RequestBacklogWorking>,
    pub sort: Option<RequestBacklogSort>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
    pub view: Option<crate::ViewId>,
}
