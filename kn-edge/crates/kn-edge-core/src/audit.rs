//! Security events (spec p1/10 → Observability; R23). Each refusal is one `tracing` event with
//! target `security` and an `event` field: `auth.refused` (reason, route id, tenant id),
//! `authz.denied` (route id, permission), `authz.error` (route id, the diagnostics),
//! `cors.refused`, `proxy.refused` (peer) and `request.refused` (framing, upgrade, `Connection`
//! nomination, a downstream deadline; peer). They replace today's audit filter. No event and no
//! span field carries a token, an assertion, a body or a query string (C27, spec 09b X19).

use std::net::IpAddr;

use uuid::Uuid;

/// The target of every security event.
pub const TARGET: &str = "security";

/// The fields of the request span the adapter opens: route id, status, tenant id, upstream,
/// duration, the request id and the path without its query. Never a body (C27), never a query
/// string (spec 09b X19: end-session's `GET` carries `id_token_hint`).
pub const REQUEST_SPAN_FIELDS: [&str; 7] = [
    "route",
    "status",
    "tenant",
    "upstream",
    "duration_ms",
    "request_id",
    "path",
];

/// The path of `target` without its query: what logs and spans record.
pub fn loggable_path(target: &[u8]) -> String {
    let path = target.split(|b| *b == b'?').next().unwrap_or_default();
    String::from_utf8_lossy(path).into_owned()
}

/// `auth.refused`: a credential refused with `401` (or a key outage's `503`).
pub fn auth_refused(reason: &str, route: &str, tenant: Option<Uuid>) {
    tracing::warn!(target: "security", event = "auth.refused", reason, route, tenant = ?tenant, "credential refused");
}

/// `authz.denied`: the route check denied.
pub fn authz_denied(route: &str, permission: Option<&str>, forbid: bool) {
    tracing::warn!(target: "security", event = "authz.denied", route, permission = ?permission, forbid, "route check denied");
}

/// `authz.error`: Cedar reported a diagnostic error or refused to build the request.
pub fn authz_error(route: &str, diagnostics: &str) {
    tracing::error!(target: "security", event = "authz.error", route, diagnostics, "route check errored; denied");
}

/// `cors.refused`: a disallowed origin.
pub fn cors_refused(route: &str, origin: &str) {
    tracing::warn!(target: "security", event = "cors.refused", route, origin, "CORS request refused");
}

/// `proxy.refused`: a connection refused by the PROXY policy (the adapter's wrapper).
pub fn proxy_refused(peer: IpAddr, reason: &str) {
    tracing::warn!(target: "security", event = "proxy.refused", %peer, reason, "connection refused");
}

/// `request.refused`: a framing rule, an upgrade, a `Connection` nomination or a downstream
/// deadline.
pub fn request_refused(peer: IpAddr, reason: &str) {
    tracing::warn!(target: "security", event = "request.refused", %peer, reason, "request refused");
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::testing::capture_logs;

    #[test]
    fn refusals_emit_security_events() {
        let tenant = Uuid::now_v7();
        let peer: IpAddr = "203.0.113.9".parse().unwrap();
        let logs = capture_logs(|| {
            auth_refused("signature", "core.api", Some(tenant));
            authz_denied("core.api.admin", Some("API_ACCESS"), false);
            authz_error("core.api", "policy0: overflow");
            cors_refused("core.api", "https://evil.example.test");
            proxy_refused(peer, "untrusted sender");
            request_refused(peer, "content-length-and-transfer-encoding");
        });
        for event in [
            "auth.refused",
            "authz.denied",
            "authz.error",
            "cors.refused",
            "proxy.refused",
            "request.refused",
        ] {
            assert!(
                logs.lines().any(|l| l.contains(TARGET) && l.contains(event)),
                "{event} missing:\n{logs}"
            );
        }
        assert!(logs.contains(&tenant.to_string()));
    }

    #[test]
    fn no_body_attribute_on_spans() {
        assert!(
            REQUEST_SPAN_FIELDS
                .iter()
                .all(|f| !f.contains("body") && !f.contains("query"))
        );
        assert_eq!(
            loggable_path(b"/acme/end-session?id_token_hint=secret"),
            "/acme/end-session"
        );
        assert_eq!(loggable_path(b"/acme/api/users"), "/acme/api/users");
    }
}
