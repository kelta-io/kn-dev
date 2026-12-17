//! The request span and the trace context (spec p1/10 → Headers the edge sets → Trace context;
//! Observability).
//!
//! One span per forwarded or answered request: the **entry span** of the request log (kn-dev spec
//! p5/17 C2). It carries `kn.entry`, `kn.request.id`, `url.path` (never the query), `kn.route`,
//! `http.request.method`, `http.response.status_code`, the tenant the edge's own route plan
//! resolved (through `kn_telemetry::tenant`, never a header) and `kn.user.id` for a token the
//! edge verified for that tenant ([`Stamp`]).
//! A trusted client's `traceparent` is the span's parent; an untrusted client's is only a link
//! ([`ClientTrace`], decided in kn-edge-core). Upstreams get the edge span's own `traceparent`.

use std::str::FromStr as _;

use kn_edge_core::Stamp;
use kn_edge_core::trace::ClientTrace;
use opentelemetry::trace::{SpanContext, SpanId, TraceContextExt as _, TraceFlags, TraceId, TraceState};
use tracing::Span;
use tracing::field::Empty;
use tracing_opentelemetry::OpenTelemetrySpanExt as _;

/// A new entry span for a request to `target` (the raw request target: only its path is
/// recorded). The method is bounded ([`kn_edge_core::metrics::span_method`], kn-dev spec p5/18
/// C1). Its other fields are recorded as the request goes.
///
/// The span is a root whatever span is current: its parent is only what [`join`] sets. In the
/// all-in-one binary the edge shares worker threads with core, and a core span left entered there
/// would otherwise become the parent, so unrelated requests, other tenants' included, would share
/// one trace (Phase 5 gate diagnostic 3: Tempo refused such a trace as too large).
pub(crate) fn request_span(method: &str, target: &[u8]) -> Span {
    tracing::info_span!(
        parent: None,
        "edge.request",
        otel.kind = "server",
        kn.entry = true,
        http.request.method = kn_edge_core::metrics::span_method(method),
        url.path = %path_of(target),
        kn.request.id = Empty,
        kn.route = Empty,
        kn.user.id = Empty,
        upstream = Empty,
        amr = Empty,
        actor = Empty,
        http.response.status_code = Empty,
        kn.api.deprecated = Empty,
    )
}

/// `edge.upstream.connect`, a child of the entry span: from choosing the upstream until Pingora
/// holds a connection to it, a pooled one (`reused = true`) or a new one. Its time is what a
/// request waits for an upstream connection, which the entry span would otherwise show only as a
/// gap before the upstream's own span.
pub(crate) fn connect_span(entry: &Span) -> Span {
    tracing::info_span!(parent: entry, "edge.upstream.connect", reused = Empty)
}

/// The path of a request target: everything before `?` or `#`, at most 2048 bytes, lossy UTF-8.
/// An absolute-form target keeps only its path.
fn path_of(target: &[u8]) -> String {
    let end = target
        .iter()
        .position(|b| *b == b'?' || *b == b'#')
        .unwrap_or(target.len());
    let mut path = &target[..end];
    if let Some(scheme) = path.windows(3).position(|w| w == b"://") {
        let rest = &path[scheme + 3..];
        path = rest
            .iter()
            .position(|b| *b == b'/')
            .map_or(b"/".as_slice(), |slash| &rest[slash..]);
    }
    let path = &path[..path.len().min(2048)];
    String::from_utf8_lossy(path).into_owned()
}

/// Records what the edge learned about the request on its entry span. Call it after
/// [`join`]: recording the tenant starts the span, and a started span takes no parent.
pub(crate) fn stamp(span: &Span, stamp: &Stamp) {
    if !stamp.request_id.is_empty() {
        span.record("kn.request.id", stamp.request_id.as_str());
    }
    if let Some(route) = &stamp.route {
        span.record("kn.route", route.as_str());
    }
    if let Some(tenant) = stamp.tenant {
        kn_telemetry::tenant::record(span, tenant);
        if let Some(user) = stamp.user {
            span.record("kn.user.id", tracing::field::display(user));
        }
    }
}

/// Records the answered status on the entry span as an integer. tracing-opentelemetry has no
/// `record_u64`, so a `u16` would go through `record_debug` and export as the string `"200"`:
/// Tempo's `select()` then answers `nil` for it and `status_code = 200` never matches (kn-dev
/// spec p5/17 C2, C9).
pub(crate) fn status(span: &Span, status: u16) {
    span.record("http.response.status_code", i64::from(status));
}

/// Names the route of a deprecated operation on the entry span (kn-dev spec p10/15 R28), so the
/// request log shows which apps still call it.
pub(crate) fn deprecated(span: &Span, route: &str) {
    span.record("kn.api.deprecated", route);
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
    fn no_query_on_the_span() {
        assert_eq!(path_of(b"/acme/api/accounts?token=secret#frag"), "/acme/api/accounts");
        assert_eq!(path_of(b"http://app.example.test/acme/x?q=1"), "/acme/x");
        assert_eq!(path_of(b"http://app.example.test"), "/");
        assert_eq!(path_of(b"/a#b?c"), "/a");
        assert_eq!(path_of(&[b'/'; 4000]).len(), 2048);
    }

    /// C2: the exported entry span carries the tenant, the route, the user, the request id and
    /// the path without its query; a trusted parent stays its parent though the stamp starts it.
    #[test]
    fn entry_span_is_exported_with_its_stamp() {
        let traced = kn_telemetry::testing::Traced::new();
        let tenant = uuid::Uuid::from_u128(0xa);
        let user = uuid::Uuid::from_u128(0xb);
        tracing::dispatcher::with_default(traced.dispatch(), || {
            let span = request_span("GET", b"/acme/api/users?token=secret");
            join(
                &span,
                &ClientTrace::Parent {
                    traceparent: PARENT.to_owned(),
                    tracestate: None,
                },
            );
            stamp(
                &span,
                &Stamp {
                    route: Some("core.api".to_owned()),
                    tenant: Some(tenant),
                    user: Some(user),
                    request_id: "rid".to_owned(),
                    label: "core.api".to_owned(),
                },
            );
            assert!(headers(&span).is_some());
        });
        let exported = traced.span("edge.request");
        assert_eq!(
            exported.span_context.trace_id().to_string(),
            "4bf92f3577b34da6a3ce929d0e0e4736"
        );
        assert_eq!(traced.tenant("edge.request"), Some(tenant.to_string()));
        assert_eq!(
            traced.attribute("edge.request", "kn.route").as_deref(),
            Some("core.api")
        );
        assert_eq!(traced.attribute("edge.request", "kn.user.id"), Some(user.to_string()));
        assert_eq!(
            traced.attribute("edge.request", "kn.request.id").as_deref(),
            Some("rid")
        );
        assert_eq!(
            traced.attribute("edge.request", "url.path").as_deref(),
            Some("/acme/api/users")
        );
        assert_eq!(traced.attribute("edge.request", "kn.entry").as_deref(), Some("true"));
    }

    /// C2: an entry span opened while another span is current is still a root: its own trace,
    /// no parent. In the all-in-one binary a core span can be current on the worker thread.
    #[test]
    fn entry_span_is_a_root_inside_another_span() {
        let traced = kn_telemetry::testing::Traced::new();
        tracing::dispatcher::with_default(traced.dispatch(), || {
            let outer = tracing::info_span!("wasm.compile");
            let _entered = outer.enter();
            let span = request_span("GET", b"/acme/api/users");
            join(&span, &ClientTrace::None);
            stamp(
                &span,
                &Stamp {
                    request_id: "rid".to_owned(),
                    ..Stamp::default()
                },
            );
            drop(span);
        });
        let outer = traced.span("wasm.compile");
        let entry = traced.span("edge.request");
        assert_ne!(entry.span_context.trace_id(), outer.span_context.trace_id());
        assert_eq!(entry.parent_span_id, SpanId::INVALID);
    }

    /// C2: a refusal before the tenant resolved exports no tenant and no user.
    #[test]
    fn no_tenant_without_a_resolved_tenant() {
        let traced = kn_telemetry::testing::Traced::new();
        tracing::dispatcher::with_default(traced.dispatch(), || {
            let span = request_span("GET", b"/nobody/api/users");
            stamp(
                &span,
                &Stamp {
                    user: Some(uuid::Uuid::from_u128(0xb)),
                    ..Stamp::default()
                },
            );
            drop(span);
        });
        assert_eq!(traced.tenant("edge.request"), None);
        assert_eq!(traced.attribute("edge.request", "kn.user.id"), None);
    }

    /// C2, C9: the status exports as an OTLP integer, so Tempo's `select()` returns it and
    /// `status_code = 401` matches it; a string `"401"` does neither.
    #[test]
    fn entry_span_status_is_an_integer() {
        let traced = kn_telemetry::testing::Traced::new();
        tracing::dispatcher::with_default(traced.dispatch(), || {
            let span = request_span("GET", b"/acme/api/users");
            status(&span, 401);
        });
        let exported = traced.span("edge.request");
        let value = exported
            .attributes
            .iter()
            .find(|attribute| attribute.key.as_str() == "http.response.status_code")
            .map(|attribute| attribute.value.clone());
        assert_eq!(value, Some(opentelemetry::Value::I64(401)));
    }

    /// kn-dev spec p5/18 C1: a standard method as is, any other as `_OTHER`, never the raw token.
    #[test]
    fn entry_span_method_is_standard_or_other() {
        for (method, recorded) in [
            ("GET", "GET"),
            ("HEAD", "HEAD"),
            ("POST", "POST"),
            ("PUT", "PUT"),
            ("PATCH", "PATCH"),
            ("DELETE", "DELETE"),
            ("OPTIONS", "OPTIONS"),
            ("PROPFIND", "_OTHER"),
            ("get", "_OTHER"),
            ("X-ATTACKER-1234", "_OTHER"),
        ] {
            let traced = kn_telemetry::testing::Traced::new();
            tracing::dispatcher::with_default(traced.dispatch(), || {
                drop(request_span(method, b"/acme/api/users"));
            });
            assert_eq!(
                traced.attribute("edge.request", "http.request.method").as_deref(),
                Some(recorded),
                "{method}"
            );
        }
    }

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
