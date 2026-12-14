//! Path hygiene, the base and the slug (spec p1/10 → Matching; pipeline steps 5 and 6).
//!
//! The request target must be origin-form, and its path must pass path hygiene (Matching 6): no
//! percent-encoded unreserved or control character, no raw dot segment, no empty segment (a
//! single trailing `/` is not one), no `;`, `\`, space, control character, `#`, malformed `%`
//! or byte above `0x7f`. A raw `"` or `\` anywhere in the target, the query included, is refused
//! too, so JSON escaping never makes the assertion's `htu` longer than the target. Every failure
//! answers `400 INVALID_PATH`. Before any of these, a target longer than
//! `edge.request.max-target-bytes` answers `414 URI_TOO_LONG`: the assertion carries the target,
//! and the setting's maximum keeps it under kn-service's 8 KiB cap. Literal segments are then
//! compared byte for byte, so `%2F` stays inside one segment. The target is forwarded as
//! received, byte for byte; only the issuer base's path is removed (Forwarding → Path).

use kn_routes::{Base, CustomHosts, Method};

use crate::bootstrap::{IssuerBase, PublicScheme};
use crate::registry::CompiledTable;
use crate::tenant::is_slug;

/// The segments that never reach an upstream right after a slug (Matching 3a).
pub const RESERVED_AFTER_SLUG: [&str; 2] = ["internal", "actuator"];

/// Why a target was refused with `400 INVALID_PATH` (logged, never sent).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathError {
    /// Absolute-form, authority-form or asterisk-form.
    NotOriginForm,
    /// A path hygiene rule.
    Hygiene(&'static str),
    /// Longer than `edge.request.max-target-bytes` (this many bytes): `414`.
    TooLong(u64),
}

impl PathError {
    /// The reason logged with `request.refused`.
    pub fn reason(self) -> &'static str {
        match self {
            PathError::NotOriginForm => "not origin-form",
            PathError::Hygiene(reason) => reason,
            PathError::TooLong(_) => "target too long",
        }
    }
}

/// A request target that passed path hygiene.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestPath {
    target: Vec<u8>,
    path_end: usize,
    segments: Vec<String>,
}

impl RequestPath {
    /// The raw target, as received.
    pub fn target(&self) -> &[u8] {
        &self.target
    }

    /// The raw path (ASCII), without the query.
    pub fn path(&self) -> &str {
        std::str::from_utf8(&self.target[..self.path_end]).unwrap_or("/")
    }

    /// The raw query with its `?`, or an empty slice.
    pub fn query(&self) -> &[u8] {
        &self.target[self.path_end..]
    }

    /// The raw segments; a trailing `/` adds one empty last segment, `/` alone has none.
    pub fn segments(&self) -> &[String] {
        &self.segments
    }
}

fn is_unreserved(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~')
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Step 5: the target's length (`max_bytes`, `edge.request.max-target-bytes`), then
/// [`parse_target`].
pub fn check_target(target: &[u8], max_bytes: u64) -> Result<RequestPath, PathError> {
    if u64::try_from(target.len()).unwrap_or(u64::MAX) > max_bytes {
        return Err(PathError::TooLong(max_bytes));
    }
    parse_target(target)
}

/// Checks the target's form and path hygiene (step 5).
pub fn parse_target(target: &[u8]) -> Result<RequestPath, PathError> {
    if target.first() != Some(&b'/') {
        return Err(PathError::NotOriginForm);
    }
    if target.contains(&b'#') {
        return Err(PathError::Hygiene("fragment"));
    }
    // JSON escapes `"` and `\\` in the assertion's `htu`: refused anywhere, the query included.
    if target.contains(&b'"') {
        return Err(PathError::Hygiene("quote"));
    }
    if target.contains(&b'\\') {
        return Err(PathError::Hygiene("backslash"));
    }
    let path_end = target.iter().position(|b| *b == b'?').unwrap_or(target.len());
    let path = &target[..path_end];
    let mut i = 0;
    while i < path.len() {
        match path[i] {
            b'%' => {
                let value = match (
                    path.get(i + 1).copied().and_then(hex),
                    path.get(i + 2).copied().and_then(hex),
                ) {
                    (Some(high), Some(low)) => high * 16 + low,
                    _ => return Err(PathError::Hygiene("malformed percent-encoding")),
                };
                if is_unreserved(value) {
                    return Err(PathError::Hygiene("percent-encoded unreserved character"));
                }
                if value < 0x20 || value == 0x7f {
                    return Err(PathError::Hygiene("percent-encoded control character"));
                }
                i += 3;
                continue;
            }
            0x00..=0x20 | 0x7f => return Err(PathError::Hygiene("control character or space")),
            b'\\' => return Err(PathError::Hygiene("backslash")),
            b';' => return Err(PathError::Hygiene("semicolon")),
            0x80..=0xff => return Err(PathError::Hygiene("byte outside ASCII")),
            _ => {}
        }
        i += 1;
    }
    // Every byte is now visible ASCII.
    let text = std::str::from_utf8(path).map_err(|_| PathError::Hygiene("byte outside ASCII"))?;
    let body = &text[1..];
    let mut segments = Vec::new();
    if !body.is_empty() {
        let parts: Vec<&str> = body.split('/').collect();
        let last = parts.len() - 1;
        for (index, part) in parts.iter().enumerate() {
            if part.is_empty() && index != last {
                return Err(PathError::Hygiene("empty segment"));
            }
            if *part == "." || *part == ".." {
                return Err(PathError::Hygiene("dot segment"));
            }
            segments.push((*part).to_owned());
        }
    }
    Ok(RequestPath {
        target: target.to_vec(),
        path_end,
        segments,
    })
}

/// `Host` as compared with the issuer's host (Matching 1): lowercased, without a trailing dot
/// and without the public scheme's default port. `None` for an empty or unusable value.
pub fn normalize_host(value: &str, scheme: PublicScheme) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    if value.is_empty() {
        return None;
    }
    let (host, port) = if value.starts_with('[') {
        let end = value.find(']')?;
        let after = &value[end + 1..];
        let port = match after {
            "" => None,
            _ => Some(after.strip_prefix(':')?),
        };
        (&value[..=end], port)
    } else {
        match value.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (value.as_str(), None),
        }
    };
    let host = host.trim_end_matches('.');
    if host.is_empty() {
        return None;
    }
    match port {
        None | Some("") => Some(host.to_owned()),
        Some(port) => {
            let number: u16 = port.parse().ok()?;
            if number == scheme.default_port() {
                Some(host.to_owned())
            } else {
                Some(format!("{host}:{number}"))
            }
        }
    }
}

/// Which routes may match after step 6.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Tenantless routes of `base`; `with_root` adds the tenantless `root` routes (the issuer's
    /// own host, Matching 1).
    Tenantless {
        /// The base.
        base: Base,
        /// Also the tenantless `root` routes.
        with_root: bool,
    },
    /// Tenant routes of `base`, for the tenant with `slug`.
    Tenant {
        /// The base.
        base: Base,
        /// The slug (shaped, not yet resolved).
        slug: String,
    },
    /// No route can match (Matching 4): `404 NOT_FOUND`.
    NotFound,
}

/// Where a request goes before route matching.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    /// The routes that may match.
    pub scope: Scope,
    /// The segments after the base and the slug.
    pub rest: Vec<String>,
    /// `meta.path`: the path after the base and the slug.
    pub meta_path: String,
    /// The target the upstream receives (and the assertion's `htu`).
    pub forwarded_target: Vec<u8>,
    /// On a custom host, the one `customHosts` group that may match (kn-dev spec p9/10 R21).
    pub custom: Option<CustomHosts>,
}

fn joined(rest: &[&str]) -> String {
    format!("/{}", rest.join("/"))
}

fn owned(rest: &[&str]) -> Vec<String> {
    rest.iter().map(|s| (*s).to_owned()).collect()
}

/// Picks the base and the slug (step 6, Matching 1–4). `host` is the normalized `Host`.
pub fn locate(
    table: &CompiledTable,
    issuer: &IssuerBase,
    host: Option<&str>,
    method: Method,
    path: &RequestPath,
) -> Location {
    let segments: Vec<&str> = path.segments().iter().map(String::as_str).collect();
    let issuer_segments = issuer.path_segments();
    let own_origin = issuer_segments.is_empty();
    let on_issuer_host = own_origin && host == Some(issuer.normalized_host().as_str());

    // 1a. RFC 8414's path-inserted metadata URL.
    if matches!(method, Method::Get | Method::Head) && (!own_origin || on_issuer_host) {
        let n = issuer_segments.len();
        if segments.len() == n + 3
            && segments[0] == ".well-known"
            && segments[1] == "oauth-authorization-server"
            && segments[2..2 + n] == issuer_segments[..]
            && is_slug(segments[n + 2])
        {
            let slug = segments[n + 2];
            let mut forwarded = format!("/{slug}/.well-known/oauth-authorization-server").into_bytes();
            forwarded.extend_from_slice(path.query());
            let rest = [".well-known", "oauth-authorization-server"];
            return Location {
                scope: Scope::Tenant {
                    base: Base::Issuer,
                    slug: slug.to_owned(),
                },
                rest: owned(&rest),
                meta_path: joined(&rest),
                forwarded_target: forwarded,
                custom: None,
            };
        }
    }

    // 1. The base.
    let (base, consumed, with_root) = if own_origin {
        if on_issuer_host {
            (Base::Issuer, 0, true)
        } else {
            (Base::Root, 0, false)
        }
    } else if segments.len() >= issuer_segments.len() && segments[..issuer_segments.len()] == issuer_segments[..] {
        (Base::Issuer, issuer_segments.len(), false)
    } else {
        (Base::Root, 0, false)
    };
    let forwarded_target = if consumed > 0 {
        let mut target = path.target()[issuer.path().len()..].to_vec();
        if target.first() != Some(&b'/') {
            target.insert(0, b'/');
        }
        target
    } else {
        path.target().to_vec()
    };
    let rest = &segments[consumed..];

    // 2. Tenantless routes first.
    if rest.is_empty() || table.is_tenantless_literal(base, with_root, rest[0]) {
        return Location {
            scope: Scope::Tenantless { base, with_root },
            rest: owned(rest),
            meta_path: joined(rest),
            forwarded_target,
            custom: None,
        };
    }
    // 3. The tenant.
    if is_slug(rest[0]) {
        let after = &rest[1..];
        return Location {
            scope: Scope::Tenant {
                base,
                slug: rest[0].to_owned(),
            },
            rest: owned(after),
            meta_path: joined(after),
            forwarded_target,
            custom: None,
        };
    }
    // 4. Otherwise.
    Location {
        scope: Scope::NotFound,
        rest: owned(rest),
        meta_path: joined(rest),
        forwarded_target,
        custom: None,
    }
}

/// Matching on a custom host held by the tenant `slug` (kn-dev spec p9/10 R21; it replaces
/// Matching 1–3): no base selection and no step 1a.
///
/// 1. A first segment equal to the holder's slug is removed (the explicit slug, C19), and the rest
///    is matched among the `tenant` routes; the target is forwarded as it is.
/// 2. Otherwise a first segment that is a `shared` route's first literal matches the `shared`
///    routes only, forwarded as they are; one that is a `refresh` route's matches the `refresh`
///    routes only, forwarded as the issuer base's path, then `/{slug}`, then the request's target.
/// 3. Otherwise the path is matched among the `tenant` routes as if `/{slug}` preceded it, and the
///    target is forwarded as `/{slug}` followed by the request's target.
///
/// No match is the caller's `404 NOT_FOUND`; a `none` route is never a candidate.
pub fn locate_custom(table: &CompiledTable, issuer: &IssuerBase, slug: &str, path: &RequestPath) -> Location {
    let segments: Vec<&str> = path.segments().iter().map(String::as_str).collect();
    let tenant = |rest: &[&str], forwarded_target: Vec<u8>| Location {
        scope: Scope::Tenant {
            base: Base::Root,
            slug: slug.to_owned(),
        },
        rest: owned(rest),
        meta_path: joined(rest),
        forwarded_target,
        custom: Some(CustomHosts::Tenant),
    };
    let with_slug = |prefix: &str| {
        let mut target = format!("{prefix}/{slug}").into_bytes();
        target.extend_from_slice(path.target());
        target
    };
    match segments.first() {
        Some(first) if *first == slug => tenant(&segments[1..], path.target().to_vec()),
        Some(first) if table.is_custom_literal(CustomHosts::Shared, first) => Location {
            scope: Scope::Tenantless {
                base: Base::Root,
                with_root: false,
            },
            rest: owned(&segments),
            meta_path: joined(&segments),
            forwarded_target: path.target().to_vec(),
            custom: Some(CustomHosts::Shared),
        },
        Some(first) if table.is_custom_literal(CustomHosts::Refresh, first) => Location {
            scope: Scope::Tenant {
                base: Base::Issuer,
                slug: slug.to_owned(),
            },
            rest: owned(&segments),
            meta_path: joined(&segments),
            forwarded_target: with_slug(issuer.path()),
            custom: Some(CustomHosts::Refresh),
        },
        _ => tenant(&segments, with_slug("")),
    }
}

/// `true` when the first segment after a slug is `internal` or `actuator` (Matching 3a).
pub fn is_reserved_after_slug(rest: &[String]) -> bool {
    rest.first().is_some_and(|s| RESERVED_AFTER_SLUG.contains(&s.as_str()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use http::StatusCode;

    use super::*;
    use crate::pipeline::{Decision, Phase};
    use crate::testing;

    fn invalid(target: &str) -> bool {
        parse_target(target.as_bytes()).is_err()
    }

    #[test]
    fn encoded_unreserved_is_400() {
        for target in [
            "/acme/%61pi/users",
            "/acme/api/%2e%2e/admin",
            "/%2E",
            "/acme/%7e",
            "/acme/a%5fb",
            "/acme/%30",
        ] {
            assert!(invalid(target), "{target}");
        }
        // Reserved characters may be encoded.
        assert!(!invalid("/acme/api/a%20b%2Fc%3F"));
    }

    #[test]
    fn empty_segment_is_400() {
        assert!(invalid("/acme//api"));
        assert!(invalid("//acme"));
        assert!(invalid("/acme/api//"));
        // One trailing slash is not an empty segment.
        let path = parse_target(b"/acme/api/").unwrap();
        assert_eq!(path.segments(), ["acme", "api", ""]);
        assert!(parse_target(b"/").unwrap().segments().is_empty());
    }

    #[test]
    fn semicolon_is_400() {
        assert!(invalid("/acme/api;jsessionid=1/users"));
        assert!(invalid("/acme/api/users;"));
    }

    #[test]
    fn backslash_and_control_characters_are_400() {
        for target in [
            "/acme\\api",
            "/acme/%00",
            "/acme/%1f",
            "/acme/%7F",
            "/acme/a b",
            "/acme/a\tb",
            "/acme/a\u{7f}",
            "/acme/%zz",
            "/acme/%4",
            "/acme/./api",
            "/acme/../api",
            "/acme/a#b",
            "/acmé",
        ] {
            assert!(invalid(target), "{target:?}");
        }
    }

    #[tokio::test]
    async fn target_over_the_limit_is_414() {
        let at = |n: usize| format!("/acme/api/users?q={}", "a".repeat(n - "/acme/api/users?q=".len()));
        assert!(check_target(at(4096).as_bytes(), 4096).is_ok());
        assert_eq!(
            check_target(at(4097).as_bytes(), 4096).unwrap_err(),
            PathError::TooLong(4096)
        );
        // The length comes first: a long target that also fails hygiene is 414.
        assert_eq!(
            check_target(format!("{}\"", at(4096)).as_bytes(), 4096).unwrap_err(),
            PathError::TooLong(4096)
        );
        // Through the pipeline, with the default (4096) and a lower platform value.
        let builder = testing::EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let decide = |edge: crate::Edge, target: String| {
            let head = testing::authorized(&builder, "GET", &target, &[]);
            async move { edge.decide(&head, Phase::Ready).await }
        };
        assert!(matches!(decide(edge.clone(), at(4096)).await, Decision::Forward(_)));
        let Decision::Reply(reply) = decide(edge.clone(), at(4097)).await else {
            panic!("forwarded");
        };
        assert_eq!(reply.status, StatusCode::URI_TOO_LONG);
        let body: serde_json::Value = serde_json::from_slice(&reply.body).unwrap();
        assert_eq!(body["errors"][0]["code"], "URI_TOO_LONG");
        assert_eq!(body["errors"][0]["title"], "URI Too Long");
        assert_eq!(
            body["errors"][0]["detail"],
            "The request target is longer than 4096 bytes"
        );
        builder
            .layers
            .set_platform_value(crate::settings::MAX_TARGET_BYTES, serde_json::json!(1024));
        let edge = builder.build_loaded().await;
        assert!(matches!(decide(edge.clone(), at(1024)).await, Decision::Forward(_)));
        let Decision::Reply(reply) = decide(edge, at(1025)).await else {
            panic!("forwarded");
        };
        assert_eq!(reply.status, StatusCode::URI_TOO_LONG);
    }

    #[tokio::test]
    async fn quote_and_backslash_are_400() {
        for target in [
            "/acme/api/a\"b",
            "/acme/api/users?q=\"x\"",
            "/acme/api/users?q=a\\b",
            "/acme/api/users?\\",
        ] {
            assert!(
                matches!(parse_target(target.as_bytes()), Err(PathError::Hygiene(_))),
                "{target}"
            );
        }
        // The encoded forms are fine: the query is forwarded as sent.
        assert!(!invalid("/acme/api/users?q=%22x%22&r=a%5Cb"));
        let builder = testing::EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let head = testing::authorized(&builder, "GET", "/acme/api/users?q=\"x\"", &[]);
        let Decision::Reply(reply) = edge.decide(&head, Phase::Ready).await else {
            panic!("forwarded");
        };
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        let body: serde_json::Value = serde_json::from_slice(&reply.body).unwrap();
        assert_eq!(body["errors"][0]["code"], "INVALID_PATH");
    }

    #[test]
    fn absolute_form_is_400() {
        for target in ["http://evil.example.test/acme/api", "auth.example.test:443", "*", ""] {
            assert_eq!(
                parse_target(target.as_bytes()).unwrap_err(),
                PathError::NotOriginForm,
                "{target}"
            );
        }
    }

    #[test]
    fn host_is_normalized() {
        let https = PublicScheme::Https;
        assert_eq!(normalize_host("Auth.Example.Test", https).unwrap(), "auth.example.test");
        assert_eq!(
            normalize_host("auth.example.test.", https).unwrap(),
            "auth.example.test"
        );
        assert_eq!(
            normalize_host("auth.example.test:443", https).unwrap(),
            "auth.example.test"
        );
        assert_eq!(
            normalize_host("AUTH.example.test.:443", https).unwrap(),
            "auth.example.test"
        );
        assert_eq!(
            normalize_host("auth.example.test:8443", https).unwrap(),
            "auth.example.test:8443"
        );
        assert_eq!(normalize_host("localhost:80", PublicScheme::Http).unwrap(), "localhost");
        assert_eq!(normalize_host("[::1]:8080", PublicScheme::Http).unwrap(), "[::1]:8080");
        assert_eq!(normalize_host("[::1]", PublicScheme::Http).unwrap(), "[::1]");
        assert!(normalize_host("", https).is_none());
        assert!(normalize_host("host:notaport", https).is_none());
    }

    #[test]
    fn encoded_slash_is_one_segment() {
        let path = parse_target(b"/acme/api%2Fadmin/x").unwrap();
        assert_eq!(path.segments(), ["acme", "api%2Fadmin", "x"]);
    }

    #[tokio::test]
    async fn raw_target_is_forwarded_unchanged() {
        let builder = testing::EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let target = "/acme/api/users/a%2Fb%20c?filter[name]=x%20y&sort=-id";
        let decision = edge
            .decide(&testing::authorized(&builder, "GET", target, &[]), Phase::Ready)
            .await;
        let Decision::Forward(plan) = decision else {
            panic!("not forwarded: {decision:?}");
        };
        assert_eq!(plan.target, target.as_bytes());
        // Issuer base with a path: only that path is removed.
        let builder = testing::EdgeBuilder::new().issuer("https://app.example.test/auth");
        let edge = builder.build_loaded().await;
        let decision = edge
            .decide(
                &testing::head("GET", "/auth/acme/authorize?client_id=spa&state=a%2Fb", &[]),
                Phase::Ready,
            )
            .await;
        let Decision::Forward(plan) = decision else {
            panic!("not forwarded: {decision:?}");
        };
        assert_eq!(plan.route_id, "identity.tenant");
        assert_eq!(plan.target, b"/acme/authorize?client_id=spa&state=a%2Fb");
    }

    async fn status(edge: &crate::Edge, method: &str, target: &str, headers: &[(&str, &str)]) -> StatusCode {
        match edge.decide(&testing::head(method, target, headers), Phase::Ready).await {
            Decision::Reply(reply) => reply.status,
            Decision::Forward(_) => StatusCode::OK,
            Decision::Health => StatusCode::NO_CONTENT,
        }
    }

    #[tokio::test]
    async fn api_is_a_tenantless_segment() {
        let builder = testing::EdgeBuilder::new();
        // Even a tenant whose slug is `api` is never reached through `/api/…`.
        builder.core.add_tenant("api", "ACTIVE");
        let edge = builder.build_loaded().await;
        let decision = edge
            .decide(&testing::head("GET", "/api/users", &[]), Phase::Ready)
            .await;
        let Decision::Reply(reply) = decision else {
            panic!("forwarded");
        };
        assert_eq!(reply.status, StatusCode::NOT_FOUND);
        let body: serde_json::Value = serde_json::from_slice(&reply.body).unwrap();
        assert_eq!(body["errors"][0]["code"], "NOT_FOUND");
        assert_eq!(body["errors"][0]["meta"]["path"], "/api/users");
    }

    #[tokio::test]
    async fn internal_after_slug_is_404_on_the_issuer_base() {
        for issuer in ["https://auth.example.test", "https://app.example.test/auth"] {
            let edge = testing::EdgeBuilder::new().issuer(issuer).build_loaded().await;
            let (prefix, host) = if issuer.ends_with("/auth") {
                ("/auth", "app.example.test")
            } else {
                ("", "auth.example.test")
            };
            for segment in ["internal", "actuator"] {
                for path in [
                    format!("{prefix}/acme/{segment}/jwks"),
                    format!("{prefix}/acme/{segment}"),
                ] {
                    assert_eq!(
                        status(&edge, "GET", &path, &[("host", host)]).await,
                        StatusCode::NOT_FOUND,
                        "{issuer} {path}"
                    );
                }
            }
            // The same request on the root base is 404 too (core's routes have no such path).
            assert_eq!(
                status(&edge, "GET", "/acme/internal/tenants", &[]).await,
                StatusCode::NOT_FOUND
            );
            // Identity's other paths still reach it.
            assert_eq!(
                status(&edge, "GET", &format!("{prefix}/acme/authorize"), &[("host", host)]).await,
                StatusCode::OK
            );
        }
    }

    #[tokio::test]
    async fn rfc8414_path_inserted_metadata_reaches_identity() {
        // Issuer base with a path: on any host.
        let edge = testing::EdgeBuilder::new()
            .issuer("https://app.example.test/auth")
            .build_loaded()
            .await;
        let decision = edge
            .decide(
                &testing::head("GET", "/.well-known/oauth-authorization-server/auth/acme", &[]),
                Phase::Ready,
            )
            .await;
        let Decision::Forward(plan) = decision else {
            panic!("not forwarded: {decision:?}");
        };
        assert_eq!(plan.route_id, "identity.tenant");
        assert_eq!(plan.target, b"/acme/.well-known/oauth-authorization-server");
        // Issuer with its own origin: only on the issuer's host.
        let edge = testing::EdgeBuilder::new().build_loaded().await;
        let on_host = testing::head(
            "HEAD",
            "/.well-known/oauth-authorization-server/acme",
            &[("host", "auth.example.test")],
        );
        let Decision::Forward(plan) = edge.decide(&on_host, Phase::Ready).await else {
            panic!("not forwarded");
        };
        assert_eq!(plan.target, b"/acme/.well-known/oauth-authorization-server");
        assert_eq!(
            status(&edge, "GET", "/.well-known/oauth-authorization-server/acme", &[]).await,
            StatusCode::NOT_FOUND
        );
        // An unknown tenant is TENANT_NOT_FOUND, like any slug.
        assert_eq!(
            status(
                &edge,
                "GET",
                "/.well-known/oauth-authorization-server/nobody",
                &[("host", "auth.example.test")]
            )
            .await,
            StatusCode::NOT_FOUND
        );
        // POST is not rewritten.
        assert_eq!(
            status(
                &edge,
                "POST",
                "/.well-known/oauth-authorization-server/acme",
                &[("host", "auth.example.test")]
            )
            .await,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn other_well_known_paths_are_404() {
        let edge = testing::EdgeBuilder::new()
            .issuer("https://app.example.test/auth")
            .build_loaded()
            .await;
        for path in [
            "/.well-known/openid-configuration",
            "/.well-known/oauth-authorization-server",
            "/.well-known/oauth-authorization-server/acme",
            "/.well-known/oauth-authorization-server/auth/acme/extra",
            "/.well-known/oauth-authorization-server/auth/Acme",
            "/auth/.well-known/openid-configuration",
        ] {
            assert_eq!(status(&edge, "GET", path, &[]).await, StatusCode::NOT_FOUND, "{path}");
        }
    }

    // Module routes (kn-dev spec p4/06 C9): step 7 under the `module-routes` handler.

    async fn module_edge(builder: &testing::EdgeBuilder) -> crate::Edge {
        builder
            .core
            .set_module_routes(builder.tenant, Some(testing::module_routes()));
        builder.build_loaded().await
    }

    fn forwarded(decision: Decision) -> crate::pipeline::ForwardPlan {
        match decision {
            Decision::Forward(plan) => *plan,
            other => panic!("not forwarded: {other:?}"),
        }
    }

    #[tokio::test]
    async fn module_routes_handler_matches_the_tenant_set() {
        let builder = testing::EdgeBuilder::new();
        let edge = module_edge(&builder).await;
        let plan = forwarded(
            edge.decide(
                &testing::authorized(&builder, "GET", "/acme/modules/acc-x/plans?page=2", &[]),
                Phase::Ready,
            )
            .await,
        );
        // The derived route is the route for every later step: core is the upstream, under the
        // `module` profile, the declared body cap and the one metrics label.
        assert_eq!(plan.service, kn_routes::Service::Core);
        assert_eq!(plan.target, b"/acme/modules/acc-x/plans?page=2");
        assert_eq!(plan.response.profile, "module");
        assert_eq!(plan.max_body_bytes, 262_144);
        assert_eq!(plan.route_id, crate::metrics::MODULE_ROUTE_LABEL);
        assert_eq!(plan.timeouts.read, std::time::Duration::from_millis(35_000));
        assert!(plan.remove.contains(&http::header::AUTHORIZATION));
        // A tenant without the install matches nothing.
        let beta = builder.core.add_tenant("beta", "ACTIVE");
        let user = builder.core.add_principal(beta, "ACTIVE", &["API_ACCESS"]);
        let edge = builder.build_loaded().await;
        let token = builder.token_with(|claims| {
            claims["iss"] = serde_json::json!("https://auth.example.test/beta");
            claims["aud"] = serde_json::json!("https://auth.example.test/beta/api");
            claims["tenant_id"] = serde_json::json!(beta.to_string());
            claims["sub"] = serde_json::json!(user.to_string());
        });
        let bearer = format!("Bearer {token}");
        assert_eq!(
            status(&edge, "GET", "/beta/modules/acc-x/plans", &[("authorization", &bearer)]).await,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn a_path_or_method_miss_is_404() {
        let builder = testing::EdgeBuilder::new();
        let edge = module_edge(&builder).await;
        let bearer = format!("Bearer {}", builder.token());
        for (method, target) in [
            ("GET", "/acme/modules/acc-x/nope"),
            ("GET", "/acme/modules/other/plans"),
            ("GET", "/acme/modules"),
            ("GET", "/acme/modules/acc-x"),
            // A method miss: no `405` and no `Allow` under the module prefix (R2).
            ("POST", "/acme/modules/acc-x/plans"),
            ("DELETE", "/acme/modules/acc-x/webhooks/stripe"),
        ] {
            let decision = edge
                .decide(
                    &testing::head(method, target, &[("authorization", &bearer)]),
                    Phase::Ready,
                )
                .await;
            let Decision::Reply(reply) = decision else {
                panic!("{method} {target} forwarded");
            };
            assert_eq!(reply.status, StatusCode::NOT_FOUND, "{method} {target}");
            assert!(reply.headers.get(http::header::ALLOW).is_none(), "{method} {target}");
        }
    }

    #[tokio::test]
    async fn an_anonymous_request_is_401_unless_a_public_route_matches() {
        let builder = testing::EdgeBuilder::new();
        let edge = module_edge(&builder).await;
        for (method, target) in [
            ("GET", "/acme/modules/acc-x/plans"),
            ("GET", "/acme/modules/acc-x/nope"),
            ("GET", "/acme/modules/other/x"),
            // The public route's path with another method tells an anonymous caller nothing.
            ("GET", "/acme/modules/acc-x/webhooks/stripe"),
        ] {
            assert_eq!(
                status(&edge, method, target, &[]).await,
                StatusCode::UNAUTHORIZED,
                "{method} {target}"
            );
        }
        let plan = forwarded(
            edge.decide(
                &testing::head("POST", "/acme/modules/acc-x/webhooks/stripe", &[]),
                Phase::Ready,
            )
            .await,
        );
        assert_eq!(plan.service, kn_routes::Service::Core);
        // No anonymous request reads a principal or drives a call to core.
        assert_eq!(builder.core.principal_calls(), 0);
        assert_eq!(builder.core.authz_head_calls(), 0);
    }

    #[tokio::test]
    async fn a_preflight_under_the_module_prefix_is_answered_before_the_match() {
        let builder = testing::EdgeBuilder::new();
        builder.layers.set_platform_value(
            crate::settings::CORS_ORIGINS,
            serde_json::json!(["https://*.example.test"]),
        );
        let edge = module_edge(&builder).await;
        let preflight = [
            ("origin", "https://spa.example.test"),
            ("access-control-request-method", "POST"),
            ("access-control-request-headers", "authorization, content-type"),
        ];
        // A path a route has and one no route has answer alike: the answer comes from the CORS
        // settings, so it reveals no install.
        for target in ["/acme/modules/acc-x/checkout-sessions", "/acme/modules/none/at/all"] {
            let decision = edge
                .decide(&testing::head("OPTIONS", target, &preflight), Phase::Ready)
                .await;
            let Decision::Reply(reply) = decision else {
                panic!("{target} forwarded");
            };
            assert_eq!(reply.status, StatusCode::NO_CONTENT, "{target}");
            assert_eq!(
                reply.headers["access-control-allow-origin"], "https://spa.example.test",
                "{target}"
            );
        }
        // An origin the settings do not allow is refused, with or without a route.
        let refused = [
            ("origin", "https://evil.example.org"),
            ("access-control-request-method", "POST"),
        ];
        assert_eq!(
            status(&edge, "OPTIONS", "/acme/modules/acc-x/plans", &refused).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(builder.core.principal_calls(), 0);
    }

    #[tokio::test]
    async fn a_miss_refreshes_once_only_after_the_credential_verifies() {
        let builder = testing::EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        // An install commits on another replica: core's head moves, and this edge has not yet
        // seen the config event.
        builder
            .core
            .set_module_routes(builder.tenant, Some(testing::module_routes()));
        let head = builder.core.bump_tenant_policy(builder.tenant);
        builder.core.set_authz_head(builder.tenant, head);
        let loads = builder.core.tenant_policy_calls();
        // No credential, and a credential that does not verify: `401`, and nothing asks core.
        assert_eq!(
            status(&edge, "GET", "/acme/modules/acc-x/plans", &[]).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            status(
                &edge,
                "GET",
                "/acme/modules/acc-x/plans",
                &[("authorization", "Bearer not-even-a-jwt")]
            )
            .await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(builder.core.authz_head_calls(), 0);
        assert_eq!(builder.core.tenant_policy_calls(), loads);
        // A verified caller's miss asks the head once, refreshes and is matched on the new set.
        let plan = forwarded(
            edge.decide(
                &testing::authorized(&builder, "GET", "/acme/modules/acc-x/plans", &[]),
                Phase::Ready,
            )
            .await,
        );
        assert_eq!(plan.response.profile, "module");
        assert_eq!(builder.core.authz_head_calls(), 1);
        assert_eq!(builder.core.tenant_policy_calls(), loads + 1);
        // At the head, a miss is a `404` after one head call and no reload.
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        let bearer = format!("Bearer {}", builder.token());
        assert_eq!(
            status(&edge, "GET", "/acme/modules/acc-x/nope", &[("authorization", &bearer)]).await,
            StatusCode::NOT_FOUND
        );
        assert_eq!(builder.core.authz_head_calls(), 2);
        assert_eq!(builder.core.tenant_policy_calls(), loads + 1);
    }

    /// kn-dev spec p4/16 C13: there is no `isolated-ui` base and no isolated host. The old
    /// isolated `Host` is answered as any other host, and `/{slug}/module-ui` is an ordinary tenant
    /// path (the shell's catch-all), not an early `404`.
    #[tokio::test]
    async fn no_isolated_base() {
        assert!(serde_json::from_value::<Base>(serde_json::json!("isolated-ui")).is_err());
        let edge = testing::EdgeBuilder::new().build_loaded().await;
        for host in [None, Some("modules.example.test"), Some("module-ui.localhost")] {
            let headers: Vec<(&str, &str)> = host.map(|h| ("host", h)).into_iter().collect();
            for path in ["/acme/dashboard", "/acme/module-ui", "/acme/module-ui/acc-x/index.html"] {
                let plan = forwarded(edge.decide(&testing::head("GET", path, &headers), Phase::Ready).await);
                assert_eq!(plan.route_id, "shell.pages", "{host:?} {path}");
                assert_eq!(plan.response.profile, "shell");
            }
            // A write is the shell catch-all's 405, not the isolated host's.
            assert_eq!(
                status(&edge, "POST", "/acme/dashboard", &headers).await,
                StatusCode::METHOD_NOT_ALLOWED
            );
        }
    }

    #[tokio::test]
    async fn upstream_allow_origin_passes_only_on_cors_upstream_routes() {
        let builder = testing::EdgeBuilder::new();
        let edge = builder.build_loaded().await;
        let upstream = || {
            let mut headers = http::HeaderMap::new();
            headers.insert("access-control-allow-origin", http::HeaderValue::from_static("*"));
            headers.insert("etag", http::HeaderValue::from_static("\"1\""));
            headers
        };
        // kn-identity's `cors: upstream` route keeps its own.
        let plan = forwarded(
            edge.decide(
                &testing::head("GET", "/acme/authorize", &[("host", "auth.example.test")]),
                Phase::Ready,
            )
            .await,
        );
        assert_eq!(plan.route_id, "identity.tenant");
        let mut answer = upstream();
        plan.response.apply(&mut answer);
        assert_eq!(answer["access-control-allow-origin"], "*");
        // A route whose CORS is the edge's drops it: the shell's pages and core's API.
        for plan in [
            forwarded(
                edge.decide(&testing::head("GET", "/acme/dashboard", &[]), Phase::Ready)
                    .await,
            ),
            forwarded(
                edge.decide(
                    &testing::authorized(&builder, "GET", "/acme/api/users", &[]),
                    Phase::Ready,
                )
                .await,
            ),
        ] {
            let mut answer = upstream();
            plan.response.apply(&mut answer);
            assert!(answer.get("access-control-allow-origin").is_none(), "{}", plan.route_id);
            assert_eq!(answer["etag"], "\"1\"");
        }
        // The edge's own CORS still answers an allowed origin on such a route.
        builder.layers.set_platform_value(
            crate::settings::CORS_ORIGINS,
            serde_json::json!(["https://spa.example.test"]),
        );
        let edge = builder.build_loaded().await;
        let plan = forwarded(
            edge.decide(
                &testing::authorized(
                    &builder,
                    "GET",
                    "/acme/api/users",
                    &[("origin", "https://spa.example.test")],
                ),
                Phase::Ready,
            )
            .await,
        );
        let mut answer = upstream();
        plan.response.apply(&mut answer);
        assert_eq!(answer["access-control-allow-origin"], "https://spa.example.test");
        assert_eq!(answer.get_all("access-control-allow-origin").iter().count(), 1);
    }

    // The protected-resource metadata (kn-dev spec p8/07 C3).

    const PRM: &str = "/.well-known/oauth-protected-resource/acme/modules/kn-mcp";

    fn reply(decision: Decision) -> crate::pipeline::Reply {
        match decision {
            Decision::Reply(reply) => reply,
            other => panic!("not a reply: {other:?}"),
        }
    }

    async fn prm(edge: &crate::Edge, path: &str, headers: &[(&str, &str)]) -> crate::pipeline::Reply {
        reply(edge.decide(&testing::head("GET", path, headers), Phase::Ready).await)
    }

    /// The document of `kn-mcp`'s route in `acme`: `resource` the C2 URI, the tenant issuer, the
    /// header method, nothing else; JSON, cached five minutes, under the module profile's other
    /// headers, with any origin allowed and no credentials.
    #[tokio::test]
    async fn protected_resource_metadata_from_the_document() {
        let builder = testing::EdgeBuilder::new();
        let edge = testing::resource_edge(&builder).await;
        let answer = prm(&edge, PRM, &[]).await;
        assert_eq!(answer.status, StatusCode::OK);
        let body: serde_json::Value = serde_json::from_slice(&answer.body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "resource": testing::MCP_RESOURCE,
                "authorization_servers": ["https://auth.example.test/acme"],
                "bearer_methods_supported": ["header"],
            })
        );
        assert!(body.get("scopes_supported").is_none() && body.get("resource_name").is_none());
        let header = |name: &str| answer.headers.get(name).map(|v| v.to_str().unwrap().to_owned());
        assert_eq!(header("content-type").as_deref(), Some("application/json"));
        assert_eq!(header("cache-control").as_deref(), Some("public, max-age=300"));
        assert_eq!(header("pragma"), None);
        assert_eq!(header("x-content-type-options").as_deref(), Some("nosniff"));
        assert_eq!(header("access-control-allow-origin").as_deref(), Some("*"));
        assert_eq!(header("access-control-allow-credentials"), None);
        assert_eq!(answer.stamp.route.as_deref(), Some("edge.oauth-protected-resource"));
        // The root base only: `GET` is the one method.
        let post = reply(edge.decide(&testing::head("POST", PRM, &[]), Phase::Ready).await);
        assert_eq!(post.status, StatusCode::METHOD_NOT_ALLOWED);
    }

    /// An unknown module, an unflagged route (an acting one included), another slug, an unknown
    /// slug, the origin root and a blank public base are `404`; so is a disabled install, whose
    /// routes leave the document.
    #[tokio::test]
    async fn unflagged_and_disabled_are_404() {
        let builder = testing::EdgeBuilder::new();
        let beta = builder.core.add_tenant("beta", "ACTIVE");
        builder
            .core
            .set_module_routes(beta, Some(testing::acting_module_routes()));
        let edge = testing::resource_edge(&builder).await;
        for path in [
            "/.well-known/oauth-protected-resource/acme/modules/kn-other",
            "/.well-known/oauth-protected-resource/acme/modules/acc-x/act",
            "/.well-known/oauth-protected-resource/acme/modules/acc-x/plans",
            "/.well-known/oauth-protected-resource/acme/modules/kn-mcp/extra",
            "/.well-known/oauth-protected-resource/beta/modules/kn-mcp",
            "/.well-known/oauth-protected-resource/zeta/modules/kn-mcp",
            "/.well-known/oauth-protected-resource/acme",
            "/.well-known/oauth-protected-resource/",
            "/.well-known/oauth-protected-resource",
            "/.well-known/oauth-protected-resource/ACME/modules/kn-mcp",
        ] {
            let answer = prm(&edge, path, &[]).await;
            assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
            assert_eq!(
                answer
                    .headers
                    .get("access-control-allow-origin")
                    .map(|v| v.to_str().unwrap()),
                Some("*"),
                "{path}"
            );
        }
        // A disabled install: core's document no longer holds its routes.
        builder
            .core
            .set_module_routes(builder.tenant, Some(testing::acting_module_routes()));
        let disabled = builder.build_loaded().await;
        assert_eq!(prm(&disabled, PRM, &[]).await.status, StatusCode::NOT_FOUND);
        // No public base: no route is a resource here.
        let unset = testing::EdgeBuilder::new();
        unset
            .core
            .set_module_routes(unset.tenant, Some(testing::resource_module_routes()));
        let edge = unset.build_loaded().await;
        assert_eq!(prm(&edge, PRM, &[]).await.status, StatusCode::NOT_FOUND);
    }

    /// The anonymous metadata request answers from the document as held: hits and misses alike
    /// make no call to core (no `authz-head`, no document, no tenant, no principal), and a tenant
    /// whose document is not loaded is `404` without a wait.
    #[tokio::test]
    async fn anonymous_prm_never_calls_authz_head() {
        let builder = testing::EdgeBuilder::new();
        let edge = testing::resource_edge(&builder).await;
        let calls = |b: &testing::EdgeBuilder| {
            (
                b.core.authz_head_calls(),
                b.core.tenant_policy_calls(),
                b.core.tenant_calls(),
                b.core.principal_calls(),
            )
        };
        let before = calls(&builder);
        for path in [
            PRM,
            "/.well-known/oauth-protected-resource/acme/modules/kn-other",
            "/.well-known/oauth-protected-resource/zeta/modules/kn-mcp",
        ] {
            prm(&edge, path, &[]).await;
        }
        assert_eq!(calls(&builder), before);
        // A tenant created after the load: the registry does not hold it, and core is not asked.
        builder.core.add_tenant("gamma", "ACTIVE");
        let answer = prm(&edge, "/.well-known/oauth-protected-resource/gamma/modules/kn-mcp", &[]).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND);
        assert_eq!(calls(&builder), before);
    }

    /// One trailing `/` is removed (kn-dev spec p8/07 C2): the same document.
    #[tokio::test]
    async fn prm_trailing_slash_is_one_document() {
        let builder = testing::EdgeBuilder::new();
        let edge = testing::resource_edge(&builder).await;
        let plain = prm(&edge, PRM, &[]).await;
        let slashed = prm(&edge, &format!("{PRM}/"), &[]).await;
        assert_eq!(slashed.status, StatusCode::OK);
        assert_eq!(plain.body, slashed.body);
        // Two are an empty segment, refused by path hygiene.
        assert_eq!(
            prm(&edge, &format!("{PRM}//"), &[]).await.status,
            StatusCode::BAD_REQUEST
        );
    }

    /// `cors: public`: an origin no pattern allows still gets `Access-Control-Allow-Origin: *`,
    /// and a preflight is `204` before any route method check, never `403`.
    #[tokio::test]
    async fn cors_public_is_never_refused() {
        let builder = testing::EdgeBuilder::new();
        builder.layers.set_platform_value(
            crate::settings::CORS_ORIGINS,
            serde_json::json!(["https://spa.example.test"]),
        );
        let edge = testing::resource_edge(&builder).await;
        for origin in ["https://evil.example.test", "null", "https://spa.example.test"] {
            let answer = prm(&edge, PRM, &[("origin", origin)]).await;
            assert_eq!(answer.status, StatusCode::OK, "{origin}");
            assert_eq!(answer.headers["access-control-allow-origin"], "*", "{origin}");
            assert!(answer.headers.get("access-control-allow-credentials").is_none());
            assert!(answer.headers.get("vary").is_none(), "{origin}");
        }
        let preflight = reply(
            edge.decide(
                &testing::head(
                    "OPTIONS",
                    PRM,
                    &[
                        ("origin", "https://evil.example.test"),
                        ("access-control-request-method", "GET"),
                        ("access-control-request-headers", "mcp-protocol-version"),
                    ],
                ),
                Phase::Ready,
            )
            .await,
        );
        assert_eq!(preflight.status, StatusCode::NO_CONTENT);
        assert_eq!(preflight.headers["access-control-allow-origin"], "*");
        assert_eq!(preflight.headers["access-control-allow-methods"], "GET");
        assert_eq!(
            preflight.headers["access-control-allow-headers"],
            "mcp-protocol-version"
        );
        assert!(preflight.headers.get("access-control-allow-credentials").is_none());
        // An `OPTIONS` that is not a preflight is still `405`; an edge-CORS route still refuses.
        let bare = reply(edge.decide(&testing::head("OPTIONS", PRM, &[]), Phase::Ready).await);
        assert_eq!(bare.status, StatusCode::METHOD_NOT_ALLOWED);
        let api = reply(
            edge.decide(
                &testing::head("GET", "/acme/api/users", &[("origin", "https://evil.example.test")]),
                Phase::Ready,
            )
            .await,
        );
        assert_eq!(api.status, StatusCode::FORBIDDEN);
    }

    /// What a custom-host request becomes: its route, or its answer's status.
    async fn on_custom_host(
        edge: &crate::Edge,
        builder: &testing::EdgeBuilder,
        method: &str,
        target: &str,
    ) -> Decision {
        let head = testing::authorized(builder, method, target, &[("host", testing::CUSTOM_HOST)]);
        edge.decide(&head, Phase::Ready).await
    }

    fn route_and_target(decision: Decision) -> (String, String) {
        match decision {
            Decision::Forward(plan) => (plan.route_id.clone(), String::from_utf8(plan.target.clone()).unwrap()),
            Decision::Reply(reply) => (
                reply.stamp.route.clone().unwrap_or_default(),
                reply.status.as_u16().to_string(),
            ),
            other => panic!("{other:?}"),
        }
    }

    /// Kn-dev spec p9/10 R21's steps on a custom host: (1) a first segment equal to the holder's
    /// slug is removed and the target forwarded as it is; (2) a `shared` route's literal matches
    /// the `shared` routes only, a `refresh` route's the `refresh` routes only; (3) anything else
    /// is a tenant path as if `/{slug}` preceded it, step 3a included; a `none` route never
    /// matches.
    #[tokio::test]
    async fn custom_host_matching_steps() {
        let builder = testing::EdgeBuilder::new();
        let (edge, _) = testing::custom_host_edge(&builder).await;
        let cases: &[(&str, &str, &str, &str)] = &[
            // Step 1: the explicit slug.
            ("GET", "/acme/api/users", "core.api", "/acme/api/users"),
            ("GET", "/acme", "shell.pages", "/acme"),
            // Step 2: shared literals, forwarded as they are.
            ("GET", "/ui/shell/app.js", "shell.assets", "/ui/shell/app.js"),
            ("GET", "/ui/shell/host.json", "edge.custom-host", "200"),
            ("GET", "/robots.txt", "edge.robots", "200"),
            // Step 2: refresh literals, under the issuer base and the slug.
            ("POST", "/oauth2/token", "identity.token", "/acme/oauth2/token"),
            ("POST", "/oauth2/revoke", "identity.revoke", "/acme/oauth2/revoke"),
            // Only refresh routes match after a refresh literal (the sign-in stays on the
            // platform's host).
            ("GET", "/oauth2/authorize", "", "404"),
            ("GET", "/oauth2/token", "", "405"),
            // Step 3: a tenant path.
            ("GET", "/api/users", "core.api", "/acme/api/users"),
            ("GET", "/records/42", "shell.pages", "/acme/records/42"),
            // Step 3a still applies.
            ("GET", "/internal/x", "", "404"),
            // A `none` route is never a candidate: the edge's own `/api` catch-all and the
            // platform's shell root.
            ("GET", "/", "shell.pages", "/acme/"),
        ];
        for (method, target, route, expected) in cases {
            let (found, forwarded) = route_and_target(on_custom_host(&edge, &builder, method, target).await);
            assert_eq!(
                (found.as_str(), forwarded.as_str()),
                (*route, *expected),
                "{method} {target}"
            );
        }
    }

    /// Kn-dev spec p9/10 R21: the slug goes into the forwarded target after the issuer base's
    /// path (a refresh route) or at its start (a tenant path); the query is kept byte for byte.
    #[tokio::test]
    async fn the_slug_is_inserted_into_the_target() {
        let builder = testing::EdgeBuilder::new().issuer("https://app.example.test/auth");
        let (edge, _) = testing::custom_host_edge(&builder).await;
        let cases: &[(&str, &str, &str)] = &[
            (
                "GET",
                "/api/users?page%5Bsize%5D=2&sort=-name",
                "/acme/api/users?page%5Bsize%5D=2&sort=-name",
            ),
            ("POST", "/oauth2/token?x=1", "/auth/acme/oauth2/token?x=1"),
            ("GET", "/acme/api/users?q=a%20b", "/acme/api/users?q=a%20b"),
            ("GET", "/ui/shell/app.js?v=3", "/ui/shell/app.js?v=3"),
        ];
        for (method, target, expected) in cases {
            let (_, forwarded) = route_and_target(on_custom_host(&edge, &builder, method, target).await);
            assert_eq!(forwarded, *expected, "{method} {target}");
        }
    }
}
