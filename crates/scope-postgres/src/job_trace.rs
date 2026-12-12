use std::sync::OnceLock;

pub struct JobTracing {
    pub current_traceparent: fn() -> Option<String>,
    pub link_queued_traces: fn(&tracing::Span, &[&str]),
}

static JOB_TRACING: OnceLock<JobTracing> = OnceLock::new();

pub fn install(job_tracing: JobTracing) {
    if JOB_TRACING.set(job_tracing).is_err() {
        tracing::warn!("job tracing was already installed");
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct QueuedTrace(Option<String>);

impl QueuedTrace {
    pub(crate) fn current() -> Self {
        Self(
            JOB_TRACING
                .get()
                .and_then(|tracing| (tracing.current_traceparent)()),
        )
    }

    pub(crate) fn from_column(traceparent: Option<String>) -> Self {
        Self(traceparent)
    }

    pub(crate) fn into_column(self) -> Option<String> {
        self.0
    }

    pub fn link(&self, span: &tracing::Span) {
        if let (Some(tracing), Some(traceparent)) = (JOB_TRACING.get(), self.0.as_deref()) {
            (tracing.link_queued_traces)(span, &[traceparent]);
        }
    }
}
