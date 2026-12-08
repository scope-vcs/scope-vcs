use serde_json::{Map, Value};
use std::{fmt, io::IsTerminal as _};
use tracing::{Event, Subscriber, field::Field};
use tracing_subscriber::{
    fmt::{
        FmtContext, FormatEvent, FormatFields, FormattedFields,
        format::{self, Writer},
        time::{FormatTime as _, SystemTime},
    },
    registry::LookupSpan,
};

use super::current_trace_id;

const RESERVED_KEYS: [&str; 5] = ["level", "span", "target", "timestamp", "trace_id"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum StdoutFormat {
    Text,
    Json,
}

impl StdoutFormat {
    pub(super) fn detect() -> Self {
        if std::io::stdout().is_terminal() {
            Self::Text
        } else {
            Self::Json
        }
    }
}

impl<S, N> FormatEvent<S, N> for StdoutFormat
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    N: for<'writer> FormatFields<'writer> + 'static,
{
    fn format_event(
        &self,
        context: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        match self {
            Self::Text => {
                if let Some(trace_id) = current_trace_id() {
                    write!(writer, "trace_id={trace_id} ")?;
                }
                format::Format::default().format_event(context, writer, event)
            }
            Self::Json => writeln!(writer, "{}", json_line(context, event)?),
        }
    }
}

fn json_line<S, N>(context: &FmtContext<'_, S, N>, event: &Event<'_>) -> Result<Value, fmt::Error>
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    N: for<'writer> FormatFields<'writer> + 'static,
{
    let metadata = event.metadata();
    let mut fields = event_fields(event);
    let mut timestamp = String::new();
    SystemTime.format_time(&mut Writer::new(&mut timestamp))?;

    let mut line = Map::new();
    line.insert("timestamp".into(), timestamp.into());
    line.insert(
        "level".into(),
        metadata.level().as_str().to_ascii_lowercase().into(),
    );
    line.insert("target".into(), metadata.target().into());
    if let Some(span) = span_path(context) {
        line.insert("span".into(), span.into());
    }
    if let Some(trace_id) = current_trace_id() {
        line.insert("trace_id".into(), trace_id.into());
    }
    line.insert(
        "message".into(),
        fields.remove("message").unwrap_or_else(|| "".into()),
    );
    for (name, value) in fields {
        let key = if RESERVED_KEYS.contains(&name.as_str()) {
            format!("field.{name}")
        } else {
            name
        };
        line.insert(key, value);
    }
    Ok(Value::Object(line))
}

fn span_path<S, N>(context: &FmtContext<'_, S, N>) -> Option<String>
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    N: for<'writer> FormatFields<'writer> + 'static,
{
    let spans: Vec<String> = context
        .event_scope()?
        .from_root()
        .map(|span| {
            let extensions = span.extensions();
            match extensions.get::<FormattedFields<N>>() {
                Some(fields) if !fields.is_empty() => format!("{}{{{fields}}}", span.name()),
                _ => span.name().to_owned(),
            }
        })
        .collect();
    (!spans.is_empty()).then(|| spans.join(":"))
}

pub(super) fn event_fields(event: &Event<'_>) -> Map<String, Value> {
    let mut fields = JsonFields::default();
    event.record(&mut fields);
    fields.0
}

#[derive(Default)]
struct JsonFields(Map<String, Value>);

impl JsonFields {
    fn insert(&mut self, field: &Field, value: impl Into<Value>) {
        let name = field.name();
        let key = if self.0.contains_key(name) {
            format!("field.{name}")
        } else {
            name.to_owned()
        };
        self.0.insert(key, value.into());
    }
}

impl tracing::field::Visit for JsonFields {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.insert(field, format!("{value:?}"));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.insert(field, value);
    }

    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        self.insert(field, value.to_string());
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.insert(field, value);
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.insert(field, value);
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.insert(field, value);
    }

    fn record_u128(&mut self, field: &Field, value: u128) {
        match u64::try_from(value) {
            Ok(value) => self.insert(field, value),
            Err(_) => self.insert(field, value.to_string()),
        }
    }

    fn record_i128(&mut self, field: &Field, value: i128) {
        match i64::try_from(value) {
            Ok(value) => self.insert(field, value),
            Err(_) => self.insert(field, value.to_string()),
        }
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.insert(field, value);
    }
}
