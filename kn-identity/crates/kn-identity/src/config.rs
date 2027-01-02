//! kn-identity's bootstrap values (spec p1/09a → Bootstrap config): the issuer base, the key
//! set, the client-secret hash key, core's address (also the port broker's, spec p4/07 C25), the internal listener's port and the
//! direct-login opt-in, plus the values `kn bootstrap` reads.
//!
//! Every value is checked up front and every problem is reported together, one line per
//! variable, never with the value (exit `78`). [`VARS`] declares every variable this crate reads
//! (spec p1/09a §9 item 1): `kn_config`'s readers refuse a `KN_*` variable they do not know, so a
//! binary that runs kn-identity passes `&[VARS]` to them (`Bootstrap::from_env_with`,
//! `DatabaseBootstrap::from_env_with`, kn-core's `migrate::run_with` and operator commands),
//! and this crate reads its own values from the same environment ([`IdentityConfig::from_env`]).

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::process::ExitCode;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use kn_config::{Bootstrap, ConfigError, ConfigErrors, EXIT_CONFIG, Secret, ServiceVars, VarSpec};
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
/// `kn bootstrap`: the password above is the well-known one of a local stack (kn-dev spec
/// ops/dev-quickstart C1): stored loopback-only, without a forced change.
pub const BOOTSTRAP_LOCAL_PASSWORD: &str = "KN_BOOTSTRAP_LOCAL_PASSWORD";
/// `kn bootstrap`: the platform's own address, written as `platform.public-base-url` (kn-dev spec
/// ops/dev-quickstart C4).
pub const BOOTSTRAP_APP_URL: &str = "KN_BOOTSTRAP_APP_URL";

/// CA certificates the federation client trusts besides the webpki roots, for the token request
/// and the JWKS fetch (kn-dev spec p5/06 C8): kn-egress's declaration, the one kn-core and
/// kn-notify read.
pub const EXTRA_CA_FILE: &str = kn_egress::EXTRA_CA_VAR.name;
/// The retired encryption keys a sealed TOTP seed may still name (kn-dev spec p5/05 C5): core's
/// field-key variable, read the same way (comma-separated, each Base64 of 32 bytes, at most 4).
pub const ENCRYPTION_KEY_PREVIOUS: &str = "KELTA_ENCRYPTION_KEY_PREVIOUS";
/// The most entries of [`ENCRYPTION_KEY_PREVIOUS`] (core's limit).
pub const MAX_PREVIOUS_KEYS: usize = 4;

/// Every variable this crate reads, `serve`'s and `kn bootstrap`'s, as data (spec p1/09a §9 item
/// 1). `required` and `default` describe `serve` in the split topology; the format says where
/// another command or topology differs. A binary that runs kn-identity passes `&[VARS]` to
/// `kn_config`'s readers, which then accept these names and still refuse every other unknown
/// `KN_*` variable.
pub const VARS: ServiceVars = ServiceVars {
    service: "kn-identity",
    vars: &[
        VarSpec {
            name: ISSUER_URI,
            required: true,
            default: None,
            secret: false,
            format: "absolute https:// URL (http:// only on a loopback host), a path allowed; no trailing slash, userinfo, query or fragment",
        },
        VarSpec {
            name: JWK_SET,
            required: true,
            default: None,
            secret: true,
            format: "JSON Web Key Set of RSA private keys; the first signs",
        },
        VarSpec {
            name: HASH_KEY,
            required: true,
            default: None,
            secret: true,
            format: "base64url, at least 32 bytes",
        },
        VarSpec {
            name: CORE_URL,
            required: true,
            default: None,
            secret: false,
            format: "http:// or https:// URL; in kn, unset = core's loopback listener",
        },
        VarSpec {
            name: INTERNAL_PORT,
            required: true,
            default: None,
            secret: false,
            format: "integer 1-65535, not SERVER_PORT; in kn, unset = no separate internal listener",
        },
        VarSpec {
            name: DIRECT_LOGIN_ALLOWED,
            required: false,
            default: Some("false"),
            secret: false,
            format: "true or false; true only on a test stack",
        },
        VarSpec {
            name: BOOTSTRAP_TENANT_SLUG,
            required: false,
            default: None,
            secret: false,
            format: "tenant slug; required by kn bootstrap",
        },
        VarSpec {
            name: BOOTSTRAP_TENANT_NAME,
            required: false,
            default: None,
            secret: false,
            format: "text; required by kn bootstrap",
        },
        VarSpec {
            name: BOOTSTRAP_ADMIN_EMAIL,
            required: false,
            default: None,
            secret: false,
            format: "email address; required by kn bootstrap",
        },
        VarSpec {
            name: BOOTSTRAP_ADMIN_PASSWORD,
            required: false,
            default: None,
            secret: true,
            format: "text, read once by kn bootstrap; unset = a claim link instead",
        },
        VarSpec {
            name: BOOTSTRAP_LOCAL_PASSWORD,
            required: false,
            default: Some("false"),
            secret: false,
            format: "true or false; true only on a local stack, whose issuer is a loopback address",
        },
        VarSpec {
            name: BOOTSTRAP_APP_URL,
            required: false,
            default: None,
            secret: false,
            format: "https:// URL (http:// only on a loopback host), no trailing slash; read by kn bootstrap",
        },
        kn_egress::EXTRA_CA_VAR,
        VarSpec {
            name: ENCRYPTION_KEY_PREVIOUS,
            required: false,
            default: None,
            secret: true,
            format: "comma-separated Base64 of 32 bytes each, at most 4; the keys a TOTP seed may still be sealed with",
        },
    ],
};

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

    /// Whether the base's host is this computer's own ([`is_loopback_host`]).
    pub fn is_loopback(&self) -> bool {
        is_loopback_host(&self.url)
    }

    /// Whether `host`, a request's `Host` (`host` or `host:port`), is the base's own host and port.
    /// A spelling that is more than an authority never is.
    pub fn is_own_host(&self, host: &str) -> bool {
        !host.contains(['/', '\\', '?', '#', '@'])
            && !host.contains(|c: char| c.is_whitespace() || c.is_control())
            && Url::parse(&format!("{}://{host}", self.url.scheme())).is_ok_and(|u| u.origin() == self.url.origin())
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
    /// `KN_CORE_URL`; in the all-in-one binary `main()` sets core's loopback address. Its
    /// `/internal/**` routes are the settings, tenants and users kn-identity reads, and the port
    /// broker its mail goes through (`POST /internal/port-calls`, spec p4/07 C25).
    pub core_url: Url,
    /// `KN_IDENTITY_INTERNAL_PORT`; `None` runs no internal listener (all-in-one only).
    pub internal_port: Option<u16>,
    /// `KN_IDENTITY_DIRECT_LOGIN_ALLOWED`.
    pub direct_login_allowed: bool,
    /// The federation client's TLS trust (spec p5/06 C8): the webpki roots plus
    /// `KN_TLS_EXTRA_CA_FILE`, read once here.
    pub egress_roots: Arc<kn_egress::Roots>,
    /// `KELTA_ENCRYPTION_KEY_PREVIOUS`, decoded (kn-dev spec p5/05 C5).
    pub previous_keys: Vec<Secret<[u8; 32]>>,
}

impl std::fmt::Debug for IdentityConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IdentityConfig")
            .field("issuer", &self.issuer.as_str())
            .field("kid", &self.keys.kid())
            .field("core_url", &self.core_url.as_str())
            .field("internal_port", &self.internal_port)
            .field("direct_login_allowed", &self.direct_login_allowed)
            .field("egress_extra_roots", &self.egress_roots.extra().len())
            .finish_non_exhaustive()
    }
}

/// The process environment as UTF-8 pairs. A variable that is not UTF-8 is dropped here; `kn_config`
/// reports one of its own, and [`IdentityConfig::from_env`] one of [`VARS`].
pub fn env_vars() -> Vec<(String, String)> {
    std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}

/// The names of [`VARS`] whose value in the process environment is not UTF-8.
fn not_utf8() -> Vec<ConfigError> {
    std::env::vars_os()
        .filter_map(|(k, v)| {
            let name = k.into_string().ok()?;
            let declared = VARS.vars.iter().any(|var| var.name == name);
            (declared && v.into_string().is_err()).then(|| ConfigError {
                variable: name,
                problem: "is not valid UTF-8".to_owned(),
            })
        })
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

/// Decodes `KELTA_ENCRYPTION_KEY_PREVIOUS`: blank is none; else comma-separated entries, each
/// Base64 of 32 bytes, at most [`MAX_PREVIOUS_KEYS`]. A problem names the entry, never a value.
pub fn parse_previous_keys(value: &str) -> Result<Vec<Secret<[u8; 32]>>, String> {
    if value.trim().is_empty() {
        return Ok(Vec::new());
    }
    let entries: Vec<&str> = value.split(',').collect();
    if entries.len() > MAX_PREVIOUS_KEYS {
        return Err(format!("holds more than {MAX_PREVIOUS_KEYS} keys"));
    }
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            base64::engine::general_purpose::STANDARD
                .decode(entry.trim())
                .ok()
                .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                .map(Secret::new)
                .ok_or_else(|| format!("entry {} is not Base64 of 32 bytes", index + 1))
        })
        .collect()
}

/// Reads `KELTA_ENCRYPTION_KEY_PREVIOUS` alone (`kn identity-mfa-rewrap`).
pub fn previous_keys_from(vars: &BTreeMap<String, String>) -> Result<Vec<Secret<[u8; 32]>>, ConfigErrors> {
    parse_previous_keys(raw(vars, ENCRYPTION_KEY_PREVIOUS).unwrap_or_default()).map_err(|problem| {
        ConfigErrors(vec![ConfigError {
            variable: ENCRYPTION_KEY_PREVIOUS.to_owned(),
            problem,
        }])
    })
}

/// Reads `KELTA_ENCRYPTION_KEY` alone (`kn identity-mfa-rewrap`): Base64 of 32 bytes, as
/// `kn_config::Bootstrap` reads it. A problem never shows the value.
pub fn encryption_key_from(vars: &BTreeMap<String, String>) -> Result<Secret<[u8; 32]>, ConfigErrors> {
    const NAME: &str = "KELTA_ENCRYPTION_KEY";
    let problem = match raw(vars, NAME) {
        None => "is required".to_owned(),
        Some(value) if value.contains(',') => "must be Base64 of 32 bytes".to_owned(),
        Some(value) => match parse_previous_keys(value) {
            Ok(mut keys) if keys.len() == 1 => return Ok(keys.remove(0)),
            _ => "must be Base64 of 32 bytes".to_owned(),
        },
    };
    Err(ConfigErrors(vec![ConfigError {
        variable: NAME.to_owned(),
        problem,
    }]))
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
    /// [`IdentityConfig::from_vars`] on the process environment; a variable of [`VARS`] that is
    /// not UTF-8 is reported as such, in place of any other problem of that variable.
    pub fn from_env(topology: Topology, server_port: u16, core_loopback: Option<Url>) -> Result<Self, ConfigErrors> {
        let vars: BTreeMap<String, String> = env_vars().into_iter().collect();
        let encoding = not_utf8();
        match Self::from_vars(&vars, topology, server_port, core_loopback) {
            Ok(config) if encoding.is_empty() => Ok(config),
            Ok(_) => Err(ConfigErrors(encoding)),
            Err(ConfigErrors(mut errors)) => {
                errors.retain(|e| !encoding.iter().any(|bad| bad.variable == e.variable));
                errors.extend(encoding);
                Err(ConfigErrors(errors))
            }
        }
    }

    /// Checks this crate's variables for `serve`, reading only the names of [`VARS`] from `vars`
    /// (the whole environment may be passed). `server_port` is `SERVER_PORT` (the internal port
    /// must differ from it); `core_loopback` is the address `main()` wires in the all-in-one
    /// binary.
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
        let path = raw(vars, EXTRA_CA_FILE)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(std::path::Path::new);
        let egress_roots = match kn_egress::Roots::from_file(path) {
            Ok(roots) => Some(roots),
            Err(e) => {
                let problem = match e {
                    kn_egress::RootsError::Read { .. } => "the file cannot be read",
                    kn_egress::RootsError::Invalid { .. } => "the file holds no usable CA certificate (PEM)",
                };
                error(&mut errors, EXTRA_CA_FILE, problem);
                None
            }
        };
        let previous_keys = match parse_previous_keys(raw(vars, ENCRYPTION_KEY_PREVIOUS).unwrap_or_default()) {
            Ok(keys) => keys,
            Err(problem) => {
                error(&mut errors, ENCRYPTION_KEY_PREVIOUS, problem);
                Vec::new()
            }
        };
        match (
            issuer,
            keys,
            hash_key,
            core_url,
            internal_port,
            direct_login_allowed,
            egress_roots,
        ) {
            (
                Some(issuer),
                Some(keys),
                Some(hash_key),
                Some(core_url),
                Some(internal_port),
                Some(direct_login_allowed),
                Some(egress_roots),
            ) if errors.is_empty() => Ok(Self {
                issuer,
                keys: Arc::new(keys),
                hash_key: Secret::new(hash_key),
                core_url,
                internal_port,
                direct_login_allowed,
                egress_roots: Arc::new(egress_roots),
                previous_keys,
            }),
            _ => Err(ConfigErrors(errors)),
        }
    }
}

/// Reads both configs of `kn-identity serve` from the process environment: `kn_config`'s, which
/// accepts the names of [`VARS`], then this crate's. Every problem of both is printed, one line
/// each, never a value; exit `78`.
pub fn read_split() -> Result<(Bootstrap, IdentityConfig), ExitCode> {
    let bootstrap = Bootstrap::from_env_with(&[VARS]);
    let port = bootstrap.as_ref().map_or(8080, |b| b.server_port);
    let identity = IdentityConfig::from_env(Topology::Split, port, None);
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

    /// A whole split environment: `kn_config`'s variables and this crate's.
    fn full_env() -> BTreeMap<String, String> {
        let key = kn_service::assertion::testing::TestSigner::new().public_key_pem();
        let mut all = vec![
            ("DATABASE_URL", "postgres://kelta@127.0.0.1:1/kelta".to_owned()),
            ("NATS_URL", "nats://127.0.0.1:1".to_owned()),
            (
                "KELTA_ENCRYPTION_KEY",
                "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=".to_owned(),
            ),
            ("KN_INTERNAL_TOKEN", crate::testing::INTERNAL_TOKEN.to_owned()),
            ("KN_ASSERTION_PUBLIC_KEYS", key),
        ];
        all.extend(base_vars());
        all.push((DIRECT_LOGIN_ALLOWED, "false".to_owned()));
        all.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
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

    /// Spec p4/07 C25, C30: kn-identity no longer reads kn-notify's address. Mail goes through
    /// core's broker at `KN_CORE_URL`, so `KN_NOTIFY_INTERNAL_URL` is an undeclared `KN_*` name
    /// that kn-config refuses (exit `78`), in either topology.
    #[test]
    fn notify_internal_url_is_not_declared_and_is_refused() {
        assert!(VARS.vars.iter().all(|var| var.name != "KN_NOTIFY_INTERNAL_URL"));
        let mut map = full_env();
        assert!(IdentityConfig::from_vars(&map, Topology::Split, 8080, None).is_ok());
        map.insert(
            "KN_NOTIFY_INTERNAL_URL".to_owned(),
            "http://notify.internal:8081".to_owned(),
        );
        let refused: Vec<String> = Bootstrap::from_vars_with(map, &[VARS])
            .unwrap_err()
            .0
            .into_iter()
            .map(|e| e.variable)
            .collect();
        assert_eq!(refused, ["KN_NOTIFY_INTERNAL_URL"]);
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

    /// Spec p1/09a §9 item 1: the declaration passes kn-config's checks, lists every name this
    /// crate reads once, and marks exactly the secrets.
    #[test]
    fn a_bad_previous_key_names_the_variable_never_the_value() {
        let mut vars = full_env();
        vars.insert(ENCRYPTION_KEY_PREVIOUS.to_owned(), "not-base64!".to_owned());
        let errors = IdentityConfig::from_vars(&vars, Topology::Split, 8080, None).unwrap_err();
        assert_eq!(errors.0.len(), 1);
        assert_eq!(errors.0[0].variable, ENCRYPTION_KEY_PREVIOUS);
        assert!(!errors.0[0].problem.contains("not-base64"));
        vars.insert(
            ENCRYPTION_KEY_PREVIOUS.to_owned(),
            "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=, AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=".to_owned(),
        );
        let config = IdentityConfig::from_vars(&vars, Topology::Split, 8080, None).unwrap();
        assert_eq!(config.previous_keys.len(), 2);
        assert!(!format!("{config:?}").contains("AAEC"));
    }

    #[test]
    fn the_declaration_lists_every_variable() {
        assert_eq!(kn_config::check_declared(&[VARS]), Vec::<String>::new());
        let names: Vec<&str> = VARS.vars.iter().map(|v| v.name).collect();
        assert_eq!(
            names,
            [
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
                BOOTSTRAP_LOCAL_PASSWORD,
                BOOTSTRAP_APP_URL,
                EXTRA_CA_FILE,
                ENCRYPTION_KEY_PREVIOUS,
            ]
        );
        let secrets: Vec<&str> = VARS.vars.iter().filter(|v| v.secret).map(|v| v.name).collect();
        assert_eq!(
            secrets,
            [JWK_SET, HASH_KEY, BOOTSTRAP_ADMIN_PASSWORD, ENCRYPTION_KEY_PREVIOUS]
        );
        let required: Vec<&str> = VARS.vars.iter().filter(|v| v.required).map(|v| v.name).collect();
        assert_eq!(required, [ISSUER_URI, JWK_SET, HASH_KEY, CORE_URL, INTERNAL_PORT]);
        // Each required name is refused when missing, as the declaration says.
        for name in required {
            let pairs = base_vars().into_iter().filter(|(k, _)| *k != name).collect();
            assert_eq!(problems(read(pairs, Topology::Split)), [name]);
        }
    }

    /// `kn_config` reads the whole environment next to this crate: with `&[VARS]` it accepts the
    /// declared names and still refuses any other unknown `KN_*` variable; without it, it refuses
    /// the declared `KN_*` names. This crate reads its values from the same map.
    #[test]
    fn kn_config_accepts_only_the_declared_names() {
        let map = full_env();
        assert!(Bootstrap::from_vars_with(map.clone(), &[VARS]).is_ok());
        assert!(IdentityConfig::from_vars(&map, Topology::Split, 8080, None).is_ok());
        let undeclared: Vec<String> = Bootstrap::from_vars(map.clone())
            .unwrap_err()
            .0
            .into_iter()
            .map(|e| e.variable)
            .collect();
        assert_eq!(undeclared, [CORE_URL, DIRECT_LOGIN_ALLOWED, HASH_KEY, INTERNAL_PORT]);
        let mut typo = map;
        typo.insert("KN_IDENTITY_HASH_KEYS".to_owned(), "x".to_owned());
        let refused: Vec<String> = Bootstrap::from_vars_with(typo, &[VARS])
            .unwrap_err()
            .0
            .into_iter()
            .map(|e| e.variable)
            .collect();
        assert_eq!(refused, ["KN_IDENTITY_HASH_KEYS"]);
    }

    #[test]
    fn direct_login_opt_in_is_a_boolean() {
        let mut pairs = base_vars();
        pairs.push((DIRECT_LOGIN_ALLOWED, "yes".to_owned()));
        assert_eq!(problems(read(pairs, Topology::Split)), [DIRECT_LOGIN_ALLOWED]);
    }

    /// The child of [`environment_readers_accept_the_declared_variables`].
    const CHILD: &str = "IDENTITY_CONFIG_TEST_CHILD";

    fn run_child(
        env: &BTreeMap<String, String>,
        mode: &str,
        extra: Option<(&str, &std::ffi::OsStr)>,
    ) -> std::process::Output {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "config::tests::environment_child",
                "--ignored",
                "--nocapture",
            ])
            .env_clear()
            .envs(env)
            .env(CHILD, mode);
        if let Some((name, value)) = extra {
            child.env(name, value);
        }
        child.output().unwrap()
    }

    /// Spec p1/09a §9 item 1, on the process environment (a child process: the environment
    /// cannot be set in this one): `read_split` and `kn-identity migrate` start with this crate's
    /// variables next to `kn_config`'s, and a declared variable that is not UTF-8 is reported by
    /// name.
    #[test]
    fn environment_readers_accept_the_declared_variables() {
        let env = full_env();
        let out = run_child(&env, "accepted", None);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let bytes = [0x66, 0x6f, 0x80, 0x6f];
        let invalid = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(&bytes);
        let mut without = env;
        without.remove(CORE_URL);
        let out = run_child(&without, "not-utf8", Some((CORE_URL, invalid)));
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    #[ignore = "run by environment_readers_accept_the_declared_variables in a child process"]
    fn environment_child() {
        match std::env::var(CHILD).as_deref() {
            Ok("accepted") => {
                let (bootstrap, identity) = read_split().unwrap();
                assert_eq!(identity.internal_port, Some(8081));
                assert_eq!(bootstrap.server_port, 8080);
                // Past the config read: the database at port 1 refuses, which is exit 1, not 78.
                assert_eq!(crate::migrate::main(), ExitCode::FAILURE);
                assert!(kn_config::DatabaseBootstrap::from_env().is_err(), "undeclared, refused");
            }
            Ok("not-utf8") => {
                let errors = IdentityConfig::from_env(Topology::Split, 8080, None).unwrap_err();
                let named: Vec<(String, String)> = errors.0.into_iter().map(|e| (e.variable, e.problem)).collect();
                assert_eq!(named, [(CORE_URL.to_owned(), "is not valid UTF-8".to_owned())]);
            }
            _ => {}
        }
    }
}
