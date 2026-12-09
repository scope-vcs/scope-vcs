use opentelemetry::{global, trace::TraceContextExt as _};
use std::collections::HashMap;
use tracing_opentelemetry::OpenTelemetrySpanExt as _;

const TRACEPARENT: &str = "traceparent";
const QUEUED_TRACE_IDS: &str = "scope.job.queued_trace_ids";

pub(super) fn install() {
    scope_postgres::job_trace::install(scope_postgres::job_trace::JobTracing {
        current_traceparent,
        link_queued_traces,
    });
}

fn current_traceparent() -> Option<String> {
    let context = tracing::Span::current().context();
    if !context.span().span_context().is_sampled() {
        return None;
    }
    let mut carrier = HashMap::new();
    global::get_text_map_propagator(|propagator| propagator.inject_context(&context, &mut carrier));
    carrier.remove(TRACEPARENT)
}

fn link_queued_traces(span: &tracing::Span, traceparents: &[&str]) {
    let queued = traceparents
        .iter()
        .map(|traceparent| {
            let carrier = HashMap::from([(TRACEPARENT.to_owned(), (*traceparent).to_owned())]);
            global::get_text_map_propagator(|propagator| propagator.extract(&carrier))
                .span()
                .span_context()
                .clone()
        })
        .filter(|context| context.is_valid())
        .collect::<Vec<_>>();
    if queued.is_empty() {
        return;
    }
    let trace_ids = queued
        .iter()
        .map(|context| context.trace_id().to_string())
        .collect::<Vec<_>>()
        .join(",");
    span.set_attribute(QUEUED_TRACE_IDS, trace_ids);
    for context in queued {
        span.add_link(context);
    }
}
