use super::client::RATE_LIMIT_MESSAGE;
use crate::error::ApiError;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

pub(crate) type UnixClock = Arc<dyn Fn() -> Result<u64, ApiError> + Send + Sync>;

pub(super) struct RateLimitPauses {
    now_unix: UnixClock,
    until_unix: Mutex<HashMap<u64, u64>>,
}

impl RateLimitPauses {
    pub(super) fn new(now_unix: UnixClock) -> Self {
        Self {
            now_unix,
            until_unix: Mutex::default(),
        }
    }

    pub(super) fn check(&self, installation_id: u64) -> Result<(), ApiError> {
        let now_unix = (self.now_unix)()?;
        let mut until_unix = self
            .until_unix
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match until_unix.get(&installation_id).copied() {
            Some(until) if now_unix < until => {
                Err(ApiError::upstream_rate_limited(RATE_LIMIT_MESSAGE, until))
            }
            Some(_) => {
                until_unix.remove(&installation_id);
                Ok(())
            }
            None => Ok(()),
        }
    }

    pub(super) fn note<T>(
        &self,
        installation_id: u64,
        answer: Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        if let Err(error) = &answer
            && let Some(reported) = error.retry_at_unix()
        {
            self.until_unix
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(installation_id)
                .and_modify(|until| *until = reported.max(*until))
                .or_insert(reported);
        }
        answer
    }
}
