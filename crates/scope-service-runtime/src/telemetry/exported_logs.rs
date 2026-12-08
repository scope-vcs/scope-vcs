use opentelemetry::{
    Key,
    logs::{AnyValue, LogRecord as _, Logger as _, LoggerProvider as _, Severity},
};
use opentelemetry_sdk::logs::{SdkLogRecord, SdkLogger, SdkLoggerProvider};
use std::fmt;
use tracing::{Event, Level, Subscriber, field::Field};
use tracing_subscriber::{Layer, layer::Context};

const OPAQUE_TEXT_FIELDS: [&str; 14] = [
    "attachment_id",
    "cache_outcome",
    "error_code",
    "error_kind",
    "error_reference",
    "intent_id",
    "job_kind",
    "materialization_path",
    "operation",
    "outcome",
    "phase",
    "repository_incarnation_id",
    "request_id",
    "segment_id",
];

pub(super) struct ExportedLogs {
    logger: SdkLogger,
}

impl ExportedLogs {
    pub(super) fn new(provider: &SdkLoggerProvider) -> Self {
        Self {
            logger: provider.logger("scope"),
        }
    }
}

impl<S: Subscriber> Layer<S> for ExportedLogs {
    fn on_event(&self, event: &Event<'_>, _context: Context<'_, S>) {
        let metadata = event.metadata();
        let mut record = self.logger.create_log_record();
        record.set_target(metadata.target());
        record.set_event_name(metadata.name());
        record.set_severity_number(severity(*metadata.level()));
        record.set_severity_text(metadata.level().as_str());
        event.record(&mut ExportedFields(&mut record));
        self.logger.emit(record);
    }
}

fn severity(level: Level) -> Severity {
    match level {
        Level::TRACE => Severity::Trace,
        Level::DEBUG => Severity::Debug,
        Level::INFO => Severity::Info,
        Level::WARN => Severity::Warn,
        Level::ERROR => Severity::Error,
    }
}

struct ExportedFields<'record>(&'record mut SdkLogRecord);

impl ExportedFields<'_> {
    fn text(&mut self, field: &Field, value: String) {
        if field.name() == "message" {
            self.0.set_body(value.into());
        } else if OPAQUE_TEXT_FIELDS.contains(&field.name()) {
            self.0
                .add_attribute(Key::from_static_str(field.name()), value);
        }
    }

    fn value(&mut self, field: &Field, value: impl Into<AnyValue>) {
        self.0
            .add_attribute(Key::from_static_str(field.name()), value);
    }
}

impl tracing::field::Visit for ExportedFields<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.text(field, format!("{value:?}"));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.text(field, value.to_owned());
    }

    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        self.text(field, value.to_string());
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.value(field, value);
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.value(field, value);
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        match i64::try_from(value) {
            Ok(value) => self.value(field, value),
            Err(_) => self.value(field, value.to_string()),
        }
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.value(field, value);
    }
}
