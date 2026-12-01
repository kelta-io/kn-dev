//! CORS on `edge` routes (spec p1/10 → CORS; pipeline step 8).
//!
//! Allowed origins are `edge.cors.allowed-origin-patterns`: the tenant's value when it has one,
//! else the platform's. A pattern is a whole origin, `scheme://host[:port]`; `*` may only be the
//! whole leftmost host label and matches one or more labels. `Origin: null` is never allowed. A
//! request whose `Origin` is its own public scheme and host is not cross-origin and is not
//! checked. A disallowed origin answers `403 Invalid CORS request`, preflight or not. A preflight
//! from an allowed origin answers `204` before any credential is read. The edge never sends
//! `Access-Control-Allow-Credentials`: every edge-CORS route authenticates by `Authorization`.

use http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
    ACCESS_CONTROL_EXPOSE_HEADERS, ACCESS_CONTROL_MAX_AGE, ACCESS_CONTROL_REQUEST_HEADERS,
    ACCESS_CONTROL_REQUEST_METHOD, HOST, ORIGIN, VARY,
};
use http::{HeaderMap, HeaderValue};

use crate::bootstrap::PublicScheme;
use crate::settings::{CORS_ALLOWED_HEADERS, CORS_EXPOSED_HEADERS, CORS_MAX_AGE, Values};

/// The methods a cross-origin request may use (`G/config/SecurityConfig.java:79`).
pub const ALLOWED_METHODS: [&str; 6] = ["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];

/// One allowed-origin pattern.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OriginPattern {
    scheme: String,
    wildcard: bool,
    /// The host after `*.` when `wildcard`, else the whole host.
    host: String,
    port: Option<u16>,
}

/// An origin: `scheme://host[:port]`, lowercase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    scheme: String,
    host: String,
    port: Option<u16>,
}

fn is_label(label: &str) -> bool {
    let b = label.as_bytes();
    (1..=63).contains(&b.len())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && b[0] != b'-'
        && b[b.len() - 1] != b'-'
}

fn split_origin(text: &str) -> Option<(String, &str, Option<u16>)> {
    let (scheme, rest) = text.split_once("://")?;
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) => {
            if port.is_empty() || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (host, Some(port.parse::<u16>().ok()?))
        }
        None => (rest, None),
    };
    Some((scheme.to_owned(), host, port))
}

impl OriginPattern {
    /// Parses a pattern by the setting's grammar; every other `*` is refused.
    pub fn parse(text: &str) -> Result<Self, String> {
        let refuse = || format!("{text:?} is not an origin pattern");
        let (scheme, host, port) = split_origin(text).ok_or_else(refuse)?;
        let (wildcard, host) = match host.strip_prefix("*.") {
            Some(rest) => (true, rest),
            None => (false, host),
        };
        if host.is_empty() || !host.split('.').all(is_label) {
            return Err(refuse());
        }
        Ok(Self {
            scheme,
            wildcard,
            host: host.to_owned(),
            port,
        })
    }

    /// `true` when the whole `origin` matches.
    pub fn matches(&self, origin: &Origin) -> bool {
        if self.scheme != origin.scheme || self.port != origin.port {
            return false;
        }
        if self.wildcard {
            origin
                .host
                .strip_suffix(&self.host)
                .and_then(|prefix| prefix.strip_suffix('.'))
                .is_some_and(|labels| !labels.is_empty() && labels.split('.').all(is_label))
        } else {
            self.host == origin.host
        }
    }
}

impl Origin {
    /// Parses an `Origin` header value. `null` and anything that is not `scheme://host[:port]`
    /// answer `None` (refused).
    pub fn parse(text: &str) -> Option<Self> {
        let lower = text.trim().to_ascii_lowercase();
        let (scheme, host, port) = split_origin(&lower)?;
        if host.is_empty() || !host.split('.').all(|l| !l.is_empty()) {
            return None;
        }
        Some(Self {
            scheme,
            host: host.to_owned(),
            port,
        })
    }

    /// `true` when the origin is the request's own: the public scheme and the `Host`, the
    /// scheme's default port left out of both.
    pub fn is_same_origin(&self, scheme: PublicScheme, host: Option<&str>) -> bool {
        let Some(host) = host else {
            return false;
        };
        let request = format!("{}://{}", scheme.as_str(), host.to_ascii_lowercase());
        let Some((_, request_host, request_port)) = split_origin(&request) else {
            return false;
        };
        let default = scheme.default_port();
        self.scheme == scheme.as_str()
            && self.host == request_host
            && self.port.unwrap_or(default) == request_port.unwrap_or(default)
    }
}

/// Parses a list of patterns; a pattern that does not parse is left out and logged.
pub fn parse_patterns(items: &[String]) -> Vec<OriginPattern> {
    items
        .iter()
        .filter_map(|item| match OriginPattern::parse(item) {
            Ok(pattern) => Some(pattern),
            Err(problem) => {
                tracing::error!(%problem, "CORS origin pattern left out");
                None
            }
        })
        .collect()
}

/// The platform lists of CORS (headers, exposed headers, max age).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CorsLists {
    /// `edge.cors.allowed-headers`, lowercase.
    pub allowed_headers: Vec<String>,
    /// `edge.cors.exposed-headers`.
    pub exposed_headers: Vec<String>,
    /// `edge.cors.max-age-seconds`.
    pub max_age: u64,
}

impl CorsLists {
    /// The lists of the platform `values`.
    pub fn from_values(values: &Values) -> Self {
        Self {
            allowed_headers: values
                .get::<Vec<String>>(CORS_ALLOWED_HEADERS)
                .into_iter()
                .map(|h| h.to_ascii_lowercase())
                .collect(),
            exposed_headers: values.get::<Vec<String>>(CORS_EXPOSED_HEADERS),
            max_age: values.u64(CORS_MAX_AGE),
        }
    }
}

/// What step 8 decided for a request on an `edge` route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CorsOutcome {
    /// No `Origin`, or the request's own origin: nothing to add.
    NotCors,
    /// An allowed origin, not a preflight: add [`response_headers`].
    Allowed(String),
    /// An allowed preflight: answer `204` with [`preflight_headers`].
    Preflight(String),
    /// A disallowed origin, `null`, or a preflight asking for a method or header not allowed.
    Refused,
}

/// `true` for a CORS preflight: `OPTIONS` with `Origin` and `Access-Control-Request-Method`.
pub fn is_preflight(method: &str, headers: &HeaderMap) -> bool {
    method == "OPTIONS" && headers.contains_key(ORIGIN) && headers.contains_key(ACCESS_CONTROL_REQUEST_METHOD)
}

/// Step 8 for an `edge` route. `origins` are the effective patterns of the request's context.
pub fn decide(
    method: &str,
    headers: &HeaderMap,
    scheme: PublicScheme,
    origins: &[OriginPattern],
    lists: &CorsLists,
) -> CorsOutcome {
    let mut values = headers.get_all(ORIGIN).iter();
    let Some(first) = values.next() else {
        return CorsOutcome::NotCors;
    };
    if values.next().is_some() {
        return CorsOutcome::Refused;
    }
    let Some(origin) = first.to_str().ok().and_then(Origin::parse) else {
        return CorsOutcome::Refused;
    };
    let host = headers.get(HOST).and_then(|h| h.to_str().ok());
    if origin.is_same_origin(scheme, host) {
        return CorsOutcome::NotCors;
    }
    if !origins.iter().any(|p| p.matches(&origin)) {
        return CorsOutcome::Refused;
    }
    let text = first.to_str().unwrap_or_default().trim().to_owned();
    if !is_preflight(method, headers) {
        return CorsOutcome::Allowed(text);
    }
    let requested_method = headers
        .get(ACCESS_CONTROL_REQUEST_METHOD)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .trim();
    if !ALLOWED_METHODS.contains(&requested_method) {
        return CorsOutcome::Refused;
    }
    let requested_headers: Vec<String> = headers
        .get_all(ACCESS_CONTROL_REQUEST_HEADERS)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| !h.is_empty())
        .collect();
    if !requested_headers.iter().all(|h| lists.allowed_headers.contains(h)) {
        return CorsOutcome::Refused;
    }
    CorsOutcome::Preflight(text)
}

fn list_value(items: &[String]) -> Option<HeaderValue> {
    HeaderValue::from_str(&items.join(", ")).ok()
}

/// The headers of every response to an allowed origin: `set` and `append` (`Vary: Origin`).
pub fn response_headers(origin: &str, lists: &CorsLists) -> (HeaderMap, HeaderMap) {
    let mut set = HeaderMap::new();
    let mut append = HeaderMap::new();
    if let Ok(value) = HeaderValue::from_str(origin) {
        set.insert(ACCESS_CONTROL_ALLOW_ORIGIN, value);
    }
    if let Some(value) = list_value(&lists.exposed_headers).filter(|_| !lists.exposed_headers.is_empty()) {
        set.insert(ACCESS_CONTROL_EXPOSE_HEADERS, value);
    }
    append.insert(VARY, HeaderValue::from_static("Origin"));
    (set, append)
}

/// The headers of a `204` preflight answer.
pub fn preflight_headers(origin: &str, lists: &CorsLists) -> HeaderMap {
    let (mut headers, append) = response_headers(origin, lists);
    headers.remove(ACCESS_CONTROL_EXPOSE_HEADERS);
    headers.insert(
        ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"),
    );
    if let Some(value) = list_value(&lists.allowed_headers).filter(|_| !lists.allowed_headers.is_empty()) {
        headers.insert(ACCESS_CONTROL_ALLOW_HEADERS, value);
    }
    headers.insert(ACCESS_CONTROL_MAX_AGE, HeaderValue::from(lists.max_age));
    for (name, value) in &append {
        headers.append(name, value.clone());
    }
    headers
}

/// The headers of every answer on a `cors: public` route (kn-dev spec p8/07 C3):
/// `Access-Control-Allow-Origin: *`, never `Access-Control-Allow-Credentials`, whatever the
/// request's `Origin`. Public metadata, so no origin is refused.
pub fn public_response_headers() -> (HeaderMap, HeaderMap) {
    let mut set = HeaderMap::new();
    set.insert(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    (set, HeaderMap::new())
}

/// The `204` preflight answer of a `cors: public` route (kn-dev spec p8/07 C3): any origin, `GET`
/// (the route's one method), the headers the preflight asked for (the answer carries no
/// credential, so echoing them grants nothing) and the platform's max age.
pub fn public_preflight_headers(request: &HeaderMap, lists: &CorsLists) -> HeaderMap {
    let (mut headers, _) = public_response_headers();
    headers.insert(ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET"));
    if let Some(asked) = request.get(ACCESS_CONTROL_REQUEST_HEADERS) {
        headers.insert(ACCESS_CONTROL_ALLOW_HEADERS, asked.clone());
    }
    headers.insert(ACCESS_CONTROL_MAX_AGE, HeaderValue::from(lists.max_age));
    headers
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::Value;

    use super::*;
    use crate::settings::{self, CORS_ORIGINS};

    fn pattern(s: &str) -> OriginPattern {
        OriginPattern::parse(s).unwrap()
    }

    fn origin(s: &str) -> Origin {
        Origin::parse(s).unwrap()
    }

    fn request(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(
                http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        map
    }

    fn lists() -> CorsLists {
        CorsLists::from_values(&crate::testing::values_with(&[]))
    }

    #[test]
    fn pattern_matches_whole_origin() {
        let exact = pattern("https://app.example.test");
        assert!(exact.matches(&origin("https://app.example.test")));
        assert!(exact.matches(&origin("HTTPS://APP.example.test")));
        assert!(!exact.matches(&origin("http://app.example.test")));
        assert!(!exact.matches(&origin("https://app.example.test.evil.test")));
        assert!(!exact.matches(&origin("https://app.example.test:8443")));
        let wild = pattern("https://*.example.test");
        assert!(wild.matches(&origin("https://a.example.test")));
        assert!(wild.matches(&origin("https://a.b.example.test")));
        assert!(!wild.matches(&origin("https://example.test")));
        assert!(!wild.matches(&origin("https://aexample.test")));
        assert!(!wild.matches(&origin("https://a.example.test.evil.test")));
        let port = pattern("http://localhost:5173");
        assert!(port.matches(&origin("http://localhost:5173")));
        assert!(!port.matches(&origin("http://localhost:5174")));
    }

    fn schema_refuses(item: &str) -> bool {
        !settings::tests::schema_accepts(CORS_ORIGINS, &Value::from(vec![item]))
    }

    #[test]
    fn lone_star_is_refused_by_schema() {
        assert!(schema_refuses("*"));
        assert!(OriginPattern::parse("*").is_err());
    }

    #[test]
    fn partial_wildcards_are_refused_by_schema() {
        for bad in [
            "https://*",
            "*://*",
            "https://app.example.com*",
            "https://a*.example.com",
            "https://*.*.example.com",
            "https://app.*.example.com",
            "https://*example.com",
            "ftp://app.example.com",
            "https://app.example.com/",
        ] {
            assert!(schema_refuses(bad), "schema accepted {bad}");
            assert!(OriginPattern::parse(bad).is_err(), "parser accepted {bad}");
        }
        for good in [
            "https://*.example.com",
            "http://localhost:5173",
            "https://app.example.com",
        ] {
            assert!(!schema_refuses(good), "schema refused {good}");
            assert!(OriginPattern::parse(good).is_ok(), "parser refused {good}");
        }
    }

    #[test]
    fn null_origin_is_refused() {
        let origins = vec![pattern("https://app.example.test")];
        let h = request(&[("origin", "null"), ("host", "api.example.test")]);
        assert_eq!(
            decide("GET", &h, PublicScheme::Https, &origins, &lists()),
            CorsOutcome::Refused
        );
    }

    #[test]
    fn no_allow_credentials_header() {
        let (set, append) = response_headers("https://app.example.test", &lists());
        let preflight = preflight_headers("https://app.example.test", &lists());
        for map in [&set, &append, &preflight] {
            assert!(!map.contains_key("access-control-allow-credentials"));
        }
        assert_eq!(set["access-control-allow-origin"], "https://app.example.test");
        assert!(
            set["access-control-expose-headers"]
                .to_str()
                .unwrap()
                .contains("X-Request-Id")
        );
        assert_eq!(append["vary"], "Origin");
        assert_eq!(preflight["access-control-max-age"], "3600");
    }

    #[test]
    fn seeded_allowed_headers_omit_tenant_and_correlation_headers() {
        let allowed = lists().allowed_headers;
        assert!(allowed.contains(&"authorization".to_owned()));
        assert!(allowed.contains(&"if-match".to_owned()));
        for gone in ["x-tenant-id", "x-tenant-slug", "x-correlation-id"] {
            assert!(!allowed.contains(&gone.to_owned()), "{gone}");
        }
        assert!(lists().exposed_headers.iter().any(|h| h == "ETag"));
    }

    #[test]
    fn same_origin_is_not_checked() {
        let h = request(&[("origin", "https://api.example.test"), ("host", "api.example.test")]);
        assert_eq!(
            decide("POST", &h, PublicScheme::Https, &[], &lists()),
            CorsOutcome::NotCors
        );
        let h = request(&[("origin", "https://api.example.test"), ("host", "api.example.test:443")]);
        assert_eq!(
            decide("POST", &h, PublicScheme::Https, &[], &lists()),
            CorsOutcome::NotCors
        );
        let h = request(&[("host", "api.example.test")]);
        assert_eq!(
            decide("POST", &h, PublicScheme::Https, &[], &lists()),
            CorsOutcome::NotCors
        );
        let other = request(&[("origin", "https://other.example.test"), ("host", "api.example.test")]);
        assert_eq!(
            decide("POST", &other, PublicScheme::Https, &[], &lists()),
            CorsOutcome::Refused
        );
    }

    #[test]
    fn same_origin_uses_the_public_scheme() {
        let h = request(&[("origin", "http://api.example.test"), ("host", "api.example.test")]);
        assert_eq!(
            decide("GET", &h, PublicScheme::Https, &[], &lists()),
            CorsOutcome::Refused
        );
        assert_eq!(
            decide("GET", &h, PublicScheme::Http, &[], &lists()),
            CorsOutcome::NotCors
        );
    }

    #[test]
    fn tenant_value_replaces_platform_value() {
        let tenant = crate::testing::tenant_values_with(
            &[(CORS_ORIGINS, Value::from(vec!["https://platform.example.test"]))],
            &[(CORS_ORIGINS, Value::from(vec!["https://tenant.example.test"]))],
        );
        let origins = tenant.cors_origins();
        assert_eq!(origins, vec![pattern("https://tenant.example.test")]);
        let platform =
            crate::testing::values_with(&[(CORS_ORIGINS, Value::from(vec!["https://platform.example.test"]))]);
        assert_eq!(platform.cors_origins(), vec![pattern("https://platform.example.test")]);
    }

    #[test]
    fn preflight_checks_method_and_headers() {
        let origins = vec![pattern("https://app.example.test")];
        let ok = request(&[
            ("origin", "https://app.example.test"),
            ("host", "api.example.test"),
            ("access-control-request-method", "PATCH"),
            ("access-control-request-headers", "Authorization, If-Match"),
        ]);
        assert_eq!(
            decide("OPTIONS", &ok, PublicScheme::Https, &origins, &lists()),
            CorsOutcome::Preflight("https://app.example.test".into())
        );
        let bad_method = request(&[
            ("origin", "https://app.example.test"),
            ("access-control-request-method", "TRACE"),
        ]);
        assert_eq!(
            decide("OPTIONS", &bad_method, PublicScheme::Https, &origins, &lists()),
            CorsOutcome::Refused
        );
        let bad_header = request(&[
            ("origin", "https://app.example.test"),
            ("access-control-request-method", "GET"),
            ("access-control-request-headers", "X-Tenant-ID"),
        ]);
        assert_eq!(
            decide("OPTIONS", &bad_header, PublicScheme::Https, &origins, &lists()),
            CorsOutcome::Refused
        );
        let plain = request(&[("origin", "https://app.example.test")]);
        assert_eq!(
            decide("GET", &plain, PublicScheme::Https, &origins, &lists()),
            CorsOutcome::Allowed("https://app.example.test".into())
        );
    }
}
