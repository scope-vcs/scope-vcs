use crate::error::ApiError;
use axum::http::HeaderMap;
use scope_domain::requests::RequestBase;

mod headers;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RequestBasePublicationHeaders {
    pub(crate) base: RequestBase,
    pub(crate) expected_base_version: u64,
    pub(crate) expected_parent_base_version: Option<u64>,
}
