use opentelemetry::{
    Key,
    logs::{AnyValue, LogRecord as _, Logger as _, LoggerProvider as _, Severity},
};
use opentelemetry_sdk::logs::{SdkLogger, SdkLoggerProvider};
use serde_json::Value;
use tracing::{
    Event, Level, Subscriber,
    field::{Field, Visit},
    span::{Attributes, Id},
};
use tracing_subscriber::{Layer, layer::Context, registry::LookupSpan};

use super::{FETCH_IDS, GIT_FETCH_SPAN, stdout_format::event_fields};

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

#[derive(Default)]
struct FetchIds(Vec<(&'static str, AnyValue)>);

impl Visit for FetchIds {
    fn record_str(&mut self, field: &Field, value: &str) {
        if FETCH_IDS.contains(&field.name()) {
            self.0.push((field.name(), value.to_owned().into()));
        }
    }

    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
}

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for ExportedLogs {
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, context: Context<'_, S>) {
        if attrs.metadata().name() == GIT_FETCH_SPAN
            && let Some(span) = context.span(id)
        {
            let mut ids = FetchIds::default();
            attrs.record(&mut ids);
            span.extensions_mut().insert(ids);
        }
    }

    fn on_event(&self, event: &Event<'_>, context: Context<'_, S>) {
        let metadata = event.metadata();
        let severity = severity(*metadata.level());
        if !self
            .logger
            .event_enabled(severity, metadata.target(), Some(metadata.name()))
        {
            return;
        }
        let mut record = self.logger.create_log_record();
        record.set_target(metadata.target());
        record.set_event_name(metadata.name());
        record.set_severity_number(severity);
        record.set_severity_text(metadata.level().as_str());
        if let Some(span) = context
            .event_scope(event)
            .and_then(|mut scope| scope.find(|span| span.name() == GIT_FETCH_SPAN))
            && let Some(ids) = span.extensions().get::<FetchIds>()
        {
            record.add_attributes(ids.0.iter().cloned());
        }
        for (name, value) in event_fields(event) {
            let value = match value {
                Value::String(text) if name == "message" => {
                    record.set_body(text.into());
                    continue;
                }
                Value::String(text) if OPAQUE_TEXT_FIELDS.contains(&name.as_str()) => {
                    AnyValue::from(text)
                }
                Value::Bool(flag) => AnyValue::from(flag),
                Value::Number(number) => match number.as_i64() {
                    Some(integer) => AnyValue::from(integer),
                    None => AnyValue::from(number.as_f64().unwrap_or_default()),
                },
                Value::Null | Value::String(_) | Value::Array(_) | Value::Object(_) => continue,
            };
            record.add_attribute(Key::new(name), value);
        }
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
