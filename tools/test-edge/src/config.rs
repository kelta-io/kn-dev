//! The configuration, read from the environment once at start. Every problem is collected, so
//! one start names every bad variable; a problem never prints the variable's value.

use std::fmt;
use std::net::SocketAddr;
use std::time::Duration;

use http::Uri;
use http::uri::Authority;
use p256::ecdsa::SigningKey;
use p256::pkcs8::DecodePrivateKey as _;
use url::Url;

/// The issuer base, the same value kn-identity gets (spec p1/09a → Bootstrap config).
pub const ISSUER_VAR: &str = "KELTA_AUTH_ISSUER_URI";
/// kn-core's address, `http://host:port`.
pub const CORE_URL_VAR: &str = "TEST_EDGE_CORE_URL";
/// kn-identity's address; default: the core address (the all-in-one `kn`).
pub const IDENTITY_URL_VAR: &str = "TEST_EDGE_IDENTITY_URL";
/// The shared internal secret for `GET /internal/tenants` and `GET /internal/jwks`.
pub const INTERNAL_TOKEN_VAR: &str = "KN_INTERNAL_TOKEN";
/// The PKCS#8 PEM P-256 private key that signs `Kn-Assertion`.
pub const SIGNING_KEY_VAR: &str = "TEST_EDGE_SIGNING_KEY";
/// The listen address; default [`DEFAULT_LISTEN`].
pub const LISTEN_VAR: &str = "TEST_EDGE_LISTEN";
/// The timeout of every upstream call, in milliseconds; default [`DEFAULT_UPSTREAM_TIMEOUT_MS`].
pub const UPSTREAM_TIMEOUT_VAR: &str = "TEST_EDGE_UPSTREAM_TIMEOUT_MS";

/// Every variable the test edge reads. An unknown `TEST_EDGE_*` variable is refused (a typo
/// would otherwise fall back to a default silently).
pub const VARIABLES: &[&str] = &[
    ISSUER_VAR,
    CORE_URL_VAR,
    IDENTITY_URL_VAR,
    INTERNAL_TOKEN_VAR,
    SIGNING_KEY_VAR,
    LISTEN_VAR,
    UPSTREAM_TIMEOUT_VAR,
];

/// [`LISTEN_VAR`]'s default.
pub const DEFAULT_LISTEN: &str = "0.0.0.0:8090";
/// [`UPSTREAM_TIMEOUT_VAR`]'s default: 30 s.
pub const DEFAULT_UPSTREAM_TIMEOUT_MS: u64 = 30_000;

/// The exit code of a configuration problem (`EX_CONFIG`), as every kn binary uses.
pub const EXIT_CONFIG: u8 = 78;

/// The validated configuration.
pub struct Config {
    /// The issuer base.
    pub issuer: Issuer,
    /// kn-core.
    pub core: UpstreamBase,
    /// kn-identity.
    pub identity: UpstreamBase,
    /// The internal secret.
    pub internal_token: InternalToken,
    /// The assertion signing key.
    pub signing_key: SigningKey,
    /// The listen address.
    pub listen: SocketAddr,
    /// The timeout of every upstream call (rule 8).
    pub upstream_timeout: Duration,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("issuer", &self.issuer.base())
            .field("core", &self.core)
            .field("identity", &self.identity)
            .field("internal_token", &self.internal_token)
            .field("signing_key", &"<redacted>")
            .field("listen", &self.listen)
            .field("upstream_timeout", &self.upstream_timeout)
            .finish()
    }
}

/// Every problem found, one per variable. [`fmt::Display`] names the variables, never values.
#[derive(Debug, PartialEq, Eq)]
pub struct ConfigError {
    /// `(variable, problem)`, in [`VARIABLES`] order, then unknown variables.
    pub problems: Vec<(String, String)>,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid configuration:")?;
        for (variable, problem) in &self.problems {
            write!(f, " {variable}: {problem};")?;
        }
        Ok(())
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    /// Reads the process environment. An unknown `TEST_EDGE_*` variable is a problem too.
    pub fn from_env() -> Result<Self, ConfigError> {
        let unknown: Vec<String> = std::env::vars_os()
            .filter_map(|(name, _)| name.into_string().ok())
            .filter(|name| name.starts_with("TEST_EDGE_") && !VARIABLES.contains(&name.as_str()))
            .collect();
        let lookup = |name: &str| std::env::var_os(name).map(|value| value.into_string().unwrap_or_default());
        let mut result = Self::from_lookup(lookup);
        if !unknown.is_empty() {
            let mut problems = match result {
                Ok(_) => Vec::new(),
                Err(ConfigError { problems }) => problems,
            };
            problems.extend(unknown.into_iter().map(|name| (name, "unknown variable".to_owned())));
            result = Err(ConfigError { problems });
        }
        result
    }

    /// Reads the variables through `lookup` (tests pass a map).
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let mut problems: Vec<(String, String)> = Vec::new();
        let get = |name: &str| lookup(name).filter(|value| !value.is_empty());
        let required = |name: &str| get(name).ok_or_else(|| "is required".to_owned());

        let issuer = keep(
            &mut problems,
            ISSUER_VAR,
            required(ISSUER_VAR).and_then(|v| Issuer::parse(&v)),
        );
        let core = keep(
            &mut problems,
            CORE_URL_VAR,
            required(CORE_URL_VAR).and_then(|v| UpstreamBase::parse(&v)),
        );
        let identity = match get(IDENTITY_URL_VAR) {
            Some(value) => keep(&mut problems, IDENTITY_URL_VAR, UpstreamBase::parse(&value)),
            None => core.clone(),
        };
        let internal_token = keep(
            &mut problems,
            INTERNAL_TOKEN_VAR,
            required(INTERNAL_TOKEN_VAR).and_then(|v| InternalToken::parse(&v)),
        );
        let signing_key = keep(
            &mut problems,
            SIGNING_KEY_VAR,
            required(SIGNING_KEY_VAR).and_then(|v| parse_signing_key(&v)),
        );
        let listen = keep(
            &mut problems,
            LISTEN_VAR,
            get(LISTEN_VAR)
                .unwrap_or_else(|| DEFAULT_LISTEN.to_owned())
                .parse::<SocketAddr>()
                .map_err(|_| "must be an address and port, such as 0.0.0.0:8090".to_owned()),
        );
        let upstream_timeout = keep(
            &mut problems,
            UPSTREAM_TIMEOUT_VAR,
            get(UPSTREAM_TIMEOUT_VAR).map_or(Ok(DEFAULT_UPSTREAM_TIMEOUT_MS), |v| parse_timeout_ms(&v)),
        );

        match (
            issuer,
            core,
            identity,
            internal_token,
            signing_key,
            listen,
            upstream_timeout,
        ) {
            (
                Some(issuer),
                Some(core),
                Some(identity),
                Some(internal_token),
                Some(signing_key),
                Some(listen),
                Some(timeout_ms),
            ) if problems.is_empty() => Ok(Self {
                issuer,
                core,
                identity,
                internal_token,
                signing_key,
                listen,
                upstream_timeout: Duration::from_millis(timeout_ms),
            }),
            _ => Err(ConfigError { problems }),
        }
    }
}

/// The issuer base: an absolute `http` or `https` URL in canonical form with a non-empty path
/// (this one-origin edge tells kn-identity's requests apart by that path) and no trailing slash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issuer {
    base: String,
    path_start: usize,
}

/// First path segments the issuer base may not start with: the edge refuses or serves them
/// itself.
const RESERVED_ISSUER_SEGMENTS: &[&str] = &["internal", "actuator", ".well-known", "healthz"];

impl Issuer {
    /// Parses and checks an issuer base.
    pub fn parse(value: &str) -> Result<Self, String> {
        let url = Url::parse(value).map_err(|_| "must be an absolute http:// or https:// URL".to_owned())?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            return Err("must be an absolute http:// or https:// URL".to_owned());
        }
        if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
            return Err("must have no userinfo, query or fragment".to_owned());
        }
        if url.path() == "/" {
            return Err("must have a path, such as /auth: this one-origin edge routes kn-identity by it".to_owned());
        }
        if url.as_str() != value {
            return Err(
                "must be in canonical form (lower-case scheme and host, no default port, no trailing slash, \
                 no dot segment or percent-encoding)"
                    .to_owned(),
            );
        }
        let path = url.path();
        let segments: Vec<&str> = path[1..].split('/').collect();
        let clean = |segment: &&str| {
            !segment.is_empty()
                && *segment != "."
                && *segment != ".."
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
        };
        if !segments.iter().all(clean) {
            return Err("its path segments must be non-empty and use only A-Z a-z 0-9 - . _ ~".to_owned());
        }
        if segments
            .first()
            .is_some_and(|first| RESERVED_ISSUER_SEGMENTS.contains(first))
        {
            return Err("its path may not start with internal, actuator, .well-known or healthz".to_owned());
        }
        let path_start = value.len() - path.len();
        Ok(Self {
            base: value.to_owned(),
            path_start,
        })
    }

    /// The issuer base, as configured.
    pub fn base(&self) -> &str {
        &self.base
    }

    /// The base's path, such as `/auth`: no trailing slash.
    pub fn path(&self) -> &str {
        &self.base[self.path_start..]
    }

    /// The path's first segment, such as `auth` (slice 10: an edge segment; a tenant whose slug
    /// equals it cannot be reached at `/{slug}/api`).
    pub fn first_segment(&self) -> &str {
        self.path()[1..].split('/').next().unwrap_or_default()
    }

    /// `http` or `https`: the public scheme sent as `X-Forwarded-Proto`.
    pub fn scheme(&self) -> &str {
        if self.base.starts_with("https:") {
            "https"
        } else {
            "http"
        }
    }

    /// The tenant issuer `{issuer base}/{slug}`: the `iss` of every token of that tenant.
    pub fn tenant_issuer(&self, slug: &str) -> String {
        format!("{}/{slug}", self.base)
    }

    /// The tenant API's resource identifier `{issuer base}/{slug}/api`: the `aud` an access
    /// token must contain for the API (spec p1/09a C34).
    pub fn api_audience(&self, slug: &str) -> String {
        format!("{}/{slug}/api", self.base)
    }
}

/// An upstream's address: `http://host:port` only (the test edge has no TLS client).
#[derive(Clone, PartialEq, Eq)]
pub struct UpstreamBase {
    authority: Authority,
}

impl fmt::Debug for UpstreamBase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "http://{}", self.authority)
    }
}

impl UpstreamBase {
    /// Parses `http://host[:port]`, with no path, query or userinfo.
    pub fn parse(value: &str) -> Result<Self, String> {
        let problem = || "must be http://host:port (no path, query or userinfo; the test edge has no TLS client)";
        let url = Url::parse(value).map_err(|_| problem().to_owned())?;
        let (Some(host), Some(port)) = (url.host_str(), url.port_or_known_default()) else {
            return Err(problem().to_owned());
        };
        if url.scheme() != "http"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(problem().to_owned());
        }
        let authority = format!("{host}:{port}")
            .parse::<Authority>()
            .map_err(|_| problem().to_owned())?;
        Ok(Self { authority })
    }

    /// The absolute URI of `path_and_query` on this upstream.
    pub fn uri(&self, path_and_query: &str) -> Result<Uri, http::Error> {
        Uri::builder()
            .scheme("http")
            .authority(self.authority.clone())
            .path_and_query(path_and_query)
            .build()
    }
}

/// The shared internal secret. Its [`fmt::Debug`] never prints it.
#[derive(Clone, PartialEq, Eq)]
pub struct InternalToken(String);

impl fmt::Debug for InternalToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InternalToken(<redacted>)")
    }
}

impl InternalToken {
    /// 32–512 characters without whitespace, as kn-config requires of `KN_INTERNAL_TOKEN`.
    pub fn parse(value: &str) -> Result<Self, String> {
        let length = value.chars().count();
        if !(32..=512).contains(&length) || value.chars().any(char::is_whitespace) {
            return Err("must be 32-512 characters without whitespace".to_owned());
        }
        Ok(Self(value.to_owned()))
    }

    /// The token, for an `Authorization: Bearer` header.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

/// A PKCS#8 PEM P-256 private key. Like kn-config, the PEM may come on one line with literal
/// `\n` separators. SEC1 (`EC PRIVATE KEY`) is refused.
pub fn parse_signing_key(value: &str) -> Result<SigningKey, String> {
    let text = value.replace("\\n", "\n");
    let text = text.trim();
    if text.contains("EC PRIVATE KEY") {
        return Err("SEC1 keys are refused; convert to PKCS#8 (openssl pkcs8 -topk8 -nocrypt)".to_owned());
    }
    SigningKey::from_pkcs8_pem(text).map_err(|_| "must be a PKCS#8 PEM P-256 private key".to_owned())
}

/// The value, or `None` after recording the problem under `name`.
fn keep<T>(problems: &mut Vec<(String, String)>, name: &str, result: Result<T, String>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(problem) => {
            problems.push((name.to_owned(), problem));
            None
        }
    }
}

fn parse_timeout_ms(value: &str) -> Result<u64, String> {
    match value.parse::<u64>() {
        Ok(ms) if (1..=600_000).contains(&ms) => Ok(ms),
        _ => Err("must be an integer of milliseconds, 1-600000".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::HashMap;

    use super::*;

    const TOKEN: &str = "test-internal-token-0123456789abcdef";

    fn key_pem() -> String {
        use p256::pkcs8::{EncodePrivateKey as _, LineEnding};
        let key = SigningKey::from_slice(&[7_u8; 32]).unwrap();
        key.to_pkcs8_pem(LineEnding::LF).unwrap().to_string()
    }

    fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn a_complete_config_is_read_with_defaults() {
        let pem = key_pem();
        let config = Config::from_lookup(vars(&[
            (ISSUER_VAR, "http://localhost:8090/auth"),
            (CORE_URL_VAR, "http://kn:8080"),
            (INTERNAL_TOKEN_VAR, TOKEN),
            (SIGNING_KEY_VAR, &pem.replace('\n', "\\n")),
        ]))
        .unwrap();
        assert_eq!(config.issuer.path(), "/auth");
        assert_eq!(config.issuer.first_segment(), "auth");
        assert_eq!(config.issuer.tenant_issuer("acme"), "http://localhost:8090/auth/acme");
        assert_eq!(
            config.issuer.api_audience("acme"),
            "http://localhost:8090/auth/acme/api"
        );
        assert_eq!(config.identity, config.core);
        assert_eq!(
            config.core.uri("/acme/api/x?a=1").unwrap().to_string(),
            "http://kn:8080/acme/api/x?a=1"
        );
        assert_eq!(config.listen, DEFAULT_LISTEN.parse().unwrap());
        assert_eq!(
            config.upstream_timeout,
            Duration::from_millis(DEFAULT_UPSTREAM_TIMEOUT_MS)
        );
        let debug = format!("{config:?}");
        assert!(!debug.contains(TOKEN), "{debug}");
    }

    #[test]
    fn every_bad_variable_is_named_and_no_value_is_printed() {
        let secret_looking = "s3cr3t s3cr3t";
        let err = Config::from_lookup(vars(&[
            (ISSUER_VAR, "http://localhost:8090"),
            (CORE_URL_VAR, "https://kn:8080"),
            (IDENTITY_URL_VAR, "http://kn:8080/identity"),
            (INTERNAL_TOKEN_VAR, secret_looking),
            (
                SIGNING_KEY_VAR,
                "-----BEGIN PRIVATE KEY-----\nnot-a-key-s3cr3t\n-----END PRIVATE KEY-----",
            ),
            (LISTEN_VAR, "everywhere"),
            (UPSTREAM_TIMEOUT_VAR, "0"),
        ]))
        .unwrap_err();
        let names: Vec<&str> = err.problems.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, VARIABLES.to_vec());
        let text = err.to_string();
        assert!(!text.contains("s3cr3t"), "{text}");
        assert!(!text.contains("kn:8080"), "{text}");
    }

    #[test]
    fn missing_required_variables_are_named() {
        let err = Config::from_lookup(vars(&[])).unwrap_err();
        let names: Vec<&str> = err.problems.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            vec![ISSUER_VAR, CORE_URL_VAR, INTERNAL_TOKEN_VAR, SIGNING_KEY_VAR]
        );
    }

    #[test]
    fn issuer_base_rules() {
        for good in [
            "http://localhost:8090/auth",
            "https://example.test/x/auth",
            "http://127.0.0.1:1/a",
        ] {
            Issuer::parse(good).unwrap();
        }
        for bad in [
            "localhost:8090/auth",
            "ftp://example.test/auth",
            "http://localhost:8090",
            "http://localhost:8090/",
            "http://localhost:8090/auth/",
            "http://LOCALHOST:8090/auth",
            "http://localhost:80/auth",
            "http://user@localhost/auth",
            "http://localhost/auth?x=1",
            "http://localhost/auth#x",
            "http://localhost/a/../auth",
            "http://localhost/%61uth",
            "http://localhost/a//auth",
            "http://localhost/internal",
            "http://localhost/.well-known",
        ] {
            assert!(Issuer::parse(bad).is_err(), "{bad}");
        }
        let https = Issuer::parse("https://example.test/x/auth").unwrap();
        assert_eq!(
            (https.scheme(), https.path(), https.first_segment()),
            ("https", "/x/auth", "x")
        );
    }

    #[test]
    fn upstream_rules() {
        assert_eq!(
            format!("{:?}", UpstreamBase::parse("http://kn").unwrap()),
            "http://kn:80"
        );
        assert_eq!(
            format!("{:?}", UpstreamBase::parse("http://[::1]:9/").unwrap()),
            "http://[::1]:9"
        );
        for bad in [
            "https://kn:8080",
            "http://kn:8080/x",
            "http://u:p@kn:8080",
            "http://kn:8080?x",
            "kn:8080",
        ] {
            assert!(UpstreamBase::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn signing_key_rules() {
        parse_signing_key(&key_pem()).unwrap();
        let sec1 = "-----BEGIN EC PRIVATE KEY-----\nAAAA\n-----END EC PRIVATE KEY-----";
        assert!(parse_signing_key(sec1).unwrap_err().contains("SEC1"));
        assert!(parse_signing_key("not a key").is_err());
    }
}
