//! Routing: which upstream gets a request, at which path, and whether it needs a caller.
//!
//! In this order (spec p1/10 → Matching, cut to the routes the test stack has):
//!
//! 1. **Path hygiene** (spec p1/10 Matching 6): a target that is not origin-form, a dot or empty
//!    segment, `;`, `\`, a control character, or a percent-encoded unreserved character, `/`,
//!    `\` or control character is refused. So `%69nternal`, `/./internal` and
//!    `/x/../internal` never become `/internal`.
//! 2. `/internal/**` and `/actuator/**` are refused, never forwarded.
//! 3. `GET`/`HEAD` `/.well-known/oauth-authorization-server{issuer path}/{slug}` (RFC 8414's
//!    path-inserted form) goes to kn-identity's `/{slug}/.well-known/oauth-authorization-server`.
//! 4. `{issuer path}/{slug}/…` goes to kn-identity as `/{slug}/…`; `POST
//!    {issuer path}/{slug}/claim-links` needs a caller.
//! 5. `/{slug}/api` and `/{slug}/api/…` go to kn-core unchanged; `Authorization` is optional.
//! 6. Everything else is refused.
//!
//! A refused request answers `404`. A segment after the slug equal to `internal` or `actuator`
//! is refused on every route (spec p1/10 Matching 3a). The query string is never touched.

use http::{Method, Uri};

/// The service a request goes to; its name is the assertion's `aud`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// kn-identity, `aud` `kn-identity`.
    Identity,
    /// kn-core, `aud` `kn-core`.
    Core,
}

impl Target {
    /// The assertion audience: the service's name.
    pub fn audience(self) -> &'static str {
        match self {
            Self::Identity => "kn-identity",
            Self::Core => "kn-core",
        }
    }
}

/// What the edge does with `Authorization`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caller {
    /// A public kn-identity route: `tid`-only assertion; `Authorization` and `Cookie` reach
    /// kn-identity unread (its token endpoint and userinfo authenticate the client and token).
    Public,
    /// A core route: without `Authorization`, a `tid`-only assertion (core decides); with one,
    /// the bearer token must pass, and `sub` and `amr` join the assertion.
    Optional,
    /// `POST {issuer path}/{slug}/claim-links`: a verified bearer token is required.
    Required,
}

/// A request to forward.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Forward {
    /// The upstream.
    pub target: Target,
    /// The URL's tenant slug.
    pub slug: String,
    /// The path and query sent upstream, byte for byte; the assertion's `htu`.
    pub path_and_query: String,
    /// How the caller is authenticated.
    pub caller: Caller,
}

/// The routing decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// Forward it.
    Forward(Forward),
    /// Answer `404`; never forwarded.
    NotFound,
}

/// RFC 8414's well-known suffix.
const OAUTH_METADATA: &str = "/.well-known/oauth-authorization-server";

/// First segments, at the root or after a slug, that are never forwarded.
const NEVER_FORWARDED: &[&str] = &["internal", "actuator"];

/// Routes a request. `issuer_path` is the issuer base's path, such as `/auth` (no trailing
/// slash).
pub fn route(method: &Method, uri: &Uri, issuer_path: &str) -> Route {
    if uri.scheme().is_some() || uri.authority().is_some() {
        return Route::NotFound;
    }
    let path = uri.path();
    if !is_canonical(path) {
        return Route::NotFound;
    }
    if never_forwarded(first_segment(path)) {
        return Route::NotFound;
    }
    let query = uri.query().map(|q| format!("?{q}")).unwrap_or_default();

    // RFC 8414 path-inserted metadata: exactly `/.well-known/oauth-authorization-server{P}/{slug}`.
    if matches!(*method, Method::GET | Method::HEAD)
        && let Some(slug) = path
            .strip_prefix(OAUTH_METADATA)
            .and_then(|rest| rest.strip_prefix(issuer_path))
            .and_then(|rest| rest.strip_prefix('/'))
        && is_slug(slug)
    {
        return checked(Forward {
            target: Target::Identity,
            slug: slug.to_owned(),
            path_and_query: format!("/{slug}{OAUTH_METADATA}{query}"),
            caller: Caller::Public,
        });
    }

    // kn-identity: `{P}/{slug}/…`, forwarded as `/{slug}/…`.
    if let Some(rest) = path.strip_prefix(issuer_path)
        && rest.starts_with('/')
    {
        let mut segments = rest[1..].split('/');
        let slug = segments.next().unwrap_or_default();
        if !is_slug(slug) || segments.next().is_some_and(never_forwarded) {
            return Route::NotFound;
        }
        let caller = if *method == Method::POST
            && rest.strip_prefix('/').and_then(|r| r.strip_prefix(slug)) == Some("/claim-links")
        {
            Caller::Required
        } else {
            Caller::Public
        };
        return checked(Forward {
            target: Target::Identity,
            slug: slug.to_owned(),
            path_and_query: format!("{rest}{query}"),
            caller,
        });
    }

    // kn-core: `/{slug}/api` and below, unchanged.
    let mut segments = path[1..].split('/');
    let slug = segments.next().unwrap_or_default();
    if is_slug(slug) && segments.next() == Some("api") {
        return checked(Forward {
            target: Target::Core,
            slug: slug.to_owned(),
            path_and_query: format!("{path}{query}"),
            caller: Caller::Optional,
        });
    }
    Route::NotFound
}

/// The last guard: whatever matched, a forwarded path whose first segment is `internal` or
/// `actuator` (a tenant slugged `internal`, say) is refused.
fn checked(forward: Forward) -> Route {
    if never_forwarded(first_segment(&forward.path_and_query)) {
        Route::NotFound
    } else {
        Route::Forward(forward)
    }
}

/// The slug grammar of kn-protocol's tenant schema: `^[a-z][a-z0-9-]{1,61}[a-z0-9]$`.
pub fn is_slug(value: &str) -> bool {
    let bytes = value.as_bytes();
    (3..=63).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[bytes.len() - 1] != b'-'
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// The first segment of a path, or of a path and query.
fn first_segment(path: &str) -> &str {
    path.get(1..)
        .unwrap_or_default()
        .split(['/', '?'])
        .next()
        .unwrap_or_default()
}

fn never_forwarded(segment: &str) -> bool {
    NEVER_FORWARDED.iter().any(|n| segment.eq_ignore_ascii_case(n))
}

/// Path hygiene (spec p1/10 Matching 6, stricter: an encoded `/` or `\` is refused too).
pub fn is_canonical(path: &str) -> bool {
    let Some(rest) = path.strip_prefix('/') else {
        return false;
    };
    let bytes = path.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b';' | b'\\' => return false,
            b if b < 0x20 || b == 0x7f => return false,
            b'%' => {
                let decoded = bytes
                    .get(i + 1..i + 3)
                    .and_then(|hex| std::str::from_utf8(hex).ok())
                    .and_then(|hex| u8::from_str_radix(hex, 16).ok());
                match decoded {
                    Some(b) if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/' | b'\\') => {
                        return false;
                    }
                    Some(b) if b < 0x20 || b == 0x7f => return false,
                    Some(_) => i += 2,
                    None => return false,
                }
            }
            _ => {}
        }
        i += 1;
    }
    let segments: Vec<&str> = rest.split('/').collect();
    let last = segments.len() - 1;
    segments
        .iter()
        .enumerate()
        .all(|(index, segment)| *segment != "." && *segment != ".." && (!segment.is_empty() || index == last))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const P: &str = "/auth";

    fn at(method: Method, target: &str) -> Route {
        route(&method, &target.parse().unwrap(), P)
    }

    fn forward(target: Target, slug: &str, path_and_query: &str, caller: Caller) -> Route {
        Route::Forward(Forward {
            target,
            slug: slug.to_owned(),
            path_and_query: path_and_query.to_owned(),
            caller,
        })
    }

    #[test]
    fn identity_routes_lose_the_issuer_path() {
        for (method, target, forwarded) in [
            (
                Method::GET,
                "/auth/acme/.well-known/openid-configuration",
                "/acme/.well-known/openid-configuration",
            ),
            (
                Method::GET,
                "/auth/acme/oauth2/authorize?client_id=x&state=a%2Fb",
                "/acme/oauth2/authorize?client_id=x&state=a%2Fb",
            ),
            (Method::POST, "/auth/acme/oauth2/token", "/acme/oauth2/token"),
            (Method::POST, "/auth/acme/auth/direct-login", "/acme/auth/direct-login"),
            (Method::GET, "/auth/acme/claim-links", "/acme/claim-links"),
            (Method::GET, "/auth/acme", "/acme"),
            (Method::GET, "/auth/acme/", "/acme/"),
            (Method::GET, "/auth/acme/userinfo?", "/acme/userinfo?"),
        ] {
            assert_eq!(
                at(method, target),
                forward(Target::Identity, "acme", forwarded, Caller::Public),
                "{target}"
            );
        }
    }

    #[test]
    fn claim_link_mint_needs_a_caller() {
        assert_eq!(
            at(Method::POST, "/auth/acme/claim-links"),
            forward(Target::Identity, "acme", "/acme/claim-links", Caller::Required)
        );
        assert_eq!(
            at(Method::POST, "/auth/acme/claim-links?x=1"),
            forward(Target::Identity, "acme", "/acme/claim-links?x=1", Caller::Required)
        );
    }

    #[test]
    fn rfc8414_path_inserted_metadata_goes_to_the_appended_form() {
        for method in [Method::GET, Method::HEAD] {
            assert_eq!(
                at(method, "/.well-known/oauth-authorization-server/auth/acme"),
                forward(
                    Target::Identity,
                    "acme",
                    "/acme/.well-known/oauth-authorization-server",
                    Caller::Public
                )
            );
        }
        for (method, target) in [
            (Method::POST, "/.well-known/oauth-authorization-server/auth/acme"),
            (Method::GET, "/.well-known/oauth-authorization-server/auth/acme/x"),
            (Method::GET, "/.well-known/oauth-authorization-server/acme"),
            (Method::GET, "/.well-known/openid-configuration/auth/acme"),
            (Method::GET, "/.well-known/oauth-authorization-server"),
        ] {
            assert_eq!(at(method, target), Route::NotFound, "{target}");
        }
    }

    #[test]
    fn core_routes_go_unchanged() {
        for target in [
            "/acme/api/me/identity",
            "/acme/api",
            "/acme/api/accounts?page%5Bsize%5D=10&filter[a]=b",
        ] {
            assert_eq!(
                at(Method::GET, target),
                forward(Target::Core, "acme", target, Caller::Optional),
                "{target}"
            );
        }
    }

    #[test]
    fn internal_and_its_disguises_are_never_forwarded() {
        for target in [
            "/internal",
            "/internal/",
            "/internal/tenants",
            "/internal/jwks",
            "/INTERNAL/tenants",
            "/%69nternal/tenants",
            "/%49NTERNAL/tenants",
            "/internal%2Ftenants",
            "/./internal/tenants",
            "/%2e/internal/tenants",
            "/acme/../internal/tenants",
            "/acme/%2e%2e/internal/tenants",
            "/auth/../internal/tenants",
            "/auth/internal/jwks",
            "/auth/actuator/health",
            "/.well-known/oauth-authorization-server/auth/internal",
            "/auth/acme/internal/jwks",
            "/auth/acme/../../internal/jwks",
            "/auth/acme/%2e%2e/%2e%2e/internal/jwks",
            "/acme/internal/tenants",
            "/acme/api/../../internal/tenants",
            "/acme/api/%2e%2e/%2e%2e/internal/tenants",
            "//internal/tenants",
            "/acme;x/api/me",
            "/acme/api;/me",
            "/acme/api/me%00",
            "/acme/%61pi/me",
            "/acme%2Fapi/me",
            "/acme/api/a%5C..%5Cb",
            "/actuator/health",
            "/auth/acme/actuator/health",
            "/acme/actuator/health",
            "/%",
            "/acme/api/%zz",
        ] {
            assert_eq!(at(Method::GET, target), Route::NotFound, "{target}");
        }
        assert_eq!(
            route(&Method::GET, &"http://kn:8080/internal/tenants".parse().unwrap(), P),
            Route::NotFound
        );
        assert_eq!(
            route(&Method::GET, &"http://kn:8080/acme/api/me".parse().unwrap(), P),
            Route::NotFound
        );
    }

    #[test]
    fn everything_else_is_not_found() {
        for target in [
            "/",
            "/acme",
            "/acme/",
            "/acme/other",
            "/auth",
            "/auth/",
            "/auth/A",
            "/auth/ab",
            "/authx/acme/login",
            "/robots.txt",
            "/.well-known/openid-configuration",
            "/Acme/api/me",
            "/a/api/me",
            "/acme-/api/me",
            "/api/me",
        ] {
            assert_eq!(at(Method::GET, target), Route::NotFound, "{target}");
        }
    }

    #[test]
    fn an_encoded_reserved_character_other_than_slash_passes_hygiene() {
        assert!(is_canonical("/acme/api/files/a%20b"));
        assert!(is_canonical("/acme/api/x/"));
        assert!(!is_canonical("/acme/api//x"));
        assert!(!is_canonical("acme"));
    }

    #[test]
    fn slug_grammar() {
        for good in ["dev", "acme", "a-b", "a1b", &"a".repeat(63)] {
            assert!(is_slug(good), "{good}");
        }
        for bad in ["", "ab", "1ab", "-ab", "ab-", "aBc", "a_b", "a.b", &"a".repeat(64)] {
            assert!(!is_slug(bad), "{bad}");
        }
    }
}
