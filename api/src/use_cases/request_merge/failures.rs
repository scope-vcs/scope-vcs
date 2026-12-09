use crate::error::{ApiError, ErrorKind};

pub(crate) enum RequestMergeFailure {
    Other(ApiError),
    MergeConflict(ApiError),
    Settled(ApiError),
}

impl RequestMergeFailure {
    pub(super) fn is_conflict(&self) -> bool {
        matches!(self, Self::Other(error) if error.kind == ErrorKind::Conflict)
    }

    pub(crate) fn error(&self) -> &ApiError {
        match self {
            Self::Other(error) | Self::MergeConflict(error) | Self::Settled(error) => error,
        }
    }

    pub(super) fn into_api_error(self) -> ApiError {
        match self {
            Self::Other(error) | Self::MergeConflict(error) | Self::Settled(error) => error,
        }
    }
}

impl From<ApiError> for RequestMergeFailure {
    fn from(error: ApiError) -> Self {
        Self::Other(error)
    }
}

impl From<scope_postgres::error::PostgresError> for RequestMergeFailure {
    fn from(error: scope_postgres::error::PostgresError) -> Self {
        Self::Other(error.into())
    }
}
