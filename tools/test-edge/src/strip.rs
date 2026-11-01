//! Header stripping (spec p1/06 Caller identity contract; spec p1/10 → Forwarding → Stripped
//! headers). The edge removes every client header it owns or that a service could mistake for
//! an identity, before it sets its own.

use http::header::{CONNECTION, HeaderMap, HeaderName};

/// Removed when the name starts with one of these (lower case): the edge's own namespace and
/// the identity, tenant, client-IP and geo headers the reference gateway stamped.
pub const STRIPPED_PREFIXES: &[&str] = &["kn-", "x-user-", "x-tenant-", "x-kelta-", "x-geo-"];

/// Removed by name: identity, request-id, forwarding, path and method override and client-IP
/// headers.
pub const STRIPPED_NAMES: &[&str] = &[
    "x-forwarded-user",
    "x-forwarded-groups",
    "x-forwarded-roles",
    "x-connected-app-id",
    "x-cerbos-scope",
    "x-request-id",
    "x-forwarded-for",
    "x-forwarded-proto",
    "x-forwarded-host",
    "x-real-ip",
    "forwarded",
    "x-original-url",
    "x-rewrite-url",
    "x-forwarded-prefix",
    "x-forwarded-port",
    "x-forwarded-server",
    "x-http-method-override",
    "x-http-method",
    "x-method-override",
    "true-client-ip",
    "x-client-ip",
    "cf-connecting-ip",
    "fastly-client-ip",
    "x-cluster-client-ip",
];

/// Hop-by-hop headers (RFC 9110 §7.6.1), plus `Proxy-Authorization`. The edge frames each
/// upstream request and each answer itself.
pub const HOP_BY_HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-connection",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// Removes from a client request every header [`is_stripped`] names and every header
/// `Connection` nominates. `Content-Length` goes too: the forwarded body is framed again.
pub fn strip_request(headers: &mut HeaderMap) {
    remove_nominated(headers);
    let doomed: Vec<HeaderName> = headers
        .keys()
        .filter(|name| is_stripped(name.as_str()) || *name == http::header::CONTENT_LENGTH)
        .cloned()
        .collect();
    for name in doomed {
        headers.remove(&name);
    }
}

/// Removes the hop-by-hop headers from an upstream answer.
pub fn strip_response(headers: &mut HeaderMap) {
    remove_nominated(headers);
    for name in HOP_BY_HOP {
        headers.remove(*name);
    }
}

/// Whether a request header (lower-case name) is removed: a listed prefix or name, a hop-by-hop
/// header, or any name with `_`, which CGI-style stacks map to the same variable as `-`.
pub fn is_stripped(name: &str) -> bool {
    STRIPPED_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        || STRIPPED_NAMES.contains(&name)
        || HOP_BY_HOP.contains(&name)
        || name.contains('_')
}

fn remove_nominated(headers: &mut HeaderMap) {
    let nominated: Vec<HeaderName> = headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|name| HeaderName::from_bytes(name.trim().to_ascii_lowercase().as_bytes()).ok())
        .collect();
    for name in nominated {
        headers.remove(&name);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use http::HeaderValue;

    use super::*;

    #[test]
    fn every_listed_header_is_removed() {
        let mut headers = HeaderMap::new();
        let mut names: Vec<String> = STRIPPED_NAMES.iter().map(|n| (*n).to_owned()).collect();
        names.extend(HOP_BY_HOP.iter().map(|n| (*n).to_owned()));
        names.extend(STRIPPED_PREFIXES.iter().map(|p| format!("{p}anything")));
        names.extend(
            [
                "x_user_id",
                "kn-assertion",
                "x-user-id",
                "x-tenant-id",
                "x-tenant-slug",
                "content-length",
            ]
            .map(str::to_owned),
        );
        for name in &names {
            headers.append(
                HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_static("1"),
            );
        }
        headers.insert(CONNECTION, HeaderValue::from_static("x-nominated, Keep-Alive"));
        headers.insert("x-nominated", HeaderValue::from_static("1"));
        headers.insert("accept", HeaderValue::from_static("application/json"));
        headers.insert("authorization", HeaderValue::from_static("Bearer t"));
        headers.insert("cookie", HeaderValue::from_static("a=b"));
        headers.insert("host", HeaderValue::from_static("localhost"));
        strip_request(&mut headers);
        let mut left: Vec<&str> = headers.keys().map(HeaderName::as_str).collect();
        left.sort_unstable();
        assert_eq!(left, vec!["accept", "authorization", "cookie", "host"]);
    }

    #[test]
    fn answers_lose_hop_by_hop_headers_only() {
        let mut headers = HeaderMap::new();
        headers.insert(CONNECTION, HeaderValue::from_static("x-nominated"));
        headers.insert("x-nominated", HeaderValue::from_static("1"));
        headers.insert("transfer-encoding", HeaderValue::from_static("chunked"));
        headers.insert("location", HeaderValue::from_static("/x"));
        headers.append("set-cookie", HeaderValue::from_static("a=1"));
        headers.append("set-cookie", HeaderValue::from_static("b=2"));
        strip_response(&mut headers);
        assert_eq!(headers.get_all("set-cookie").iter().count(), 2);
        assert!(headers.contains_key("location"));
        assert!(!headers.contains_key("x-nominated"));
        assert!(!headers.contains_key("transfer-encoding"));
        assert!(!headers.contains_key(CONNECTION));
    }
}
