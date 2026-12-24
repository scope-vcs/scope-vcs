use axum::{body::Bytes, http::HeaderMap, response::Response};
use futures_util::{Stream, StreamExt as _};
use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use tracing::{Instrument as _, Span};

tokio::task_local! {
    static FETCH: Shared;
}

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Option<Timing>>>);

impl Shared {
    fn with<T>(&self, change: impl FnOnce(&mut Option<Timing>) -> T) -> T {
        change(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

struct Finish(Shared);

impl Drop for Finish {
    fn drop(&mut self) {
        drop(self.0.with(Option::take));
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Phase {
    Request,
    Admission,
    Negotiation,
    Metadata,
    Slabs,
    Materialize,
    UploadPack,
    ReceivePack,
    Inspect,
    Store,
    Publish,
}

const PHASES: usize = Phase::Publish as usize + 1;

struct Timing {
    service: &'static str,
    span: Span,
    start: Instant,
    since: Instant,
    phase: Phase,
    reason: &'static str,
    path: &'static str,
    outcome: &'static str,
    elapsed: [Duration; PHASES],
    slabs: usize,
    wire_bytes: Option<usize>,
}

impl Timing {
    fn enter(&mut self, phase: Phase) {
        let now = Instant::now();
        self.elapsed[self.phase as usize] += now.duration_since(self.since);
        self.since = now;
        self.phase = phase;
    }
}

impl Drop for Timing {
    fn drop(&mut self) {
        self.enter(self.phase);
        self.span.in_scope(|| {
            let us = |phase: Phase| self.elapsed[phase as usize].as_micros() as u64;
            tracing::info!(
                outcome = self.outcome,
                phase = ?self.phase,
                operation = self.reason,
                materialization_path = self.path,
                elapsed_us = self.since.duration_since(self.start).as_micros() as u64,
                request_us = us(Phase::Request),
                admission_us = us(Phase::Admission),
                negotiation_us = us(Phase::Negotiation),
                metadata_us = us(Phase::Metadata),
                wire_bytes = self.wire_bytes,
                slabs = self.slabs,
                slab_us = us(Phase::Slabs),
                materialize_us = us(Phase::Materialize),
                upload_pack_us = us(Phase::UploadPack),
                receive_pack_us = us(Phase::ReceivePack),
                inspect_us = us(Phase::Inspect),
                store_us = us(Phase::Store),
                publish_us = us(Phase::Publish),
                "Git {} timing",
                self.service
            );
        });
    }
}

fn edge_id(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("x-railway-request-id")
        .and_then(|value| value.to_str().ok())
        .filter(|id| {
            (1..=64).contains(&id.len())
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
}

pub(super) async fn trace(headers: &HeaderMap, work: impl Future<Output = Response>) -> Response {
    let span = tracing::info_span!("git_fetch",
        fetch_id = scope_service_runtime::random_hex("", 12).ok(),
        railway_request_id = edge_id(headers),
        protocol = ?super::GitProtocol::of(headers),
    );
    timed(("upload-pack", "unparsed"), span, async {
        let response = work.await;
        update(|timer| timer.outcome = "early_response");
        response
    })
    .await
}

pub(super) async fn trace_push(
    headers: &HeaderMap,
    operation: &'static str,
    work: impl Future<Output = Response>,
) -> Response {
    let span = tracing::info_span!("git_push", railway_request_id = edge_id(headers));
    timed(("receive-pack", operation), span, async {
        let response = work.await;
        let succeeded = response.status().is_success();
        update(|timer| timer.outcome = if succeeded { "completed" } else { "refused" });
        response
    })
    .await
}

async fn timed(
    (service, reason): (&'static str, &'static str),
    span: Span,
    work: impl Future<Output = Response>,
) -> Response {
    let start = Instant::now();
    let timing = Timing {
        service,
        span: span.clone(),
        start,
        since: start,
        phase: Phase::Request,
        reason,
        path: "undecided",
        outcome: "cancelled",
        elapsed: [Duration::ZERO; PHASES],
        slabs: 0,
        wire_bytes: None,
    };
    let shared = Shared(Arc::new(Mutex::new(Some(timing))));
    let _finish = Finish(shared.clone());
    FETCH.scope(shared, work).instrument(span).await
}

fn update(change: impl FnOnce(&mut Timing)) {
    FETCH
        .try_with(|shared| shared.with(|timing| timing.as_mut().map(change)))
        .map(drop)
        .unwrap_or_default();
}

pub(crate) fn inherit<T>(work: impl Future<Output = T>) -> impl Future<Output = T> {
    FETCH.scope(FETCH.try_with(Shared::clone).unwrap_or_default(), work)
}

pub(super) fn wire_bytes(bytes: usize) {
    update(|timer| timer.wire_bytes = Some(bytes));
}

pub(crate) fn phase(phase: Phase) {
    update(|timer| timer.enter(phase));
}

pub(crate) fn reason(reason: &'static str) {
    update(|timer| timer.reason = reason);
}

pub(crate) fn path(path: &'static str) {
    update(|timer| timer.path = path);
}

pub(crate) fn slabs(count: usize) {
    if count == 0 {
        return;
    }
    update(|timer| {
        timer.slabs += count;
        timer.enter(Phase::Slabs);
    });
}

pub(super) fn observe_first_byte<S, E>(stream: S) -> impl Stream<Item = Result<Bytes, E>>
where
    S: Stream<Item = Result<Bytes, E>>,
{
    let mut timing = FETCH
        .try_with(|shared| shared.with(Option::take))
        .ok()
        .flatten();
    if let Some(timer) = &mut timing {
        timer.enter(Phase::UploadPack);
        timer.outcome = "closed_before_data";
    }
    stream.inspect(move |chunk| {
        if let Some(timer) = &mut timing {
            timer.outcome = match chunk {
                Ok(bytes) if bytes.is_empty() => return,
                Ok(_) => "first_byte",
                Err(_) => "stream_error",
            };
            timing.take();
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use futures_util::{future, stream};
    use std::sync::Arc;
    use tracing::instrument::WithSubscriber as _;

    #[tokio::test]
    async fn cancelled_work_and_unpolled_bodies_do_not_count_as_first_bytes() {
        let log = tempfile::NamedTempFile::new().unwrap();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(Arc::new(log.reopen().unwrap()))
            .finish();
        let mut headers = HeaderMap::new();
        headers.insert("x-railway-request-id", "edge-123".parse().unwrap());
        async {
            let mut pending = Box::pin(trace(&headers, async {
                slabs(2);
                future::pending().await
            }));
            assert!(futures_util::poll!(&mut pending).is_pending());
            drop(pending);
            let response = || {
                trace(&headers, async {
                    let chunks = stream::iter([
                        Ok::<_, std::io::Error>(Bytes::from("a")),
                        Ok(Bytes::from("b")),
                    ]);
                    Response::new(Body::from_stream(observe_first_byte(chunks)))
                })
            };
            drop(response().await);
            let bytes = to_bytes(response().await.into_body(), 2).await.unwrap();
            assert_eq!(&bytes[..], b"ab");
            trace_push(&headers, "push", async {
                let work = inherit(async { reason("stacked_push") });
                tokio::spawn(work.in_current_span()).await.unwrap();
                Response::new(Body::empty())
            })
            .await;
        }
        .with_subscriber(subscriber)
        .await;
        let logs = std::fs::read_to_string(log.path()).unwrap();
        let events = logs
            .lines()
            .filter(|line| line.contains("-pack timing"))
            .collect::<Vec<_>>();
        assert_eq!(events.len(), 4, "{logs}");
        assert!(
            events[0].contains("cancelled") && events[0].contains("slabs=2"),
            "{logs}"
        );
        assert!(events[1].contains("closed_before_data"), "{logs}");
        assert!(
            events[2].contains("first_byte") && events[2].contains("edge-123"),
            "{logs}"
        );
        for expected in ["Git receive-pack timing", "completed", "stacked_push"] {
            assert!(events[3].contains(expected), "{logs}");
        }
    }
}
