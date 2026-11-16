//! Which of a caller's request headers a route call passes to the module (kn-dev spec p4/06 C14).
//!
//! A `required` route's caller is a signed-in user, and a module installed by URL is untrusted:
//! an allowlist sends what a route needs and nothing else of the user's browser. A `public`
//! route's caller is a provider whose signature scheme the platform cannot list, so every
//! end-to-end header passes but a fixed denylist. `Content-Type` and `Idempotency-Key` go
//! through the call client, which signs them (`hct`, `idk`).

use axum::http::header::{CONNECTION, HeaderMap, HeaderName, HeaderValue};

/// A `required` route: only these (beside `Content-Type` and `Idempotency-Key`).
pub(crate) const ALLOWED: [&str; 4] = ["accept", "accept-language", "if-match", "last-event-id"];

/// A `public` route: every header but these, the prefixes of [`DENIED_PREFIXES`] and the headers
/// `Connection` names.
pub(crate) const DENIED: [&str; 24] = [
    "authorization",
    "cookie",
    "host",
    "forwarded",
    "x-real-ip",
    "x-request-id",
    "traceparent",
    "tracestate",
    "content-length",
    "transfer-encoding",
    "expect",
    "accept-encoding",
    "te",
    "trailer",
    "upgrade",
    "connection",
    "keep-alive",
    "range",
    "if-range",
    "if-none-match",
    "if-modified-since",
    // Signed and sent by the call client.
    "content-type",
    "idempotency-key",
    // Hop-by-hop on an HTTP/1.1 upgrade to HTTP/2: never end-to-end.
    "http2-settings",
];

/// Denied by prefix on a `public` route (a caller's `Kn-Access-Token` and `Kn-Assertion` among
/// them).
pub(crate) const DENIED_PREFIXES: [&str; 4] = ["x-forwarded-", "kn-", "proxy-", "sec-websocket-"];

fn denied(name: &str, named_by_connection: &[String]) -> bool {
    DENIED.contains(&name)
        || DENIED_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        || named_by_connection.iter().any(|named| named == name)
}

/// The caller's headers a route call forwards, in order, repeats kept.
pub(crate) fn forwarded(headers: &HeaderMap, public: bool) -> Vec<(HeaderName, HeaderValue)> {
    let named: Vec<String> = headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(|name| name.trim().to_ascii_lowercase())
        .filter(|name| !name.is_empty())
        .collect();
    headers
        .iter()
        .filter(|(name, _)| {
            let name = name.as_str();
            if public {
                !denied(name, &named)
            } else {
                ALLOWED.contains(&name)
            }
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn request(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(
                HeaderName::try_from(*name).unwrap(),
                HeaderValue::try_from(*value).unwrap(),
            );
        }
        map
    }

    fn names(forwarded: &[(HeaderName, HeaderValue)]) -> Vec<&str> {
        forwarded.iter().map(|(name, _)| name.as_str()).collect()
    }

    #[test]
    fn a_required_route_forwards_only_the_allowlist() {
        let headers = request(&[
            ("accept", "text/csv"),
            ("accept-language", "nl"),
            ("if-match", "\"1\""),
            ("last-event-id", "7"),
            ("content-type", "application/json"),
            ("idempotency-key", "k"),
            ("user-agent", "browser"),
            ("x-custom", "1"),
            ("cookie", "a=b"),
            ("x-forwarded-for", "203.0.113.9"),
            ("origin", "https://app.example"),
        ]);
        assert_eq!(
            names(&forwarded(&headers, false)),
            ["accept", "accept-language", "if-match", "last-event-id"]
        );
    }

    #[test]
    fn a_public_route_forwards_all_but_the_denylist() {
        let headers = request(&[
            ("stripe-signature", "t=1,v1=abc"),
            ("webhook-signature", "v1,abc"),
            ("svix-id", "msg_1"),
            ("x-hub-signature-256", "sha256=abc"),
            ("user-agent", "Provider/1.0"),
            ("accept", "*/*"),
            ("authorization", "Bearer x"),
            ("cookie", "a=b"),
            ("x-forwarded-for", "203.0.113.9"),
            ("x-real-ip", "203.0.113.9"),
            ("kn-access-token", "forged"),
            ("kn-assertion", "forged"),
            ("traceparent", "00-1-2-01"),
            ("connection", "keep-alive, X-Hop"),
            ("x-hop", "1"),
            ("proxy-authorization", "Basic x"),
            ("range", "bytes=0-1"),
            ("sec-websocket-key", "x"),
            ("content-type", "application/json"),
            ("content-length", "2"),
        ]);
        assert_eq!(
            names(&forwarded(&headers, true)),
            [
                "stripe-signature",
                "webhook-signature",
                "svix-id",
                "x-hub-signature-256",
                "user-agent",
                "accept"
            ]
        );
    }
}
