use crate::error::ApiError;
use futures_util::{Stream, StreamExt as _};
use scope_git_process::ProcessLimits;
use std::time::Duration;
use tokio::time::Instant;

#[derive(Clone, Copy, Debug)]
pub(crate) struct GitTransferLimits {
    pub(crate) idle: Duration,
    pub(crate) pack_processing: Duration,
    pub(crate) total: Duration,
}

impl GitTransferLimits {
    pub(crate) fn streaming_process(self) -> ProcessLimits {
        ProcessLimits::new(self.total).with_stdout_idle_timeout(self.idle)
    }

    pub(crate) fn start(self) -> GitTransferClock {
        GitTransferClock {
            idle: self.idle,
            pack_processing: self.pack_processing,
            deadline: Instant::now() + self.total,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct GitTransferClock {
    idle: Duration,
    pack_processing: Duration,
    deadline: Instant,
}

impl GitTransferClock {
    pub(crate) fn deadline(self) -> Instant {
        self.deadline
    }

    pub(crate) fn pack_processing_deadline(self) -> Instant {
        (Instant::now() + self.pack_processing).min(self.deadline)
    }

    pub(crate) async fn next_upload_chunk<S>(
        self,
        chunks: &mut S,
    ) -> Result<Option<S::Item>, ApiError>
    where
        S: Stream + Unpin,
    {
        let idle_deadline = Instant::now() + self.idle;
        tokio::time::timeout_at(idle_deadline.min(self.deadline), chunks.next())
            .await
            .map_err(|_| {
                ApiError::infrastructure_unavailable(if idle_deadline < self.deadline {
                    "git request upload stalled"
                } else {
                    "git request upload timed out"
                })
            })
    }
}
