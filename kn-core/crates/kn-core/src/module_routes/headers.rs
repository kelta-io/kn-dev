//! Which of a caller's request headers a route call passes to the module (kn-dev spec p4/06 C14).
//!
//! A `required` route's caller is a signed-in user, and a module installed by URL is untrusted:
//! an allowlist sends what a route needs and nothing else of the user's browser. A `public`
//! route's caller is a provider whose signature scheme the platform cannot list, so every
//! end-to-end header passes but a fixed denylist. `Content-Type` and `Idempotency-Key` go
//! through the call client, which signs them (`hct`, `idk`).

use axum::http::header::{CONNECTION, HeaderMap, HeaderName, HeaderValue};

/// A `required` route: only these (beside `Content-Type` and `Idempotency-Key`), and the route's
/// declared `requestHeaders` (kn-dev spec p5/14 C4). The lists are kn-routes', which also refuses
/// a declared name that is on them, so the check and the call never diverge.
pub(crate) const ALLOWED: [&str; 4] = kn_routes::module::REQUIRED_FORWARDED;

/// A `public` route: every header but these, the prefixes of [`DENIED_PREFIXES`] and the headers
/// `Connection` names.
pub(crate) const DENIED: [&str; 24] = kn_routes::module::PUBLIC_STRIPPED;

/// Denied by prefix on a `public` route (a caller's `Kn-Access-Token` and `Kn-Assertion` among
/// them).
pub(crate) const DENIED_PREFIXES: [&str; 4] = kn_routes::module::PUBLIC_STRIPPED_PREFIXES;

fn denied(name: &str, named_by_connection: &[String]) -> bool {
    DENIED.contains(&name)
        || DENIED_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        || named_by_connection.iter().any(|named| named == name)
}

/// A listed header's value core forwards (kn-dev spec p5/14 C4): at most
/// [`kn_routes::module::MAX_REQUEST_HEADER_VALUE_BYTES`] bytes of visible ASCII and spaces.
fn listed_value(value: &HeaderValue) -> bool {
    let bytes = value.as_bytes();
    bytes.len() <= kn_routes::module::MAX_REQUEST_HEADER_VALUE_BYTES
        && bytes.iter().all(|b| *b == b' ' || b.is_ascii_graphic())
}

/// The caller's headers a route call forwards, in order, repeats kept. On a `required` route,
/// `listed` is the route's declared `requestHeaders` (kn-dev spec p5/14 C4): each passes beside
/// [`ALLOWED`] when the request carries it exactly once with a [`listed_value`], is not named by
/// `Connection`, and is dropped otherwise. A `public` route ignores `listed`.
pub(crate) fn forwarded(headers: &HeaderMap, public: bool, listed: &[String]) -> Vec<(HeaderName, HeaderValue)> {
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
                ALLOWED.contains(&name) || listed_once(headers, name, listed, &named)
            }
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// `true` when `name` (lower case) is one of the route's `listed` names and passes C4's rule.
fn listed_once(headers: &HeaderMap, name: &str, listed: &[String], named_by_connection: &[String]) -> bool {
    if !listed.iter().any(|listed| listed.eq_ignore_ascii_case(name))
        || named_by_connection.iter().any(|named| named == name)
    {
        return false;
    }
    let mut values = headers.get_all(name).iter();
    matches!((values.next(), values.next()), (Some(value), None) if listed_value(value))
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
            names(&forwarded(&headers, false, &[])),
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
            names(&forwarded(&headers, true, &[])),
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

    fn listed() -> Vec<String> {
        vec!["MCP-Protocol-Version".to_owned(), "X-Trace-Hint".to_owned()]
    }

    /// Kn-dev spec p5/14 C4: a listed header passes beside the allowlist, matched in any case; a
    /// public route ignores the list, and an unlisted header is still dropped.
    #[test]
    fn listed_header_is_forwarded() {
        let headers = request(&[
            ("accept", "application/json, text/event-stream"),
            ("mcp-protocol-version", "2025-06-18"),
            ("x-trace-hint", "a b=c"),
            ("x-other", "1"),
        ]);
        let out = forwarded(&headers, false, &listed());
        assert_eq!(names(&out), ["accept", "mcp-protocol-version", "x-trace-hint"]);
        assert_eq!(out[1].1, "2025-06-18");
        assert_eq!(names(&forwarded(&headers, false, &[])), ["accept"]);
        // Named by `Connection`: hop-by-hop, never end-to-end.
        let hop = request(&[("connection", "MCP-Protocol-Version"), ("mcp-protocol-version", "1")]);
        assert!(forwarded(&hop, false, &listed()).is_empty());
    }

    /// Kn-dev spec p5/14 C4: a value longer than 256 bytes, or with a byte that is not visible
    /// ASCII or a space, drops the header.
    #[test]
    fn long_value_is_dropped() {
        let at_limit = "v".repeat(256);
        let over = "v".repeat(257);
        let headers = request(&[("mcp-protocol-version", &at_limit), ("x-trace-hint", &over)]);
        assert_eq!(names(&forwarded(&headers, false, &listed())), ["mcp-protocol-version"]);
        let mut tab = HeaderMap::new();
        tab.insert("x-trace-hint", HeaderValue::from_static("a\tb"));
        assert!(forwarded(&tab, false, &listed()).is_empty());
        let mut high = HeaderMap::new();
        high.insert("x-trace-hint", HeaderValue::from_bytes(b"caf\xc3\xa9").unwrap());
        assert!(forwarded(&high, false, &listed()).is_empty());
    }

    /// Kn-dev spec p5/14 C4: a listed header the request repeats is dropped, every copy.
    #[test]
    fn repeated_header_is_dropped() {
        let headers = request(&[
            ("mcp-protocol-version", "2025-06-18"),
            ("x-trace-hint", "1"),
            ("mcp-protocol-version", "2024-11-05"),
        ]);
        assert_eq!(names(&forwarded(&headers, false, &listed())), ["x-trace-hint"]);
    }
}
