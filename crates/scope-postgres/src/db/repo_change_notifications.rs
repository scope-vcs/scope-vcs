use super::{JobStore, RepositoryStore, connection::session_database_url};
use crate::db::sql::PgConnExt;
use crate::error::PostgresError;
use sea_orm::DatabaseConnection;
use sqlx::postgres::PgListener;
use std::{
    convert::Infallible,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{sync::mpsc, task::JoinHandle};

pub(crate) const POSTGRES_REPO_CHANGE_CHANNEL: &str = "scope_repo_changes";
pub(in crate::db) const POSTGRES_WORKER_WAKEUP_CHANNEL: &str = "scope_worker_wakeups";
const NOTIFICATIONS_LOST_PAYLOAD: &str = "notifications-lost";
const RECONNECT_DELAY: Duration = Duration::from_secs(2);
const LOSS_ANNOUNCEMENT_RETRY_DELAY: Duration = Duration::from_secs(1);
const QUEUED_NOTIFICATION_LIMIT: usize = 16_384;
const NOTIFICATIONS_PER_COMMIT: usize = 256;

pub struct RepoChangeListener {
    task: Mutex<Option<JoinHandle<()>>>,
}

impl RepoChangeListener {
    pub async fn shutdown(&self) {
        let task = self
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(task) = task {
            task.abort();
            if let Err(error) = task.await
                && error.is_panic()
            {
                tracing::error!(%error, "repo change listener panicked");
            }
        }
    }
}

impl Drop for RepoChangeListener {
    fn drop(&mut self) {
        if let Some(task) = self
            .task
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            task.abort();
        }
    }
}

impl RepositoryStore {
    pub async fn listen_for_repo_changes(
        &self,
        on_payload: impl Fn(String) + Send + 'static,
        on_notifications_lost: impl Fn() + Send + 'static,
    ) -> Result<RepoChangeListener, PostgresError> {
        let database_url =
            session_database_url(self.direct_database_url.as_ref(), "repo change listener")?;
        let listener = subscribe(&database_url, POSTGRES_REPO_CHANGE_CHANNEL)
            .await
            .map_err(|error| {
                PostgresError::unavailable(format!("subscribing to repo changes: {error}"))
            })?;
        let task = tokio::spawn(async move {
            match receive_notifications(
                &database_url,
                POSTGRES_REPO_CHANGE_CHANNEL,
                listener,
                on_payload,
                on_notifications_lost,
            )
            .await {}
        });
        Ok(RepoChangeListener {
            task: Mutex::new(Some(task)),
        })
    }

    pub fn queue_repo_change_notification(&self, payload: String) -> Result<(), PostgresError> {
        self.repo_change_notifier.queue(&self.db, payload)
    }
}

#[derive(Clone)]
pub(in crate::db) struct MetadataNotifiers {
    pub(in crate::db) repo_changes: QueuedNotifier,
    pub(in crate::db) worker_wakeups: QueuedNotifier,
}

impl Default for MetadataNotifiers {
    fn default() -> Self {
        Self {
            repo_changes: QueuedNotifier::new(POSTGRES_REPO_CHANGE_CHANNEL),
            worker_wakeups: QueuedNotifier::new(POSTGRES_WORKER_WAKEUP_CHANNEL),
        }
    }
}

#[derive(Clone)]
pub(in crate::db) struct QueuedNotifier {
    channel: &'static str,
    queue: Arc<OnceLock<mpsc::Sender<String>>>,
    lost: Arc<AtomicBool>,
}

impl QueuedNotifier {
    fn new(channel: &'static str) -> Self {
        Self {
            channel,
            queue: Arc::default(),
            lost: Arc::default(),
        }
    }

    pub(in crate::db) fn queue(
        &self,
        db: &Arc<DatabaseConnection>,
        payload: String,
    ) -> Result<(), PostgresError> {
        let queue = self.queue.get_or_init(|| {
            let (queue, queued) = mpsc::channel(QUEUED_NOTIFICATION_LIMIT);
            tokio::spawn(send_queued_notifications(
                Arc::clone(db),
                self.channel,
                queued,
                Arc::clone(&self.lost),
            ));
            queue
        });
        queue.try_send(payload).map_err(|error| {
            self.lost.store(true, Ordering::Release);
            let state = match error {
                mpsc::error::TrySendError::Full(_) => "full",
                mpsc::error::TrySendError::Closed(_) => "closed",
            };
            PostgresError::internal_message(format!(
                "{} notification queue is {state}",
                self.channel
            ))
        })
    }
}

async fn send_queued_notifications(
    db: Arc<DatabaseConnection>,
    channel: &'static str,
    mut queued: mpsc::Receiver<String>,
    lost: Arc<AtomicBool>,
) {
    let mut payloads = Vec::with_capacity(NOTIFICATIONS_PER_COMMIT);
    loop {
        let closed = if lost.load(Ordering::Acquire) {
            matches!(
                tokio::time::timeout(
                    LOSS_ANNOUNCEMENT_RETRY_DELAY,
                    queued.recv_many(&mut payloads, NOTIFICATIONS_PER_COMMIT),
                )
                .await,
                Ok(0)
            )
        } else {
            queued
                .recv_many(&mut payloads, NOTIFICATIONS_PER_COMMIT)
                .await
                == 0
        };
        if closed {
            return;
        }
        if lost.swap(false, Ordering::AcqRel) {
            payloads.push(NOTIFICATIONS_LOST_PAYLOAD.to_owned());
        }
        if let Err(error) = notify_together(db.as_ref(), channel, &payloads).await {
            lost.store(true, Ordering::Release);
            tracing::warn!(
                %error,
                channel,
                notifications = payloads.len(),
                "failed to publish queued notifications"
            );
        }
        payloads.clear();
    }
}

async fn notify_together(
    db: &DatabaseConnection,
    channel: &str,
    payloads: &[String],
) -> Result<(), PostgresError> {
    let rows = (2..=payloads.len() + 1)
        .map(|index| format!("(${index})"))
        .collect::<Vec<_>>()
        .join(", ");
    db.pg_run(
        format!("SELECT pg_notify($1, payload) FROM (VALUES {rows}) AS queued(payload)"),
        std::iter::once(channel.to_owned())
            .chain(payloads.iter().cloned())
            .map(sea_orm::Value::from),
    )
    .await
}

pub(in crate::db) async fn subscribe(
    database_url: &str,
    channel: &str,
) -> Result<PgListener, sqlx::Error> {
    let mut listener = PgListener::connect(database_url).await?;
    listener.listen(channel).await?;
    Ok(listener)
}

pub(in crate::db) async fn receive_notifications(
    database_url: &str,
    channel: &'static str,
    mut listener: PgListener,
    on_payload: impl Fn(String),
    on_notifications_lost: impl Fn(),
) -> Infallible {
    loop {
        match listener.try_recv().await {
            Ok(Some(notification)) if notification.payload() == NOTIFICATIONS_LOST_PAYLOAD => {
                on_notifications_lost();
            }
            Ok(Some(notification)) => on_payload(notification.payload().to_string()),
            Ok(None) => {
                tracing::warn!(
                    channel,
                    "Postgres listener reconnected after losing its connection"
                );
                on_notifications_lost();
            }
            Err(error) => {
                tracing::warn!(%error, channel, "Postgres listener disconnected");
                listener = resubscribe(database_url, channel).await;
                on_notifications_lost();
            }
        }
    }
}

pub(in crate::db) async fn resubscribe(database_url: &str, channel: &str) -> PgListener {
    loop {
        match subscribe(database_url, channel).await {
            Ok(listener) => return listener,
            Err(error) => tracing::warn!(%error, channel, "Postgres listener failed to subscribe"),
        }
        tokio::time::sleep(RECONNECT_DELAY).await;
    }
}

impl JobStore {
    pub fn queue_worker_wakeup(&self, wakeup: &'static str) -> Result<(), PostgresError> {
        self.worker_wakeup_notifier
            .queue(&self.db, wakeup.to_owned())
    }

    pub async fn follow_worker_wakeups(
        &self,
        on_wakeup: impl Fn(&str),
        on_reconnected: impl Fn(),
    ) -> Result<Infallible, PostgresError> {
        let database_url =
            session_database_url(self.direct_database_url.as_ref(), "worker wakeup listener")?;
        let listener = resubscribe(&database_url, POSTGRES_WORKER_WAKEUP_CHANNEL).await;
        on_reconnected();
        match receive_notifications(
            &database_url,
            POSTGRES_WORKER_WAKEUP_CHANNEL,
            listener,
            |payload| on_wakeup(&payload),
            on_reconnected,
        )
        .await {}
    }
}
