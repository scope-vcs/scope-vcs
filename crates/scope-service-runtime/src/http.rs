mod error;

pub use error::{ErrorKind, INTERNAL_MESSAGE, ServiceError};

#[cfg(feature = "postgres")]
pub use error::postgres_error_kind;
