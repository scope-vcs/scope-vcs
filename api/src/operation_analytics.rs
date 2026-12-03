use crate::after_commit::AfterCommit;
use crate::{error::ApiError, state::AppState};
use scope_domain::requests::Request;
use scope_product_analytics::{
    EventSource, OperationFailureReason, ProductActor, ProductEvent, ProductOperation,
};
use scope_service_runtime::http::ErrorKind;
use std::{future::Future, sync::OnceLock, time::Instant};

pub(crate) struct ObservedOperation<'a> {
    pub(crate) actor_user_id: &'a str,
    pub(crate) operation: ProductOperation,
    pub(crate) source: EventSource,
    pub(crate) repository_id: ObservedId,
    pub(crate) request_id: ObservedId,
}

#[derive(Default)]
pub(crate) struct ObservedId(OnceLock<String>);

impl ObservedId {
    pub(crate) fn known(id: &str) -> Self {
        let observed = Self::default();
        observed.resolve(id);
        observed
    }

    pub(crate) fn resolve(&self, id: &str) {
        self.0.get_or_init(|| id.to_string());
    }
}

impl ObservedOperation<'_> {
    pub(crate) async fn run<T>(
        &self,
        state: &AppState,
        operation: impl Future<Output = Result<T, ApiError>>,
    ) -> Result<T, ApiError> {
        let started_at = Instant::now();
        let result = operation.await;
        if let Err(error) = &result {
            self.capture_failure(state, started_at, error);
        }
        result
    }

    fn capture_failure(&self, state: &AppState, started_at: Instant, error: &ApiError) {
        let mut event = ProductEvent::operation_failed(
            ProductActor::User(self.actor_user_id),
            self.operation,
            failure_reason(error.kind),
            started_at.elapsed().as_millis().min(u64::MAX as u128) as u64,
        )
        .with_source(self.source);
        if let Some(repository_id) = self.repository_id.0.get() {
            event = event.with_repository_id(repository_id);
        }
        if let Some(request_id) = self.request_id.0.get() {
            event = event.with_request_id(request_id);
        }
        state.after_commit([AfterCommit::Analytics(event)]);
    }
}

pub(crate) fn request_stack_depth(request: &Request) -> u32 {
    request.change().map_or(1, |change| change.stack_depth)
}

fn failure_reason(kind: ErrorKind) -> OperationFailureReason {
    match kind {
        ErrorKind::Unauthorized => OperationFailureReason::AuthenticationRejected,
        ErrorKind::Forbidden => OperationFailureReason::PermissionDenied,
        ErrorKind::NotFound => OperationFailureReason::NotFound,
        ErrorKind::BadRequest
        | ErrorKind::PayloadTooLarge
        | ErrorKind::RangeNotSatisfiable
        | ErrorKind::RequestTimeout => OperationFailureReason::InvalidInput,
        ErrorKind::Conflict => OperationFailureReason::Conflict,
        ErrorKind::TooManyRequests => OperationFailureReason::RateLimited,
        ErrorKind::ServiceUnavailable => OperationFailureReason::Unavailable,
        ErrorKind::Internal => OperationFailureReason::Internal,
    }
}
