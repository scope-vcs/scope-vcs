use crate::{id::ObjectId, request_guard::RequestPathRejection};
use scope_domain::policy::ScopePath;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum VcsError {
    #[error("malformed {0}")]
    Malformed(&'static str),
    #[error("authentication failed for {0}")]
    Authentication(&'static str),
    #[error("integrity check failed for {0}")]
    Integrity(&'static str),
    #[error("unsupported format version {0}")]
    UnsupportedVersion(u16),
    #[error("object {0} is missing")]
    MissingObject(ObjectId),
    #[error("compression failed: {0}")]
    Compression(String),
    #[error("secure random source unavailable")]
    Randomness,
    #[error("invalid delta: {0}")]
    InvalidDelta(String),
    #[error("path {0} is stored in more than one zone or shadows another file")]
    OverlappingPath(ScopePath),
    #[error("view {0} is not defined")]
    UnknownView(String),
    #[error("invalid zone transfer: {0}")]
    InvalidTransfer(String),
    #[error("{0}")]
    RequestRejected(RequestPathRejection),
    #[error("{} unresolved conflicts block canonical merge", .0.len())]
    UnresolvedConflicts(Vec<ScopePath>),
}

pub(crate) fn random_bytes<const N: usize>() -> Result<[u8; N], VcsError> {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes).map_err(|_| VcsError::Randomness)?;
    Ok(bytes)
}
