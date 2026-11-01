//! Trace context (spec p1/10 → Headers the edge sets → Trace context, finding 13). When the
//! client is in `edge.trusted-proxies`, the edge's span joins the client's `traceparent` and
//! `tracestate`. Otherwise the edge starts a new trace and records a client `traceparent` as a
//! span link, so a client can neither force sampling nor join traces it chose. Upstreams always
//! get the edge's own `traceparent`: the plan removes the client's, and the adapter injects the
//! edge span's context.

use http::HeaderMap;

/// How the edge's request span relates to the client's trace context.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ClientTrace {
    /// No usable `traceparent`: a new trace.
    #[default]
    None,
    /// A trusted client: the edge's span is a child of this context.
    Parent {
        /// The client's `traceparent`.
        traceparent: String,
        /// The client's `tracestate`, if any.
        tracestate: Option<String>,
    },
    /// An untrusted client: a new trace with a link to this context.
    Link {
        /// The client's `traceparent`.
        traceparent: String,
    },
}

/// `true` for a W3C `traceparent` of version `00`: `00-<32 hex>-<16 hex>-<2 hex>`, ids not zero.
pub fn is_valid_traceparent(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    let hex = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    parts.len() == 4
        && parts[0] == "00"
        && hex(parts[1], 32)
        && hex(parts[2], 16)
        && hex(parts[3], 2)
        && parts[1].bytes().any(|b| b != b'0')
        && parts[2].bytes().any(|b| b != b'0')
}

/// The relation for a request whose client is `trusted` (in `edge.trusted-proxies`).
pub fn client_trace(headers: &HeaderMap, trusted: bool) -> ClientTrace {
    let Some(traceparent) = headers
        .get("traceparent")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| is_valid_traceparent(v))
    else {
        return ClientTrace::None;
    };
    if trusted {
        ClientTrace::Parent {
            traceparent: traceparent.to_owned(),
            tracestate: headers
                .get("tracestate")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned),
        }
    } else {
        ClientTrace::Link {
            traceparent: traceparent.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use http::HeaderValue;

    use super::*;

    const PARENT: &str = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";

    fn with(traceparent: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("traceparent", HeaderValue::from_str(traceparent).unwrap());
        h.insert("tracestate", HeaderValue::from_static("vendor=1"));
        h
    }

    #[test]
    fn untrusted_traceparent_is_a_link_not_a_parent() {
        assert_eq!(
            client_trace(&with(PARENT), false),
            ClientTrace::Link {
                traceparent: PARENT.into()
            }
        );
        assert_eq!(
            client_trace(&with(PARENT), true),
            ClientTrace::Parent {
                traceparent: PARENT.into(),
                tracestate: Some("vendor=1".into())
            }
        );
    }

    #[test]
    fn malformed_traceparent_is_ignored() {
        for bad in [
            "01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            "00-00000000000000000000000000000000-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01",
            "00-4BF92F3577B34DA6A3CE929D0E0E4736-00f067aa0ba902b7-01",
            "garbage",
        ] {
            assert_eq!(client_trace(&with(bad), true), ClientTrace::None, "{bad}");
        }
        assert_eq!(client_trace(&HeaderMap::new(), true), ClientTrace::None);
    }
}
