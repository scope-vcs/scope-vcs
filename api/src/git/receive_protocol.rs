use crate::error::ApiError;
use axum::body::{Body, BodyDataStream, Bytes};
use futures_util::{StreamExt, stream};
use std::time::Duration;

const MAX_COMMAND_BYTES: usize = 1024 * 1024;

pub(crate) fn replay(prefix: Vec<u8>, rest: BodyDataStream) -> Body {
    let prefix = Bytes::from(prefix);
    Body::from_stream(stream::once(async move { Ok::<_, axum::Error>(prefix) }).chain(rest))
}

pub(crate) async fn read_command_prefix<T>(
    body: Body,
    deadline: Duration,
    parse: impl Fn(&[u8]) -> Result<Option<T>, ApiError>,
) -> Result<(T, Vec<u8>, BodyDataStream), ApiError> {
    let deadline = tokio::time::Instant::now() + deadline;
    let mut chunks = body.into_data_stream();
    let mut buffered = Vec::new();
    loop {
        if let Some(parsed) = parse(&buffered)? {
            return Ok((parsed, buffered, chunks));
        }
        if buffered.len() > MAX_COMMAND_BYTES {
            return Err(ApiError::payload_too_large(
                "git receive-pack commands are too large",
            ));
        }
        let Ok(chunk) = tokio::time::timeout_at(deadline, chunks.next()).await else {
            return Err(ApiError::infrastructure_unavailable(
                "git request upload timed out",
            ));
        };
        match chunk {
            Some(Ok(chunk)) => buffered.extend_from_slice(&chunk),
            Some(Err(error)) => {
                return Err(ApiError::bad_request(format!(
                    "invalid Git receive-pack body: {error}"
                )));
            }
            None => {
                return Err(ApiError::bad_request(
                    "git receive-pack body ended before its commands",
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests;
