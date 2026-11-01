//! kn-identity's bootstrap values (spec p1/09a → Bootstrap config): the issuer base, the key
//! set, the client-secret hash key, core's address, the internal listener's port and the
//! direct-login opt-in, plus the values `kn bootstrap` reads.
//!
//! Every value is checked up front and every problem is reported together, one line per
//! variable, never with the value (exit `78`). kn-sdk-rust's `kn_config::Bootstrap` refuses a
//! `KN_*` variable it does not list, and kn-sdk-rust v0.8.1 (which kn-identity pins) does not list
//! these yet, so [`split_vars`] takes this crate's variables out of the environment before the
//! rest goes to `Bootstrap::from_vars` (spec p1/09a §7, deviation recorded there). A later
//! kn-sdk-rust release moves the names into `kn_config::SCHEMA`.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::process::ExitCode;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use kn_config::{Bootstrap, ConfigError, ConfigErrors, EXIT_CONFIG, Secret};
use url::Url;

use crate::keys::SigningKeys;

/// The issuer base: each tenant's issuer is `{issuer base}/{slug}`.
pub const ISSUER_URI: &str = "KELTA_AUTH_ISSUER_URI";
/// The RSA key set (today's variable and format).
pub const JWK_SET: &str = "JWK_SET";
/// The key of the client-secret HMAC.
pub const HASH_KEY: &str = "KN_IDENTITY_HASH_KEY";
/// Core's internal address.
pub const CORE_URL: &str = "KN_CORE_URL";
/// The internal listener's port (`GET /internal/jwks` only).
pub const INTERNAL_PORT: &str = "KN_IDENTITY_INTERNAL_PORT";
/// The direct-login opt-in.
pub const DIRECT_LOGIN_ALLOWED: &str = "KN_IDENTITY_DIRECT_LOGIN_ALLOWED";
/// `kn bootstrap`: the first tenant's slug.
pub const BOOTSTRAP_TENANT_SLUG: &str = "KN_BOOTSTRAP_TENANT_SLUG";
/// `kn bootstrap`: the first tenant's name.
pub const BOOTSTRAP_TENANT_NAME: &str = "KN_BOOTSTRAP_TENANT_NAME";
/// `kn bootstrap`: the first admin's email.
pub const BOOTSTRAP_ADMIN_EMAIL: &str = "KN_BOOTSTRAP_ADMIN_EMAIL";
/// `kn bootstrap`: the first admin's password (optional, secret, read once).
pub const BOOTSTRAP_ADMIN_PASSWORD: &str = "KELTA_BOOTSTRAP_ADMIN_PASSWORD";

/// Every variable this crate reads. [`split_vars`] keeps them away from `kn_config`.
pub const NAMES: [&str; 10] = [
    ISSUER_URI,
    JWK_SET,
    HASH_KEY,
    CORE_URL,
    INTERNAL_PORT,
    DIRECT_LOGIN_ALLOWED,
    BOOTSTRAP_TENANT_SLUG,
    BOOTSTRAP_TENANT_NAME,
    BOOTSTRAP_ADMIN_EMAIL,
    BOOTSTRAP_ADMIN_PASSWORD,
];

/// The shortest `KN_IDENTITY_HASH_KEY`, in bytes.
pub const HASH_KEY_MIN_BYTES: usize = 32;

/// Which binary runs the service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topology {
    /// `kn-identity serve`: `KN_CORE_URL` and `KN_IDENTITY_INTERNAL_PORT` are required.
    Split,
    /// `kn serve`: core is the same process (`main()` wires its loopback address) and the
    /// internal listener runs only when `KN_IDENTITY_INTERNAL_PORT` is set.
    AllInOne,
}

/// The issuer base (`KELTA_AUTH_ISSUER_URI`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssuerBase {
    text: String,
    url: Url,
}

impl IssuerBase {
    /// Checks the rules of spec p1/09a → Bootstrap config: absolute; `https`, or `http` only on
    /// a loopback host (`localhost`, `*.localhost`, `127.0.0.0/8`, `[::1]`); no userinfo, query,
    /// fragment or trailing slash. A path is allowed.
    pub fn parse(value: &str) -> Result<Self, String> {
        let url = Url::parse(value).map_err(|_| "must be an absolute http:// or https:// URL".to_owned())?;
        match url.scheme() {
            "https" => {}
            "http" if is_loopback_host(&url) => {}
            "http" => return Err("must be https; http is allowed only on a loopback host".into()),
            _ => return Err("must be an absolute http:// or https:// URL".into()),
        }
        if url.host_str().is_none_or(str::is_empty) {
            return Err("must name a host".into());
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err("must not carry userinfo".into());
        }
        if url.query().is_some() || url.fragment().is_some() || value.contains('?') || value.contains('#') {
            return Err("must not carry a query or a fragment".into());
        }
        if value.ends_with('/') {
            return Err("must not end with a slash".into());
        }
        // `Url` normalizes the spelling; the base is used exactly as configured.
        Ok(Self {
            text: value.to_owned(),
            url,
        })
    }

    /// The base as configured.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The base's path, `""` when it has none (`https://auth.example.com`), else e.g. `/auth`.
    pub fn path(&self) -> &str {
        let path = self.url.path();
        if path == "/" { "" } else { path.trim_end_matches('/') }
    }

    /// `scheme://host[:port]`.
    pub fn origin(&self) -> String {
        self.url.origin().ascii_serialization()
    }

    /// `true` for an `https` base: the session cookie is `Secure` and `__Host-` prefixed. Never
    /// from a forwarded header (spec p1/09a → Sessions).
    pub fn is_secure(&self) -> bool {
        self.url.scheme() == "https"
    }

    /// The tenant issuer `{issuer base}/{slug}`.
    pub fn tenant_issuer(&self, slug: &str) -> String {
        format!("{}/{slug}", self.text)
    }
}

/// `localhost`, `*.localhost`, `127.0.0.0/8` or `[::1]`.
pub fn is_loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => {
            let d = d.to_ascii_lowercase();
            d == "localhost" || d.ends_with(".localhost")
        }
        Some(url::Host::Ipv4(ip)) => IpAddr::V4(ip).is_loopback(),
        Some(url::Host::Ipv6(ip)) => IpAddr::V6(ip).is_loopback(),
        None => false,
    }
}

/// The validated values `serve` reads.
#[derive(Clone)]
pub struct IdentityConfig {
    /// `KELTA_AUTH_ISSUER_URI`.
    pub issuer: IssuerBase,
    /// `JWK_SET`, parsed once.
    pub keys: Arc<SigningKeys>,
    /// `KN_IDENTITY_HASH_KEY`, decoded.
    pub hash_key: Secret<Vec<u8>>,
    /// `KN_CORE_URL`; in the all-in-one binary `main()` sets core's loopback address.
    pub core_url: Url,
    /// `KN_IDENTITY_INTERNAL_PORT`; `None` runs no internal listener (all-in-one only).
    pub internal_port: Option<u16>,
    /// `KN_IDENTITY_DIRECT_LOGIN_ALLOWED`.
    pub direct_login_allowed: bool,
}

impl std::fmt::Debug for IdentityConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IdentityConfig")
            .field("issuer", &self.issuer.as_str())
            .field("kid", &self.keys.kid())
            .field("core_url", &self.core_url.as_str())
            .field("internal_port", &self.internal_port)
            .field("direct_login_allowed", &self.direct_login_allowed)
            .finish_non_exhaustive()
    }
}

/// Splits `vars` into this crate's variables and the rest (for `kn_config`).
pub fn split_vars<I, K, V>(vars: I) -> (BTreeMap<String, String>, BTreeMap<String, String>)
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<String>,
    V: Into<String>,
{
    vars.into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .partition(|(k, _)| NAMES.contains(&k.as_str()))
}

/// The process environment as UTF-8 pairs; a variable that is not UTF-8 is dropped here and
/// reported by `kn_config` when it is one of its own.
pub fn env_vars() -> Vec<(String, String)> {
    std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}

/// The trimmed value, `None` when unset or blank.
fn raw<'a>(vars: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
    vars.get(name).map(|v| v.trim()).filter(|v| !v.is_empty())
}

fn error(errors: &mut Vec<ConfigError>, variable: &str, problem: impl Into<String>) {
    errors.push(ConfigError {
        variable: variable.to_owned(),
        problem: problem.into(),
    });
}

/// Decodes a base64url key (padded or not) of at least [`HASH_KEY_MIN_BYTES`] bytes.
pub fn parse_hash_key(value: &str) -> Result<Vec<u8>, String> {
    let bytes = URL_SAFE_NO_PAD
        .decode(value.trim_end_matches('='))
        .or_else(|_| URL_SAFE.decode(value))
        .map_err(|_| "must be base64url".to_owned())?;
    if bytes.len() < HASH_KEY_MIN_BYTES {
        return Err(format!("must decode to at least {HASH_KEY_MIN_BYTES} bytes"));
    }
    Ok(bytes)
}

/// Reads `KN_IDENTITY_HASH_KEY` alone (`kn identity-client-secret`).
pub fn hash_key_from(vars: &BTreeMap<String, String>) -> Result<Secret<Vec<u8>>, ConfigErrors> {
    let mut errors = Vec::new();
    match raw(vars, HASH_KEY) {
        None => error(&mut errors, HASH_KEY, "is required"),
        Some(v) => match parse_hash_key(v) {
            Ok(key) => return Ok(Secret::new(key)),
            Err(problem) => error(&mut errors, HASH_KEY, problem),
        },
    }
    Err(ConfigErrors(errors))
}

/// Reads `KELTA_AUTH_ISSUER_URI` alone (`kn bootstrap`).
pub fn issuer_from(vars: &BTreeMap<String, String>) -> Result<IssuerBase, ConfigErrors> {
    let mut errors = Vec::new();
    match raw(vars, ISSUER_URI) {
        None => error(&mut errors, ISSUER_URI, "is required"),
        Some(v) => match IssuerBase::parse(v) {
            Ok(base) => return Ok(base),
            Err(problem) => error(&mut errors, ISSUER_URI, problem),
        },
    }
    Err(ConfigErrors(errors))
}

impl IdentityConfig {
    /// Checks this crate's variables for `serve`. `server_port` is `SERVER_PORT` (the internal
    /// port must differ from it); `core_loopback` is the address `main()` wires in the
    /// all-in-one binary.
    pub fn from_vars(
        vars: &BTreeMap<String, String>,
        topology: Topology,
        server_port: u16,
        core_loopback: Option<Url>,
    ) -> Result<Self, ConfigErrors> {
        let mut errors = Vec::new();
        let issuer = match raw(vars, ISSUER_URI) {
            None => {
                error(&mut errors, ISSUER_URI, "is required");
                None
            }
            Some(v) => IssuerBase::parse(v).map_err(|p| error(&mut errors, ISSUER_URI, p)).ok(),
        };
        let keys = match raw(vars, JWK_SET) {
            None => {
                error(&mut errors, JWK_SET, "is required");
                None
            }
            Some(v) => SigningKeys::from_jwk_set(v)
                .map_err(|e| error(&mut errors, JWK_SET, e.to_string()))
                .ok(),
        };
        let hash_key = match raw(vars, HASH_KEY) {
            None => {
                error(&mut errors, HASH_KEY, "is required");
                None
            }
            Some(v) => parse_hash_key(v).map_err(|p| error(&mut errors, HASH_KEY, p)).ok(),
        };
        let core_url = match (raw(vars, CORE_URL), topology, core_loopback) {
            (Some(v), _, _) => match Url::parse(v) {
                Ok(url) if matches!(url.scheme(), "http" | "https") && url.host_str().is_some() => Some(url),
                _ => {
                    error(&mut errors, CORE_URL, "must be an http:// or https:// URL");
                    None
                }
            },
            (None, Topology::AllInOne, Some(loopback)) => Some(loopback),
            (None, _, _) => {
                error(&mut errors, CORE_URL, "is required");
                None
            }
        };
        let internal_port = match (raw(vars, INTERNAL_PORT), topology) {
            (Some(v), _) => match v.parse::<u16>() {
                Ok(0) => {
                    error(&mut errors, INTERNAL_PORT, "must be an integer from 1 to 65535");
                    None
                }
                Ok(port) if port == server_port => {
                    error(&mut errors, INTERNAL_PORT, "must differ from SERVER_PORT");
                    None
                }
                Ok(port) => Some(Some(port)),
                Err(_) => {
                    error(&mut errors, INTERNAL_PORT, "must be an integer from 1 to 65535");
                    None
                }
            },
            (None, Topology::Split) => {
                error(&mut errors, INTERNAL_PORT, "is required");
                None
            }
            (None, Topology::AllInOne) => Some(None),
        };
        let direct_login_allowed = match raw(vars, DIRECT_LOGIN_ALLOWED) {
            None | Some("false") => Some(false),
            Some("true") => Some(true),
            Some(_) => {
                error(&mut errors, DIRECT_LOGIN_ALLOWED, "must be true or false");
                None
            }
        };
        match (issuer, keys, hash_key, core_url, internal_port, direct_login_allowed) {
            (
                Some(issuer),
                Some(keys),
                Some(hash_key),
                Some(core_url),
                Some(internal_port),
                Some(direct_login_allowed),
            ) if errors.is_empty() => Ok(Self {
                issuer,
                keys: Arc::new(keys),
                hash_key: Secret::new(hash_key),
                core_url,
                internal_port,
                direct_login_allowed,
            }),
            _ => Err(ConfigErrors(errors)),
        }
    }
}

/// Reads both configs of `kn-identity serve` from the process environment: `kn_config`'s from
/// every variable but this crate's, then this crate's. Every problem of both is printed, one
/// line each, never a value; exit `78`.
pub fn read_split() -> Result<(Bootstrap, IdentityConfig), ExitCode> {
    let (ours, rest) = split_vars(env_vars());
    let bootstrap = Bootstrap::from_vars(rest);
    let port = bootstrap.as_ref().map_or(8080, |b| b.server_port);
    let identity = IdentityConfig::from_vars(&ours, Topology::Split, port, None);
    match (bootstrap, identity) {
        (Ok(b), Ok(i)) => Ok((b, i)),
        (b, i) => {
            for errors in [b.err(), i.err()].into_iter().flatten() {
                for line in errors.to_string().lines() {
                    eprintln!("config error: {line}");
                }
            }
            Err(ExitCode::from(EXIT_CONFIG))
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::keys::testing::jwk_set;

    fn vars(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    fn base_vars() -> Vec<(&'static str, String)> {
        vec![
            (ISSUER_URI, "https://auth.example.test".to_owned()),
            (JWK_SET, jwk_set()),
            (HASH_KEY, URL_SAFE_NO_PAD.encode([7_u8; 32])),
            (CORE_URL, "http://core.internal:8080".to_owned()),
            (INTERNAL_PORT, "8081".to_owned()),
        ]
    }

    fn read(pairs: Vec<(&'static str, String)>, topology: Topology) -> Result<IdentityConfig, ConfigErrors> {
        let map = pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
        IdentityConfig::from_vars(&map, topology, 8080, Some(Url::parse("http://127.0.0.1:8080").unwrap()))
    }

    fn problems(result: Result<IdentityConfig, ConfigErrors>) -> Vec<String> {
        result.unwrap_err().0.into_iter().map(|e| e.variable).collect()
    }

    #[test]
    fn issuer_base_rules() {
        for ok in [
            "https://auth.example.test",
            "https://example.test/auth",
            "http://localhost:8080",
            "http://app.localhost:5173/auth",
            "http://127.0.0.1:9000",
            "http://[::1]:9000",
        ] {
            assert!(IssuerBase::parse(ok).is_ok(), "{ok}");
        }
        for bad in [
            "auth.example.test",
            "http://auth.example.test",
            "https://auth.example.test/",
            "https://auth.example.test?x=1",
            "https://auth.example.test#f",
            "https://user@auth.example.test",
            "ftp://auth.example.test",
        ] {
            assert!(IssuerBase::parse(bad).is_err(), "{bad}");
        }
        let base = IssuerBase::parse("https://example.test/auth").unwrap();
        assert_eq!(base.path(), "/auth");
        assert_eq!(base.origin(), "https://example.test");
        assert_eq!(base.tenant_issuer("acme"), "https://example.test/auth/acme");
        assert!(base.is_secure());
        assert_eq!(IssuerBase::parse("http://localhost:8080").unwrap().path(), "");
    }

    #[test]
    fn a_valid_split_config_reads() {
        let config = read(base_vars(), Topology::Split).unwrap();
        assert_eq!(config.internal_port, Some(8081));
        assert!(!config.direct_login_allowed);
    }

    #[test]
    fn a_missing_hash_key_refuses_to_start() {
        let pairs = base_vars().into_iter().filter(|(k, _)| *k != HASH_KEY).collect();
        assert_eq!(problems(read(pairs, Topology::Split)), [HASH_KEY]);
    }

    #[test]
    fn a_hash_key_under_32_bytes_refuses_to_start() {
        let mut pairs = base_vars();
        pairs.retain(|(k, _)| *k != HASH_KEY);
        pairs.push((HASH_KEY, URL_SAFE_NO_PAD.encode([7_u8; 31])));
        assert_eq!(problems(read(pairs, Topology::Split)), [HASH_KEY]);
    }

    /// Spec p1/09a §6, Internal key route: `KN_IDENTITY_INTERNAL_PORT` is required in the split
    /// topology and must differ from `SERVER_PORT`.
    #[test]
    fn internal_port_required_in_split_and_distinct() {
        let without: Vec<_> = base_vars().into_iter().filter(|(k, _)| *k != INTERNAL_PORT).collect();
        assert_eq!(problems(read(without.clone(), Topology::Split)), [INTERNAL_PORT]);
        assert_eq!(read(without, Topology::AllInOne).unwrap().internal_port, None);
        let mut same = base_vars();
        same.retain(|(k, _)| *k != INTERNAL_PORT);
        same.push((INTERNAL_PORT, "8080".to_owned()));
        assert_eq!(problems(read(same, Topology::Split)), [INTERNAL_PORT]);
    }

    #[test]
    fn errors_never_print_values() {
        let mut pairs = base_vars();
        pairs.retain(|(k, _)| *k != JWK_SET && *k != HASH_KEY);
        pairs.push((
            JWK_SET,
            "{\"keys\":[{\"kty\":\"oct\",\"k\":\"c2VjcmV0LXZhbHVl\"}]}".to_owned(),
        ));
        pairs.push((HASH_KEY, "c2VjcmV0LXZhbHVl".to_owned()));
        let text = read(pairs, Topology::Split).unwrap_err().to_string();
        assert!(!text.contains("c2VjcmV0LXZhbHVl"), "{text}");
    }

    #[test]
    fn split_keeps_identity_names_away_from_kn_config() {
        let (ours, rest) = split_vars(vars(&[(HASH_KEY, "x"), ("KN_INTERNAL_TOKEN", "y"), (JWK_SET, "z")]));
        assert_eq!(ours.keys().collect::<Vec<_>>(), [JWK_SET, HASH_KEY]);
        assert_eq!(rest.keys().collect::<Vec<_>>(), ["KN_INTERNAL_TOKEN"]);
    }

    #[test]
    fn direct_login_opt_in_is_a_boolean() {
        let mut pairs = base_vars();
        pairs.push((DIRECT_LOGIN_ALLOWED, "yes".to_owned()));
        assert_eq!(problems(read(pairs, Topology::Split)), [DIRECT_LOGIN_ALLOWED]);
    }
}
