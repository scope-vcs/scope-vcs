use super::{
    JobStore,
    connection::session_database_url,
    repo_change_notifications::{
        POSTGRES_WORKER_WAKEUP_CHANNEL, receive_notifications, resubscribe,
    },
};
use crate::error::PostgresError;
use std::convert::Infallible;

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
