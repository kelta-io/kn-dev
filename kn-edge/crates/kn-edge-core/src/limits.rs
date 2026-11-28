//! Limits and upstream timeouts (spec p1/10 → Limits and upstream timeouts, rule 8).
//!
//! The body limit is the route's `maxBodyBytes` when it has one, else the request context's
//! `edge.request.max-body-bytes` (the tenant's value, which needs the platform-admin grant, else
//! the tier's, else the platform's). Upstream timeouts are the route's `timeouts` over the
//! `edge.upstream.*` defaults; `sse` routes get an idle timeout. `http` routes have no total cap,
//! and an `http` route that declares `timeouts.idleMs` (a module route whose `responseMode` is
//! `stream`, kn-dev spec p4/16) waits that long for each read instead of `readMs`, so a long
//! download is bounded by core's stream limits, never cut by the edge's read timeout.

use std::time::Duration;

use kn_routes::{Kind, Route};

use crate::settings::{CONNECT_TIMEOUT, RESPONSE_TIMEOUT, SSE_IDLE_TIMEOUT, Values, WRITE_TIMEOUT, WS_IDLE_TIMEOUT};

/// The upstream timeouts of one forwarded request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpstreamTimeouts {
    /// Connect.
    pub connect: Duration,
    /// Read: the time to the next response bytes.
    pub read: Duration,
    /// Write.
    pub write: Duration,
    /// Idle: the wait for each read of an `sse` or `ws` stream, and of an `http` route that
    /// declares `timeouts.idleMs` (a streamed download); `None` on other `http` routes.
    pub idle: Option<Duration>,
}

/// The body limit of `route` in the request context `values`.
pub fn max_body_bytes(route: &Route, values: &Values) -> u64 {
    route.max_body_bytes.unwrap_or_else(|| values.max_body_bytes())
}

/// The upstream timeouts of `route` (platform `values`).
pub fn timeouts(route: &Route, values: &Values) -> UpstreamTimeouts {
    let ms = |over: Option<u64>, key: &str| over.map_or_else(|| values.millis(key), Duration::from_millis);
    let idle = match route.kind {
        Kind::Http => route.timeouts.idle_ms.map(Duration::from_millis),
        Kind::Sse => Some(ms(route.timeouts.idle_ms, SSE_IDLE_TIMEOUT)),
        Kind::Ws => Some(ms(route.timeouts.idle_ms, WS_IDLE_TIMEOUT)),
    };
    UpstreamTimeouts {
        connect: ms(route.timeouts.connect_ms, CONNECT_TIMEOUT),
        read: ms(route.timeouts.read_ms, RESPONSE_TIMEOUT),
        write: ms(route.timeouts.write_ms, WRITE_TIMEOUT),
        idle,
    }
}

/// `true` for the methods retried once on a stale pooled connection (`GET`, `HEAD`, `OPTIONS`,
/// `PUT`, `DELETE`).
pub fn is_idempotent(method: &str) -> bool {
    matches!(method, "GET" | "HEAD" | "OPTIONS" | "PUT" | "DELETE")
}

/// The header bytes of a request head, as the `431` check counts them: each name, value and the
/// four bytes of `": "` and CRLF.
pub fn header_bytes(headers: &http::HeaderMap) -> u64 {
    headers
        .iter()
        .map(|(name, value)| (name.as_str().len() + value.len() + 4) as u64)
        .sum()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::Value;

    use super::*;
    use crate::settings::MAX_BODY_BYTES;
    use crate::testing;

    #[test]
    fn route_override_wins() {
        let values = testing::values_with(&[(MAX_BODY_BYTES, Value::from(4096))]);
        let mut route = testing::route("core.api", "/api/**");
        assert_eq!(max_body_bytes(&route, &values), 4096);
        route.max_body_bytes = Some(1_000_000);
        assert_eq!(max_body_bytes(&route, &values), 1_000_000);
        route.timeouts.read_ms = Some(1500);
        let t = timeouts(&route, &values);
        assert_eq!(t.read, Duration::from_millis(1500));
        assert_eq!(t.connect, Duration::from_millis(5000));
        assert_eq!(t.write, Duration::from_millis(30000));
        assert_eq!(t.idle, None);
    }

    #[test]
    fn tenant_value_applies() {
        let tenant = testing::tenant_values_with(
            &[(MAX_BODY_BYTES, Value::from(20_000))],
            &[(MAX_BODY_BYTES, Value::from(2048))],
        );
        let route = testing::route("core.api", "/api/**");
        assert_eq!(max_body_bytes(&route, &tenant), 2048);
        let defaults = testing::values_with(&[]);
        assert_eq!(max_body_bytes(&route, &defaults), 10_485_760);
    }

    #[test]
    fn sse_routes_get_the_idle_timeout() {
        let values = testing::values_with(&[]);
        let mut route = testing::route("core.events", "/api/events");
        route.kind = Kind::Sse;
        assert_eq!(timeouts(&route, &values).idle, Some(Duration::from_millis(300_000)));
        route.timeouts.idle_ms = Some(10_000);
        assert_eq!(timeouts(&route, &values).idle, Some(Duration::from_millis(10_000)));
    }

    /// kn-dev spec p4/16: a streamed module download (`http` with `idleMs`) waits the declared
    /// idle for each read, as a stream does; a plain `http` route keeps `readMs` alone.
    #[test]
    fn http_routes_with_an_idle_timeout_read_by_it() {
        let values = testing::values_with(&[]);
        let mut route = testing::route("module.acc-x.file", "/modules/acc-x/file");
        route.timeouts.read_ms = Some(15_000);
        assert_eq!(timeouts(&route, &values).idle, None);
        route.timeouts.idle_ms = Some(kn_routes::module::STREAM_IDLE_MS);
        let t = timeouts(&route, &values);
        assert_eq!(t.idle, Some(Duration::from_millis(86_400_000)));
        assert_eq!(t.read, Duration::from_millis(15_000));
    }

    #[test]
    fn idempotent_methods() {
        for m in ["GET", "HEAD", "OPTIONS", "PUT", "DELETE"] {
            assert!(is_idempotent(m));
        }
        assert!(!is_idempotent("POST") && !is_idempotent("PATCH"));
    }
}
