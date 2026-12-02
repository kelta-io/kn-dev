//! Stripped headers (spec p1/10 → Forwarding → Stripped headers; pipeline step 3).
//!
//! Before any step reads a header, the edge removes every client header it owns: its `Kn-`
//! namespace, the identity, tenant, client-IP and geo headers the reference gateway stamped, the
//! path and method overrides other stacks act on, every name holding `_` (the CGI family maps
//! `X_User_Id` to `X-User-Id`), the hop-by-hop headers and every header `Connection` nominates.
//! `X-Forwarded-For` and `X-Forwarded-Proto` are read first, for the client address only.
//! [`END_TO_END`] names the one `Kn-` header a client sends end to end: `Kn-Operation-Plan`
//! (kn-dev spec p8/06 R15), a claim the owning service checks with core and never trusts.
//! `Authorization` and `Cookie` stay until the credential step; the plan removes them unless the
//! route has `forwardCredentials`.

use http::HeaderMap;
use http::header::{CONNECTION, HeaderName};

/// Prefixes of removed names (lowercase).
pub const PREFIXES: [&str; 5] = ["kn-", "x-user-", "x-tenant-", "x-kelta-", "x-geo-"];

/// The client headers of the `kn-` namespace the edge forwards end to end (lowercase): the
/// operation plan a person's request carries out (kn-dev spec p8/06 R12, R15). It grants nothing:
/// the service that owns the route reserves the plan with core and refuses a mismatch. A
/// `Connection` header that nominates it still removes it.
pub const END_TO_END: [&str; 1] = ["kn-operation-plan"];

/// Removed names (lowercase), besides the prefixes and the hop-by-hop headers.
pub const LISTED: [&str; 24] = [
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

/// The hop-by-hop headers (RFC 9110 §7.6.1). The edge frames the upstream request itself.
pub const HOP_BY_HOP: [&str; 7] = [
    "connection",
    "keep-alive",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// The headers the edge sets on a forwarded request; a `Connection` header that nominates one
/// answers `400` (finding 2).
pub const EDGE_SET: [&str; 7] = [
    "kn-assertion",
    "x-request-id",
    "x-forwarded-for",
    "x-forwarded-proto",
    "x-forwarded-host",
    "traceparent",
    "tracestate",
];

/// What step 3 leaves for the later steps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stripped {
    /// Every name removed from the client's headers (lowercase, each once).
    pub removed: Vec<HeaderName>,
    /// The client's `X-Forwarded-For` values, in order, for the client address.
    pub forwarded_for: Vec<String>,
    /// The client's first `X-Forwarded-Proto`, for the public scheme.
    pub forwarded_proto: Option<String>,
}

/// A `Connection` header nominated a header the edge sets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NominatesEdgeHeader(pub String);

/// `true` when step 3 removes `name` (any case) whatever `Connection` says.
pub fn is_stripped_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains('_')
        || (PREFIXES.iter().any(|p| name.starts_with(p)) && !END_TO_END.contains(&name.as_str()))
        || LISTED.contains(&name.as_str())
        || HOP_BY_HOP.contains(&name.as_str())
}

/// Step 3 on `headers`, which keeps every header not removed.
pub fn strip(headers: &mut HeaderMap) -> Result<Stripped, NominatesEdgeHeader> {
    let nominated: Vec<String> = headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|token| token.trim().to_ascii_lowercase())
        .filter(|token| !token.is_empty())
        .collect();
    if let Some(edge) = nominated.iter().find(|n| EDGE_SET.contains(&n.as_str())) {
        return Err(NominatesEdgeHeader(edge.clone()));
    }
    let forwarded_for = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .map(str::to_owned)
        .collect();
    let forwarded_proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let mut removed: Vec<HeaderName> = headers
        .keys()
        .filter(|name| is_stripped_name(name.as_str()) || nominated.iter().any(|n| n == name.as_str()))
        .cloned()
        .collect();
    removed.dedup();
    for name in &removed {
        headers.remove(name);
    }
    Ok(Stripped {
        removed,
        forwarded_for,
        forwarded_proto,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use http::HeaderValue;

    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(
                HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        map
    }

    fn kept(map: &HeaderMap) -> Vec<String> {
        let mut names: Vec<String> = map.keys().map(|k| k.as_str().to_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn every_listed_header_is_removed() {
        let mut pairs: Vec<(&str, &str)> = LISTED.iter().map(|n| (*n, "forged")).collect();
        pairs.extend([("accept", "application/json"), ("authorization", "Bearer abc")]);
        let mut map = headers(&pairs);
        let stripped = strip(&mut map).unwrap();
        assert_eq!(kept(&map), ["accept", "authorization"]);
        assert_eq!(stripped.removed.len(), LISTED.len());
        assert_eq!(stripped.forwarded_for, ["forged"]);
        assert_eq!(stripped.forwarded_proto.as_deref(), Some("forged"));
    }

    #[test]
    fn prefix_rules_cover_unlisted_names() {
        let mut map = headers(&[
            ("X-User-Id", "1"),
            ("X-User-Anything-New", "1"),
            ("X-Tenant-ID", "t"),
            ("X-Tenant-Slug", "acme"),
            ("X-Kelta-Whatever", "1"),
            ("X-Geo-Country", "NL"),
            ("X-Users", "kept: not the prefix"),
        ]);
        strip(&mut map).unwrap();
        assert_eq!(kept(&map), ["x-users"]);
    }

    #[test]
    fn kn_prefix_is_always_removed() {
        let mut map = headers(&[("Kn-Assertion", "forged"), ("KN-Anything", "x"), ("kn-", "x")]);
        strip(&mut map).unwrap();
        assert!(map.is_empty());
    }

    /// kn-dev spec p8/06 R15: `Kn-Operation-Plan` passes end to end, and only it; a `Connection`
    /// header that nominates it removes it as any nominated header.
    #[test]
    fn the_operation_plan_header_is_forwarded_end_to_end() {
        let mut map = headers(&[
            ("Kn-Operation-Plan", "019a7a10-0000-7000-8000-000000000001"),
            ("Kn-Operation-Plans", "x"),
            ("Kn-Assertion", "forged"),
        ]);
        strip(&mut map).unwrap();
        assert_eq!(kept(&map), ["kn-operation-plan"]);
        assert!(!is_stripped_name("KN-OPERATION-PLAN"));
        let mut map = headers(&[("Connection", "kn-operation-plan"), ("Kn-Operation-Plan", "x")]);
        strip(&mut map).unwrap();
        assert!(map.is_empty(), "{:?}", kept(&map));
    }

    #[test]
    fn underscore_names_are_removed() {
        let mut map = headers(&[
            ("X_User_Id", "1"),
            ("Authorization_", "x"),
            ("my_header", "x"),
            ("ok", "1"),
        ]);
        strip(&mut map).unwrap();
        assert_eq!(kept(&map), ["ok"]);
    }

    #[test]
    fn override_and_client_ip_headers_are_removed() {
        let mut map = headers(&[
            ("X-Original-URL", "/admin"),
            ("X-Rewrite-URL", "/admin"),
            ("X-HTTP-Method-Override", "DELETE"),
            ("X-Method-Override", "DELETE"),
            ("X-HTTP-Method", "DELETE"),
            ("True-Client-IP", "1.2.3.4"),
            ("CF-Connecting-IP", "1.2.3.4"),
            ("Fastly-Client-IP", "1.2.3.4"),
            ("X-Cluster-Client-IP", "1.2.3.4"),
            ("X-Client-IP", "1.2.3.4"),
            ("X-Real-IP", "1.2.3.4"),
            ("Forwarded", "for=1.2.3.4"),
        ]);
        strip(&mut map).unwrap();
        assert!(map.is_empty(), "{:?}", kept(&map));
    }

    #[test]
    fn hop_by_hop_and_nominated_headers_are_removed() {
        let mut map = headers(&[
            ("Connection", "keep-alive, X-Secret-Hop"),
            ("Keep-Alive", "timeout=5"),
            ("Proxy-Connection", "keep-alive"),
            ("TE", "trailers"),
            ("Trailer", "x"),
            ("Upgrade", "websocket"),
            ("X-Secret-Hop", "1"),
            ("Accept", "*/*"),
        ]);
        strip(&mut map).unwrap();
        assert_eq!(kept(&map), ["accept"]);
        for edge in EDGE_SET {
            let mut map = headers(&[("Connection", &format!("close, {}", edge.to_uppercase()))]);
            assert_eq!(strip(&mut map).unwrap_err(), NominatesEdgeHeader(edge.to_owned()));
        }
    }
}
