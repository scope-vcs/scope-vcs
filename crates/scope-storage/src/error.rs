use std::{error::Error, fmt, io};

#[derive(Debug, thiserror::Error)]
pub enum EnvelopeError {
    #[error("invalid object encryption configuration: {0}")]
    InvalidConfiguration(String),
    #[error("object encryption failed")]
    Encryption,
    #[error("object envelope is invalid: {0}")]
    InvalidEnvelope(String),
    #[error("object storage failed: {0}")]
    Backend(#[from] BackendError),
    #[error("object encryption task failed: {0}")]
    Task(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendErrorKind {
    NotFound,
    Unavailable,
}

#[derive(Debug)]
pub struct BackendError {
    kind: BackendErrorKind,
    message: String,
    source: Option<Box<dyn Error + Send + Sync>>,
}

impl BackendError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            kind: BackendErrorKind::Unavailable,
            message: message.into(),
            source: None,
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            kind: BackendErrorKind::NotFound,
            ..Self::new(message)
        }
    }

    pub(crate) fn with_source(
        message: impl Into<String>,
        source: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self {
            source: Some(Box::new(source)),
            ..Self::new(message)
        }
    }

    pub fn kind(&self) -> BackendErrorKind {
        self.kind
    }
}

impl fmt::Display for BackendError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)?;
        let mut source = self.source();
        while let Some(error) = source {
            write!(formatter, ": {error}")?;
            source = error.source();
        }
        Ok(())
    }
}

impl Error for BackendError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.source
            .as_deref()
            .map(|source| source as &(dyn Error + 'static))
    }
}

impl From<io::Error> for BackendError {
    fn from(error: io::Error) -> Self {
        let not_found = error.kind() == io::ErrorKind::NotFound;
        let mut error = Self::with_source("object storage I/O failed", error);
        if not_found {
            error.kind = BackendErrorKind::NotFound;
        }
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_error_display_includes_the_complete_source_chain() {
        #[derive(Debug, thiserror::Error)]
        #[error("dispatch failure")]
        struct DispatchError {
            #[source]
            source: io::Error,
        }

        let error = BackendError::with_source(
            "S3 get object failed",
            DispatchError {
                source: io::Error::other("runtime dropped the dispatch task"),
            },
        );

        assert_eq!(
            error.to_string(),
            "S3 get object failed: dispatch failure: runtime dropped the dispatch task"
        );
        assert_eq!(error.source().unwrap().to_string(), "dispatch failure");
    }
}
