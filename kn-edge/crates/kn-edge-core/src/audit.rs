//! Security events (spec p1/10 → Observability; R23). Each refusal is one `tracing` event with
//! target `security` and an `event` field: `auth.refused` (reason, route id, tenant id),
//! `authz.denied` (route id, permission), `authz.error` (route id, the diagnostics),
//! `cors.refused`, `proxy.refused` (peer) and `request.refused` (framing, upgrade, `Connection`
//! nomination, a downstream deadline; peer). They replace today's audit filter. No event and no
//! span field carries a token, an assertion, a body or a query string (C27, spec 09b X19).
//!
//! A signed-in caller the route check denies is also an `access.denied` audit event for the
//! tenant's log (kn-dev spec p2/11): [`coalesce`] holds its windows, [`reporter`] its reports to
//! core. Refusals with no principal stay these log lines and metrics.

pub mod coalesce;
#[cfg(test)]
mod it;
pub mod reporter;

use std::net::IpAddr;

use uuid::Uuid;

/// The target of every security event.
pub const TARGET: &str = "security";

/// The fields of the request span the adapter opens: route id, status, tenant id, upstream,
/// the credential's `amr` and a delegated token's acting principal (kn-dev spec p5/01 C18),
/// duration, the request id and the path without its query. Never a body (C27), never a query
/// string (spec 09b X19: end-session's `GET` carries `id_token_hint`).
pub const REQUEST_SPAN_FIELDS: [&str; 10] = [
    "route",
    "status",
    "tenant",
    "upstream",
    "amr",
    "actor",
    "duration_ms",
    "request_id",
    "path",
    // Kn-dev spec p10/15 R28: the route of a deprecated operation.
    "deprecated",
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
    use crate::pipeline::{Decision, Phase};
    use crate::testing::{self, EdgeBuilder, capture_logs};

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

    /// Spec p2/11 → The `event-types` catalog: the details the edge sends are the catalog's.
    #[test]
    fn details_schema_matches_catalog() {
        assert_eq!(kn_audit::details::problems_for("kn-edge"), Vec::<String>::new());
    }

    /// R7, C6: a refusal with no authenticated principal is a log line and a metric, never an
    /// audit event: its volume is the attacker's choice and it names no account.
    #[tokio::test]
    async fn anonymous_refusal_not_reported() {
        let builder = EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        for head in [
            testing::head("GET", "/acme/api/users", &[]),
            testing::head("GET", "/acme/api/users", &[("authorization", "Bearer not-a-token")]),
            testing::head("GET", "/acme/api/users", &[("authorization", "Basic abc")]),
            testing::head("GET", "/acme/api/users", &[("authorization", "Bearer kpat_nope")]),
        ] {
            let Decision::Reply(reply) = edge.decide(&head, Phase::Ready).await else {
                panic!("not refused");
            };
            assert_eq!(reply.status, 401);
        }
        assert_eq!(edge.reporter().buffered(), 0);
        assert_eq!(edge.reporter().open_windows(), 0);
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
