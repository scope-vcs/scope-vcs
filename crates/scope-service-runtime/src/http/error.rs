use axum::{
    Json,
    http::{
        HeaderName, HeaderValue, StatusCode,
        header::{ACCEPT_RANGES, CONTENT_RANGE},
    },
    response::{IntoResponse, Response},
};
use scope_api_contract::{ErrorCode, ErrorResponse};

pub const INTERNAL_MESSAGE: &str = "Scope hit an internal error.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    BadRequest,
    Conflict,
    Forbidden,
    Internal,
    NotFound,
    PayloadTooLarge,
    RangeNotSatisfiable,
    RequestTimeout,
    ServiceUnavailable,
    TooManyRequests,
    Unauthorized,
}

impl ErrorKind {
    pub fn status(self) -> StatusCode {
        match self {
            ErrorKind::BadRequest => StatusCode::BAD_REQUEST,
            ErrorKind::Conflict => StatusCode::CONFLICT,
            ErrorKind::Forbidden => StatusCode::FORBIDDEN,
            ErrorKind::Internal => StatusCode::INTERNAL_SERVER_ERROR,
            ErrorKind::NotFound => StatusCode::NOT_FOUND,
            ErrorKind::PayloadTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            ErrorKind::RangeNotSatisfiable => StatusCode::RANGE_NOT_SATISFIABLE,
            ErrorKind::RequestTimeout => StatusCode::REQUEST_TIMEOUT,
            ErrorKind::ServiceUnavailable => StatusCode::SERVICE_UNAVAILABLE,
            ErrorKind::TooManyRequests => StatusCode::TOO_MANY_REQUESTS,
            ErrorKind::Unauthorized => StatusCode::UNAUTHORIZED,
        }
    }

    pub const fn code(self) -> ErrorCode {
        match self {
            ErrorKind::BadRequest => ErrorCode::BadRequest,
            ErrorKind::Conflict => ErrorCode::Conflict,
            ErrorKind::Forbidden => ErrorCode::Forbidden,
            ErrorKind::Internal => ErrorCode::Internal,
            ErrorKind::NotFound => ErrorCode::NotFound,
            ErrorKind::PayloadTooLarge => ErrorCode::PayloadTooLarge,
            ErrorKind::RangeNotSatisfiable => ErrorCode::RangeNotSatisfiable,
            ErrorKind::RequestTimeout => ErrorCode::RequestTimeout,
            ErrorKind::ServiceUnavailable => ErrorCode::ServiceUnavailable,
            ErrorKind::TooManyRequests => ErrorCode::TooManyRequests,
            ErrorKind::Unauthorized => ErrorCode::Unauthorized,
        }
    }

    const fn retryable(self) -> bool {
        matches!(
            self,
            ErrorKind::ServiceUnavailable | ErrorKind::TooManyRequests
        )
    }
}

#[derive(Clone, Debug)]
pub struct ServiceError {
    kind: ErrorKind,
    code: ErrorCode,
    message: String,
    headers: Vec<(HeaderName, HeaderValue)>,
}

impl ServiceError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            code: kind.code(),
            message: message.into(),
            headers: Vec::new(),
        }
    }

    pub fn internal(diagnostic: impl Into<String>) -> Self {
        let diagnostic = diagnostic.into();
        tracing::error!(%diagnostic, "service request failed");
        Self::new(ErrorKind::Internal, INTERNAL_MESSAGE)
    }

    pub fn range_not_satisfiable(size_bytes: u64) -> Self {
        let mut error = Self::new(
            ErrorKind::RangeNotSatisfiable,
            format!("requested range is outside the {size_bytes} byte object"),
        );
        error
            .headers
            .push((ACCEPT_RANGES, HeaderValue::from_static("bytes")));
        #[expect(clippy::expect_used)]
        error.headers.push((
            CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes */{size_bytes}"))
                .expect("a decimal byte count is a valid header value"),
        ));
        error
    }

    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    pub fn status(&self) -> StatusCode {
        self.kind.status()
    }

    pub fn with_code(mut self, code: ErrorCode) -> Self {
        self.code = code;
        self
    }
}

macro_rules! message_errors {
    ($($name:ident => $kind:ident),+ $(,)?) => {
        impl ServiceError {$(
            pub fn $name(message: impl Into<String>) -> Self {
                Self::new(ErrorKind::$kind, message)
            }
        )+}
    };
}

message_errors! {
    bad_request => BadRequest,
    conflict => Conflict,
    forbidden => Forbidden,
    not_found => NotFound,
    payload_too_large => PayloadTooLarge,
    request_timeout => RequestTimeout,
    too_many_requests => TooManyRequests,
    unauthorized => Unauthorized,
    unavailable => ServiceUnavailable,
}

impl IntoResponse for ServiceError {
    fn into_response(self) -> Response {
        let mut body = ErrorResponse::new(self.code, self.message);
        body.retryable = self.kind.retryable();
        let mut response = (self.kind.status(), Json(body)).into_response();
        for (name, value) in self.headers {
            response.headers_mut().insert(name, value);
        }
        response
    }
}

#[cfg(feature = "postgres")]
pub fn postgres_error_kind(kind: scope_postgres::error::PostgresErrorKind) -> ErrorKind {
    use scope_postgres::error::PostgresErrorKind;
    match kind {
        PostgresErrorKind::AttachmentUploadExpired
        | PostgresErrorKind::Conflict
        | PostgresErrorKind::RepositoryMoved
        | PostgresErrorKind::MergeTurnLost => ErrorKind::Conflict,
        PostgresErrorKind::InvalidInput => ErrorKind::BadRequest,
        PostgresErrorKind::PermissionDenied => ErrorKind::Forbidden,
        PostgresErrorKind::Internal
        | PostgresErrorKind::Deadlock
        | PostgresErrorKind::SerializationFailure => ErrorKind::Internal,
        PostgresErrorKind::NotFound => ErrorKind::NotFound,
        PostgresErrorKind::Unavailable => ErrorKind::ServiceUnavailable,
        PostgresErrorKind::ResourceExhausted => ErrorKind::TooManyRequests,
        PostgresErrorKind::Unauthenticated | PostgresErrorKind::CliSessionRevokedForReuse => {
            ErrorKind::Unauthorized
        }
    }
}

impl From<std::time::SystemTimeError> for ServiceError {
    fn from(error: std::time::SystemTimeError) -> Self {
        Self::internal(error.to_string())
    }
}

#[cfg(feature = "postgres")]
impl From<scope_postgres::error::PostgresError> for ServiceError {
    fn from(error: scope_postgres::error::PostgresError) -> Self {
        use scope_postgres::error::PostgresErrorKind;

        let expired = error.kind == PostgresErrorKind::AttachmentUploadExpired;
        let error = match postgres_error_kind(error.kind) {
            ErrorKind::Internal => Self::internal(error.message),
            kind @ ErrorKind::BadRequest
            | kind @ ErrorKind::Conflict
            | kind @ ErrorKind::Forbidden
            | kind @ ErrorKind::NotFound
            | kind @ ErrorKind::PayloadTooLarge
            | kind @ ErrorKind::RangeNotSatisfiable
            | kind @ ErrorKind::RequestTimeout
            | kind @ ErrorKind::ServiceUnavailable
            | kind @ ErrorKind::TooManyRequests
            | kind @ ErrorKind::Unauthorized => Self::new(kind, error.message),
        };
        if expired {
            error.with_code(ErrorCode::AttachmentUploadExpired)
        } else {
            error
        }
    }
}
