use super::ProductAnalyticsSink;
use crate::ProductEvent;
use serde_json::{Value, json};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::{
    sync::{Mutex, mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, sleep, timeout, timeout_at},
};

const QUEUE_CAPACITY: usize = 1024;
const MAX_EVENT_BYTES: usize = 16 * 1024;
const BATCH_SIZE: usize = 25;
const FLUSH_INTERVAL: Duration = Duration::from_millis(500);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
const RETRY_DELAYS: [Duration; 2] = [Duration::from_millis(100), Duration::from_millis(250)];

enum Message {
    Event(Value),
    Shutdown(oneshot::Sender<()>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DropReason {
    Closed,
    QueueFull,
    PayloadTooLarge,
    InvalidPayload,
}

impl DropReason {
    fn as_str(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::QueueFull => "queue_full",
            Self::PayloadTooLarge => "payload_too_large",
            Self::InvalidPayload => "invalid_payload",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PostOutcome {
    Delivered,
    Retryable,
    Rejected,
}

trait BatchTransport: Send + Sync + 'static {
    fn post(&self, body: Vec<u8>) -> impl Future<Output = PostOutcome> + Send;
}

struct HttpTransport {
    client: reqwest::Client,
    endpoint: reqwest::Url,
}

impl BatchTransport for HttpTransport {
    async fn post(&self, body: Vec<u8>) -> PostOutcome {
        let response = self
            .client
            .post(self.endpoint.clone())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await;
        match response {
            Ok(response) if response.status().is_success() => PostOutcome::Delivered,
            Ok(response) => {
                let status = response.status();
                tracing::warn!(
                    status = status.as_u16(),
                    "PostHog product analytics delivery failed"
                );
                if status.is_server_error() || status.as_u16() == 429 {
                    PostOutcome::Retryable
                } else {
                    PostOutcome::Rejected
                }
            }
            Err(_) => {
                tracing::warn!("PostHog product analytics delivery failed");
                PostOutcome::Retryable
            }
        }
    }
}

pub(super) struct PostHogSink {
    sender: mpsc::Sender<Message>,
    worker: Mutex<Option<JoinHandle<()>>>,
    closed: AtomicBool,
    dropped: Arc<AtomicU64>,
    in_flight: Arc<AtomicU64>,
}

impl PostHogSink {
    pub(super) fn new(token: String, host: Option<String>) -> anyhow::Result<Self> {
        let mut endpoint =
            reqwest::Url::parse(host.as_deref().unwrap_or("https://us.i.posthog.com"))?;
        endpoint.set_path("/batch/");
        endpoint.set_query(None);
        endpoint.set_fragment(None);
        if !matches!(endpoint.scheme(), "https" | "http") {
            anyhow::bail!("invalid PostHog host scheme");
        }
        let client = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .build()?;
        Ok(Self::start(token, HttpTransport { client, endpoint }))
    }

    fn start(token: String, transport: impl BatchTransport) -> Self {
        let (sender, receiver) = mpsc::channel(QUEUE_CAPACITY);
        let dropped = Arc::new(AtomicU64::new(0));
        let in_flight = Arc::new(AtomicU64::new(0));
        let delivery = Delivery {
            transport,
            token,
            dropped: dropped.clone(),
            in_flight: in_flight.clone(),
        };
        let worker = tokio::spawn(run(receiver, delivery));
        Self {
            sender,
            worker: Mutex::new(Some(worker)),
            closed: AtomicBool::new(false),
            dropped,
            in_flight,
        }
    }

    fn enqueue(&self, event: ProductEvent) -> Result<(), DropReason> {
        if self.closed.load(Ordering::Relaxed) {
            return Err(DropReason::Closed);
        }
        let mut properties = event.properties;
        properties.insert("$process_person_profile".into(), Value::Bool(false));
        properties.insert("$geoip_disable".into(), Value::Bool(true));
        let timestamp = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .map_err(|_| DropReason::InvalidPayload)?;
        let event = json!({
            "event": event.name,
            "distinct_id": event.distinct_id,
            "properties": properties,
            "uuid": uuid::Uuid::new_v4().to_string(),
            "timestamp": timestamp,
        });
        let size = serde_json::to_vec(&event)
            .map_err(|_| DropReason::InvalidPayload)?
            .len();
        if size > MAX_EVENT_BYTES {
            return Err(DropReason::PayloadTooLarge);
        }
        self.sender
            .try_send(Message::Event(event))
            .map(|()| {
                self.in_flight.fetch_add(1, Ordering::Relaxed);
            })
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => DropReason::QueueFull,
                mpsc::error::TrySendError::Closed(_) => DropReason::Closed,
            })
    }
}

impl ProductAnalyticsSink for PostHogSink {
    fn capture(&self, event: ProductEvent) {
        let name = event.name;
        if let Err(reason) = self.enqueue(event) {
            let dropped_total = self.dropped.fetch_add(1, Ordering::Relaxed) + 1;
            tracing::warn!(
                event = name,
                reason = reason.as_str(),
                dropped_total,
                "dropped product analytics event"
            );
        }
    }

    fn shutdown(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            self.closed.store(true, Ordering::Relaxed);
            let mut worker = self.worker.lock().await;
            let Some(handle) = worker.take() else {
                return;
            };
            let (finished, received) = oneshot::channel();
            let drain = async {
                self.sender.send(Message::Shutdown(finished)).await.ok();
                received.await.ok();
            };
            let timed_out = timeout(SHUTDOWN_TIMEOUT, drain).await.is_err();
            if timed_out {
                handle.abort();
            }
            handle.await.ok();
            if timed_out {
                let remaining = self.in_flight.swap(0, Ordering::Relaxed);
                if remaining > 0 {
                    let dropped_total =
                        self.dropped.fetch_add(remaining, Ordering::Relaxed) + remaining;
                    tracing::warn!(
                        dropped_count = remaining,
                        dropped_total,
                        reason = BatchDropReason::ShutdownTimeout.as_str(),
                        "dropped product analytics batch"
                    );
                }
            }
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BatchDropReason {
    InvalidBatch,
    Rejected,
    RetriesExhausted,
    ShutdownTimeout,
}

impl BatchDropReason {
    fn as_str(self) -> &'static str {
        match self {
            Self::InvalidBatch => "invalid_batch",
            Self::Rejected => "rejected",
            Self::RetriesExhausted => "retries_exhausted",
            Self::ShutdownTimeout => "shutdown_timeout",
        }
    }
}

struct Delivery<T> {
    transport: T,
    token: String,
    dropped: Arc<AtomicU64>,
    in_flight: Arc<AtomicU64>,
}

async fn run<T: BatchTransport>(mut receiver: mpsc::Receiver<Message>, delivery: Delivery<T>) {
    let mut pending = Vec::with_capacity(BATCH_SIZE);
    let mut flush_at = None;
    loop {
        let message = match flush_at {
            None => receiver.recv().await,
            Some(deadline) => match timeout_at(deadline, receiver.recv()).await {
                Ok(message) => message,
                Err(_) => {
                    delivery.deliver(std::mem::take(&mut pending)).await;
                    flush_at = None;
                    continue;
                }
            },
        };
        match message {
            Some(Message::Event(event)) => {
                flush_at.get_or_insert_with(|| Instant::now() + FLUSH_INTERVAL);
                pending.push(event);
                if pending.len() >= BATCH_SIZE {
                    delivery.deliver(std::mem::take(&mut pending)).await;
                    flush_at = None;
                }
            }
            Some(Message::Shutdown(finished)) => {
                receiver.close();
                while let Ok(message) = receiver.try_recv() {
                    if let Message::Event(event) = message {
                        pending.push(event);
                    }
                }
                delivery.drain(pending).await;
                finished.send(()).ok();
                return;
            }
            None => {
                delivery.drain(pending).await;
                return;
            }
        }
    }
}

impl<T: BatchTransport> Delivery<T> {
    async fn drain(&self, mut pending: Vec<Value>) {
        while !pending.is_empty() {
            let rest = pending.split_off(pending.len().min(BATCH_SIZE));
            self.deliver(pending).await;
            pending = rest;
        }
    }

    async fn deliver(&self, batch: Vec<Value>) {
        let count = batch.len();
        let outcome = self.post(batch).await;
        self.in_flight.fetch_sub(count as u64, Ordering::Relaxed);
        if let Err(reason) = outcome {
            let dropped_total =
                self.dropped.fetch_add(count as u64, Ordering::Relaxed) + count as u64;
            tracing::warn!(
                dropped_count = count,
                dropped_total,
                reason = reason.as_str(),
                "dropped product analytics batch"
            );
        }
    }

    async fn post(&self, batch: Vec<Value>) -> Result<(), BatchDropReason> {
        let body = json!({
            "api_key": self.token,
            "historical_migration": false,
            "batch": batch,
        });
        let body = serde_json::to_vec(&body).map_err(|_| BatchDropReason::InvalidBatch)?;
        for retry_delay in RETRY_DELAYS.into_iter().map(Some).chain([None]) {
            match self.transport.post(body.clone()).await {
                PostOutcome::Delivered => return Ok(()),
                PostOutcome::Rejected => return Err(BatchDropReason::Rejected),
                PostOutcome::Retryable => {}
            }
            let Some(delay) = retry_delay else {
                break;
            };
            sleep(delay).await;
        }
        Err(BatchDropReason::RetriesExhausted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, http::StatusCode, routing::post};
    use std::collections::VecDeque;

    #[derive(Clone, Copy)]
    enum Reply {
        Answer(PostOutcome),
        Stall,
    }

    struct Posted {
        at: Duration,
        body: Value,
    }

    struct ScriptedTransport {
        started: Instant,
        replies: std::sync::Mutex<VecDeque<Reply>>,
        posts: mpsc::UnboundedSender<Posted>,
    }

    impl BatchTransport for ScriptedTransport {
        async fn post(&self, body: Vec<u8>) -> PostOutcome {
            self.posts
                .send(Posted {
                    at: self.started.elapsed(),
                    body: serde_json::from_slice(&body).unwrap(),
                })
                .ok();
            let reply = self.replies.lock().unwrap().pop_front();
            match reply.unwrap_or(Reply::Answer(PostOutcome::Delivered)) {
                Reply::Answer(outcome) => outcome,
                Reply::Stall => std::future::pending().await,
            }
        }
    }

    fn scripted(replies: &[Reply]) -> (PostHogSink, mpsc::UnboundedReceiver<Posted>) {
        let (posts, received) = mpsc::unbounded_channel();
        let transport = ScriptedTransport {
            started: Instant::now(),
            replies: std::sync::Mutex::new(replies.iter().copied().collect()),
            posts,
        };
        (PostHogSink::start("phc_test".into(), transport), received)
    }

    fn capture_accounts(sink: &PostHogSink, count: usize) {
        for index in 0..count {
            sink.capture(ProductEvent::account_created(&format!("scope_usr_{index}")));
        }
    }

    fn batch_users(posted: &Posted) -> Vec<&str> {
        posted.body["batch"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["distinct_id"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn bounded_queue_and_payload_drop_and_count_excess_events() {
        let (sender, _receiver) = mpsc::channel(1);
        let sink = PostHogSink {
            sender,
            worker: Mutex::new(None),
            closed: AtomicBool::new(false),
            dropped: Arc::new(AtomicU64::new(0)),
            in_flight: Arc::new(AtomicU64::new(0)),
        };
        assert_eq!(
            sink.enqueue(ProductEvent::account_created("scope_usr_one")),
            Ok(())
        );
        assert_eq!(
            sink.enqueue(ProductEvent::account_created("scope_usr_one")),
            Err(DropReason::QueueFull)
        );
        assert_eq!(
            sink.enqueue(
                ProductEvent::account_created("scope_usr_one")
                    .with_request_id(&"x".repeat(MAX_EVENT_BYTES))
            ),
            Err(DropReason::PayloadTooLarge)
        );
        sink.capture(ProductEvent::account_created("scope_usr_one"));
        sink.closed.store(true, Ordering::Relaxed);
        sink.capture(ProductEvent::account_created("scope_usr_one"));
        assert_eq!(sink.dropped.load(Ordering::Relaxed), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn full_batches_send_at_once_and_partial_batches_wait_for_the_interval() {
        let (sink, mut posts) = scripted(&[]);
        capture_accounts(&sink, BATCH_SIZE + 1);

        let full = posts.recv().await.unwrap();
        let partial = posts.recv().await.unwrap();

        assert_eq!(full.at, Duration::ZERO);
        assert_eq!(batch_users(&full).len(), BATCH_SIZE);
        assert_eq!(batch_users(&full)[0], "scope_usr_0");
        assert_eq!(partial.at, FLUSH_INTERVAL);
        assert_eq!(batch_users(&partial), [format!("scope_usr_{BATCH_SIZE}")]);
    }

    #[tokio::test(start_paused = true)]
    async fn transient_rejection_retries_the_same_events_and_lost_batches_count_as_dropped() {
        let (sink, mut posts) = scripted(&[
            Reply::Answer(PostOutcome::Retryable),
            Reply::Answer(PostOutcome::Delivered),
            Reply::Answer(PostOutcome::Rejected),
            Reply::Answer(PostOutcome::Retryable),
            Reply::Answer(PostOutcome::Retryable),
            Reply::Answer(PostOutcome::Retryable),
        ]);
        capture_accounts(&sink, BATCH_SIZE);
        let first = posts.recv().await.unwrap();
        let retry = posts.recv().await.unwrap();
        assert_eq!(sink.dropped.load(Ordering::Relaxed), 0);
        capture_accounts(&sink, BATCH_SIZE);
        let rejected = posts.recv().await.unwrap();
        capture_accounts(&sink, 3);
        sink.shutdown().await;
        let mut exhausted = Vec::new();
        while let Some(posted) = posts.recv().await {
            exhausted.push(batch_users(&posted).len());
        }

        assert_eq!(retry.at - first.at, RETRY_DELAYS[0]);
        assert_eq!(first.body, retry.body);
        assert!(first.body["batch"][0]["uuid"].as_str().is_some());
        assert!(first.body["batch"][0]["timestamp"].as_str().is_some());
        assert_ne!(
            first.body["batch"][0]["uuid"],
            first.body["batch"][1]["uuid"]
        );
        assert_eq!(batch_users(&rejected).len(), BATCH_SIZE);
        assert_eq!(exhausted, [3; RETRY_DELAYS.len() + 1]);
        assert_eq!(sink.dropped.load(Ordering::Relaxed), BATCH_SIZE as u64 + 3);
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_drains_queued_events_in_batches_before_the_interval() {
        let (sink, mut posts) = scripted(&[]);
        capture_accounts(&sink, BATCH_SIZE * 2 + 5);
        sink.shutdown().await;
        sink.capture(ProductEvent::account_created("scope_usr_late"));

        let mut sizes = Vec::new();
        while let Some(posted) = posts.recv().await {
            assert!(posted.at < FLUSH_INTERVAL);
            sizes.push(batch_users(&posted).len());
        }
        assert_eq!(sizes, [BATCH_SIZE, BATCH_SIZE, 5]);
        assert_eq!(sink.dropped.load(Ordering::Relaxed), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_has_a_deadline_when_delivery_stalls() {
        let (sink, _posts) = scripted(&[Reply::Stall]);
        capture_accounts(&sink, BATCH_SIZE + 2);
        let started = Instant::now();
        sink.shutdown().await;
        assert_eq!(started.elapsed(), SHUTDOWN_TIMEOUT);
        assert_eq!(sink.dropped.load(Ordering::Relaxed), BATCH_SIZE as u64 + 2);
    }

    #[tokio::test]
    async fn http_delivery_posts_private_batches_to_posthog() {
        let bodies = Arc::new(Mutex::new(Vec::<Value>::new()));
        let app = Router::new().route(
            "/batch/",
            post({
                let bodies = bodies.clone();
                move |Json(body): Json<Value>| {
                    let bodies = bodies.clone();
                    async move {
                        bodies.lock().await.push(body);
                        StatusCode::OK
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let sink = PostHogSink::new("phc_test".into(), Some(host)).unwrap();

        sink.capture(ProductEvent::account_created("scope_usr_one"));
        sink.shutdown().await;

        let bodies = bodies.lock().await;
        assert_eq!(bodies.len(), 1);
        assert_eq!(bodies[0]["api_key"], "phc_test");
        assert_eq!(bodies[0]["historical_migration"], false);
        let event = &bodies[0]["batch"][0];
        assert_eq!(event["event"], "account:user_create");
        assert_eq!(event["distinct_id"], "scope_usr_one");
        assert_eq!(event["properties"]["$geoip_disable"], true);
        assert_eq!(event["properties"]["$process_person_profile"], false);
        server.abort();
    }
}
