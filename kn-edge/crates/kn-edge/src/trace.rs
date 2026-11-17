//! The request span and the trace context (spec p1/10 → Headers the edge sets → Trace context;
//! Observability).
//!
//! One span per forwarded or answered request (route id, status, tenant id, upstream service).
//! A trusted client's `traceparent` is the span's parent; an untrusted client's is only a link
//! ([`ClientTrace`], decided in kn-edge-core). Upstreams get the edge span's own `traceparent`.

use std::str::FromStr as _;

use kn_edge_core::trace::ClientTrace;
use opentelemetry::trace::{SpanContext, SpanId, TraceContextExt as _, TraceFlags, TraceId, TraceState};
use tracing::Span;
use tracing::field::Empty;
use tracing_opentelemetry::OpenTelemetrySpanExt as _;

/// A new request span. Its fields are recorded as the request goes.
pub(crate) fn request_span(method: &str) -> Span {
    tracing::info_span!(
        "edge.request",
        otel.kind = "server",
        http.request.method = method,
        route = Empty,
        tenant = Empty,
        upstream = Empty,
        amr = Empty,
        actor = Empty,
        http.response.status_code = Empty,
    )
}

/// The span context of a W3C `traceparent` (already checked by kn-edge-core) and `tracestate`.
fn remote(traceparent: &str, tracestate: Option<&str>) -> Option<SpanContext> {
    let mut parts = traceparent.split('-');
    let (_version, trace_id, span_id, flags) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let state = tracestate
        .and_then(|s| TraceState::from_str(s).ok())
        .unwrap_or_default();
    let context = SpanContext::new(
        TraceId::from_hex(trace_id).ok()?,
        SpanId::from_hex(span_id).ok()?,
        TraceFlags::new(u8::from_str_radix(flags, 16).ok()?),
        true,
        state,
    );
    context.is_valid().then_some(context)
}

/// Relates `span` to the client's trace context as kn-edge-core decided.
pub(crate) fn join(span: &Span, trace: &ClientTrace) {
    match trace {
        ClientTrace::None => {}
        ClientTrace::Parent {
            traceparent,
            tracestate,
        } => {
            if let Some(context) = remote(traceparent, tracestate.as_deref()) {
                let _ = span.set_parent(opentelemetry::Context::new().with_remote_span_context(context));
            }
        }
        ClientTrace::Link { traceparent } => {
            if let Some(context) = remote(traceparent, None) {
                span.add_link(context);
            }
        }
    }
}

/// The `traceparent` and `tracestate` of `span`, when a trace is active.
pub(crate) fn headers(span: &Span) -> Option<(String, Option<String>)> {
    let context = span.context();
    let otel_span = context.span();
    let span_context = otel_span.span_context();
    if !span_context.is_valid() {
        return None;
    }
    let traceparent = format!(
        "00-{}-{}-{:02x}",
        span_context.trace_id(),
        span_context.span_id(),
        span_context.trace_flags().to_u8()
    );
    let state = span_context.trace_state().header();
    Some((traceparent, (!state.is_empty()).then_some(state)))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const PARENT: &str = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";

    #[test]
    fn a_traceparent_becomes_a_remote_span_context() {
        let context = remote(PARENT, Some("vendor=value")).unwrap();
        assert_eq!(context.trace_id().to_string(), "4bf92f3577b34da6a3ce929d0e0e4736");
        assert_eq!(context.span_id().to_string(), "00f067aa0ba902b7");
        assert!(context.is_sampled());
        assert!(context.is_remote());
        assert_eq!(context.trace_state().header(), "vendor=value");
        assert!(remote("00-00000000000000000000000000000000-00f067aa0ba902b7-01", None).is_none());
    }
}
