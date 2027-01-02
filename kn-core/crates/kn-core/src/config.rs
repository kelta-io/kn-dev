//! kn-core's one bootstrap value outside `kn_config::Bootstrap` (spec p1/10 Q7, spec p1/06 C6):
//! the optional issuer base `KELTA_AUTH_ISSUER_URI`. Core reads it only for the first segment of
//! its path, which the edge serves (base `issuer`) and so no tenant slug may take
//! ([`crate::tenancy::CoreSegments`]). `kn_config::Bootstrap` ignores a variable outside `KN_*`
//! that it does not list, so this crate parses it itself, with spec p1/09a's rules (kn-identity's
//! `IssuerBase`). `serve` and `migrate` read it; unset or blank, nothing is added. A malformed
//! value is a config error (exit `78`) that names the variable, never the value.
//!
//! [`VARS`] declares kn-core's own `KN_*` names (kn-config `ServiceVars`, spec p3/05 C22):
//! `KN_TLS_EXTRA_CA_FILE`, the extra CA certificates core's outbound TLS trusts beside the webpki
//! roots, read once into [`kn_egress::Roots`] ([`egress_roots_from_env`]), and the optional
//! `KN_NATIVE_MODULE_URLS`, where each native module is reached (kn-dev spec p4/07 C16;
//! [`native_modules_from_env`]). Both go to `service()` in one [`Outbound`]. A binary that embeds
//! core (the all-in-one `kn`) adds [`VARS`] to its declared names and hands core its loopback
//! listener as each native module's address instead. No name here names a module (rule 0).

/// The push services browsers enroll at, and their bootstrap value (kn-dev spec p6/14 R12, R16).
pub use core_vault::web_push::provider::{Providers as WebPushProviders, STANDIN_VAR as WEB_PUSH_STANDIN_VAR};
use std::env::VarError;
use std::net::IpAddr;

pub use core_protection::FieldKeys;
use core_protection::parse_previous;
use kn_config::{ConfigError, ConfigErrors, ServiceVars};
pub use kn_egress::Roots as EgressRoots;
use url::Url;

/// Keys that only open (spec p2/21 Annex C): comma-separated Base64 of 32 bytes each, at most 4.
pub const PREVIOUS_KEYS: &str = "KELTA_ENCRYPTION_KEY_PREVIOUS";

/// The issuer base: each tenant's issuer is `{issuer base}/{slug}` (spec p1/09a).
pub const ISSUER_URI: &str = "KELTA_AUTH_ISSUER_URI";

/// kn-core's declared `KN_*` variables (spec p3/05 C22): `KN_TLS_EXTRA_CA_FILE`
/// ([`kn_egress::EXTRA_CA_VAR`]). `serve` and every operator command of the `kn-core` binary
/// accept them; the all-in-one `kn` lists them in its `DECLARED_VARS`.
pub const VARS: ServiceVars = ServiceVars {
    service: "kn-core",
    vars: &[
        kn_egress::EXTRA_CA_VAR,
        NATIVE_MODULE_URLS_VAR,
        IDENTITY_INTERNAL_URL_VAR,
        WASM_POOL_SLOTS_VAR,
        WASM_THREADS_VAR,
        WASM_COMPILE_THREADS_VAR,
        WASM_MEMORY_MIB_VAR,
        RENDER_SLOTS_VAR,
        PREVIEW_SLOTS_VAR,
        RENDER_MEMORY_MIB_VAR,
        SCRIPT_SLOTS_VAR,
        ACME_CA_FILE_VAR,
        KEY_PROVIDER_VAR,
        KMS_ENDPOINT_VAR,
        KMS_TOKEN_VAR,
        KMS_CA_FILE_VAR,
        ANALYTICS_REPLICA_URL_VAR,
        WEB_PUSH_STANDIN_VAR,
    ],
};

/// `KN_ANALYTICS_REPLICA_URL` (kn-dev spec p10/17 R34): the platform's own read-only monitor login on
/// the analytics replica.
pub const ANALYTICS_REPLICA_URL: &str = "KN_ANALYTICS_REPLICA_URL";

/// [`ANALYTICS_REPLICA_URL`]: optional; unset, the health job publishes no replica lag. A secret.
pub const ANALYTICS_REPLICA_URL_VAR: kn_config::VarSpec = kn_config::VarSpec {
    name: ANALYTICS_REPLICA_URL,
    required: false,
    secret: true,
    default: None,
    format: "PostgreSQL connection string of the platform's read-only monitor login on the replica; it needs no tenant data",
};

/// `KN_KEY_PROVIDER` (spec p10/18 R14): `local` (the key ring wraps data keys) or `kms`.
pub const KEY_PROVIDER_VAR: kn_config::VarSpec = kn_config::VarSpec {
    name: "KN_KEY_PROVIDER",
    required: false,
    secret: false,
    default: Some("local"),
    format: "local or kms: the key provider that wraps data keys",
};
/// `KN_KMS_ENDPOINT`: the KMS adapter's URL.
pub const KMS_ENDPOINT_VAR: kn_config::VarSpec = kn_config::VarSpec {
    name: "KN_KMS_ENDPOINT",
    required: false,
    secret: false,
    default: None,
    format: "https URL (http only to a loopback host) of the KMS adapter; required with kms",
};
/// `KN_KMS_TOKEN`: the adapter's bearer token.
pub const KMS_TOKEN_VAR: kn_config::VarSpec = kn_config::VarSpec {
    name: "KN_KMS_TOKEN",
    required: false,
    secret: true,
    default: None,
    format: "bearer token for the KMS adapter; required with kms",
};
/// `KN_KMS_CA_FILE`: extra CA certificates for the adapter's TLS.
pub const KMS_CA_FILE_VAR: kn_config::VarSpec = kn_config::VarSpec {
    name: "KN_KMS_CA_FILE",
    required: false,
    secret: false,
    default: None,
    format: "PEM file of extra CA certificates for the KMS adapter's TLS",
};

/// `KN_WASM_POOL_SLOTS` (kn-dev spec p4/11 → Limits, Bootstrap): instances one process runs at
/// once. Fixed when the engine is built (rule 6).
pub const WASM_POOL_SLOTS: &str = "KN_WASM_POOL_SLOTS";
/// `KN_WASM_THREADS`: the guest runtime's worker threads.
pub const WASM_THREADS: &str = "KN_WASM_THREADS";
/// `KN_WASM_COMPILE_THREADS`: the compile pool's threads.
pub const WASM_COMPILE_THREADS: &str = "KN_WASM_COMPILE_THREADS";
/// `KN_WASM_MEMORY_MIB`: the memory of all stores running at once in the process.
pub const WASM_MEMORY_MIB: &str = "KN_WASM_MEMORY_MIB";

/// [`WASM_POOL_SLOTS`].
pub const WASM_POOL_SLOTS_VAR: kn_config::VarSpec = kn_config::VarSpec {
    name: WASM_POOL_SLOTS,
    required: false,
    secret: false,
    default: Some("64"),
    format: "integer 1 to 1024: wasm instances one process runs at once",
};
/// [`WASM_THREADS`].
pub const WASM_THREADS_VAR: kn_config::VarSpec = kn_config::VarSpec {
    name: WASM_THREADS,
    required: false,
    secret: false,
    default: Some("2"),
    format: "integer 1 to 64: the wasm guest runtime's worker threads",
};
/// [`WASM_COMPILE_THREADS`].
pub const WASM_COMPILE_THREADS_VAR: kn_config::VarSpec = kn_config::VarSpec {
    name: WASM_COMPILE_THREADS,
    required: false,
    secret: false,
    default: Some("1"),
    format: "integer 1 to 16: the wasm compile pool's threads",
};
/// [`WASM_MEMORY_MIB`].
pub const WASM_MEMORY_MIB_VAR: kn_config::VarSpec = kn_config::VarSpec {
    name: WASM_MEMORY_MIB,
    required: false,
    secret: false,
    default: Some("2048"),
    format: "integer 64 to 65536: MiB of memory of all wasm stores running at once",
};

/// `KN_RENDER_SLOTS` (kn-dev spec p6/12 C21): document generations one process runs at once,
/// beside the write hooks' pool slots. Fixed when the engine is built (rule 6).
pub const RENDER_SLOTS: &str = "KN_RENDER_SLOTS";
/// `KN_PREVIEW_SLOTS`: document previews one process runs at once.
pub const PREVIEW_SLOTS: &str = "KN_PREVIEW_SLOTS";
/// `KN_RENDER_MEMORY_MIB`: the memory of all renders running at once in the process.
pub const RENDER_MEMORY_MIB: &str = "KN_RENDER_MEMORY_MIB";

/// [`RENDER_SLOTS`].
pub const RENDER_SLOTS_VAR: kn_config::VarSpec = kn_config::VarSpec {
    name: RENDER_SLOTS,
    required: false,
    secret: false,
    default: Some("2"),
    format: "integer 2 to 8: document renders one process runs at once",
};
/// [`PREVIEW_SLOTS`].
pub const PREVIEW_SLOTS_VAR: kn_config::VarSpec = kn_config::VarSpec {
    name: PREVIEW_SLOTS,
    required: false,
    secret: false,
    default: Some("2"),
    format: "integer 2 to 4: document previews one process runs at once",
};
/// [`RENDER_MEMORY_MIB`].
pub const RENDER_MEMORY_MIB_VAR: kn_config::VarSpec = kn_config::VarSpec {
    name: RENDER_MEMORY_MIB,
    required: false,
    secret: false,
    default: Some("2048"),
    format: "integer 512 to 16384: MiB of memory of all document renders running at once",
};

/// `KN_SCRIPT_SLOTS` (kn-dev spec p8/42 R14): flow scripts one process runs at once, beside the
/// write hooks' pool slots. Fixed when the engine is built (rule 6).
pub const SCRIPT_SLOTS: &str = "KN_SCRIPT_SLOTS";
/// [`SCRIPT_SLOTS`].
pub const SCRIPT_SLOTS_VAR: kn_config::VarSpec = kn_config::VarSpec {
    name: SCRIPT_SLOTS,
    required: false,
    secret: false,
    default: Some("8"),
    format: "integer 2 to 64: flow scripts one process runs at once",
};

/// The sandbox's bootstrap values from `lookup` (a variable's value; `None` when unset; blank is
/// unset): each an integer in its range, else its default. A value out of range refuses to start
/// (`78`). The problem names the variable and its range, never more.
pub fn wasm_bootstrap_from(lookup: impl Fn(&str) -> Option<String>) -> Result<core_wasm::Bootstrap, ConfigErrors> {
    let defaults = core_wasm::Bootstrap::default();
    let mut problems = Vec::new();
    let mut read = |spec: &kn_config::VarSpec, fallback: u64| -> u64 {
        match lookup(spec.name).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()) {
            None => fallback,
            Some(value) => value.parse::<u64>().unwrap_or_else(|_| {
                problems.push(ConfigError {
                    variable: spec.name.to_owned(),
                    problem: format!("must be an {}", spec.format),
                });
                fallback
            }),
        }
    };
    let bootstrap = core_wasm::Bootstrap {
        pool_slots: u32::try_from(read(&WASM_POOL_SLOTS_VAR, u64::from(defaults.pool_slots))).unwrap_or(u32::MAX),
        threads: usize::try_from(read(&WASM_THREADS_VAR, defaults.threads as u64)).unwrap_or(usize::MAX),
        compile_threads: usize::try_from(read(&WASM_COMPILE_THREADS_VAR, defaults.compile_threads as u64))
            .unwrap_or(usize::MAX),
        memory_mib: read(&WASM_MEMORY_MIB_VAR, defaults.memory_mib),
        render_slots: u32::try_from(read(&RENDER_SLOTS_VAR, u64::from(defaults.render_slots))).unwrap_or(u32::MAX),
        preview_slots: u32::try_from(read(&PREVIEW_SLOTS_VAR, u64::from(defaults.preview_slots))).unwrap_or(u32::MAX),
        render_memory_mib: read(&RENDER_MEMORY_MIB_VAR, defaults.render_memory_mib),
        script_slots: u32::try_from(read(&SCRIPT_SLOTS_VAR, u64::from(defaults.script_slots))).unwrap_or(u32::MAX),
    };
    if !problems.is_empty() {
        return Err(ConfigErrors(problems));
    }
    match bootstrap.validate() {
        Ok(()) => Ok(bootstrap),
        Err(core_wasm::StartError::Range { name, min, max, .. }) => {
            Err(key_problem(name, format!("must be an integer {min} to {max}")))
        }
        Err(other) => Err(key_problem(WASM_POOL_SLOTS, other.to_string())),
    }
}

/// [`wasm_bootstrap_from`] on the process environment.
pub fn wasm_bootstrap_from_env() -> Result<core_wasm::Bootstrap, ConfigErrors> {
    wasm_bootstrap_from(|name| std::env::var(name).ok())
}

/// The extra CA file's variable.
pub const EXTRA_CA_FILE: &str = kn_egress::EXTRA_CA_VAR.name;

/// The CA file the ACME client trusts beside the webpki roots for the CA's own HTTPS (kn-dev
/// spec p9/10 R15): a test CA such as Pebble's. Unset, the directory needs a public certificate.
pub const ACME_CA_FILE: &str = "KN_DOMAINS_ACME_CA_FILE";

/// [`ACME_CA_FILE`]: optional, read once at startup (rule 6: the roots cannot change while running).
pub const ACME_CA_FILE_VAR: kn_config::VarSpec = kn_config::VarSpec {
    name: ACME_CA_FILE,
    required: false,
    secret: false,
    default: None,
    format: "path to a PEM file of CA certificates the ACME directory's HTTPS chains to",
};

/// Where each native module is reached (kn-dev spec p4/07 C16).
pub const NATIVE_MODULE_URLS: &str = core_modules::native::ADDRESSES_VAR;

/// [`NATIVE_MODULE_URLS`]: optional; unset, every native call is not deployed (C17).
pub const NATIVE_MODULE_URLS_VAR: kn_config::VarSpec = kn_config::VarSpec {
    name: NATIVE_MODULE_URLS,
    required: false,
    secret: false,
    default: None,
    format: "comma-separated <module id>=<http:// or https:// URL>, each module once; in kn, its loopback listener",
};

/// kn-identity's internal listener, where core requests module principal tokens (kn-dev spec
/// p4/02 C22). kn-identity's own `KN_IDENTITY_INTERNAL_PORT` names the port it listens on.
pub const IDENTITY_INTERNAL_URL: &str = "KN_IDENTITY_INTERNAL_URL";

/// [`IDENTITY_INTERNAL_URL`]: required by `kn-core serve` (missing exits `78`); the all-in-one
/// `kn serve` hands over its loopback listener and refuses the variable.
pub const IDENTITY_INTERNAL_URL_VAR: kn_config::VarSpec = kn_config::VarSpec {
    name: IDENTITY_INTERNAL_URL,
    required: false,
    secret: false,
    default: None,
    format: "private http:// or https:// URL of kn-identity's internal listener; in kn, its loopback listener",
};

/// Where core requests module principal tokens (kn-dev spec p4/02 C20, C22).
#[derive(Clone, Debug)]
pub struct PrincipalTokens {
    /// kn-identity's internal listener (`KN_IDENTITY_INTERNAL_URL`, or `kn serve`'s loopback).
    pub identity_internal_url: Url,
    /// The issuer base (`KELTA_AUTH_ISSUER_URI`): the grant's `aud` is `{it}/{slug}`.
    pub issuer_base: String,
}

/// The outbound values core reads once at startup (spec p3/05 C17, C22; p4/02 C22).
#[derive(Clone, Debug)]
pub struct Outbound {
    /// The roots of every outbound TLS connection ([`egress_roots_from_env`]).
    pub egress_roots: std::sync::Arc<EgressRoots>,
    /// Where each native module is reached (`KN_NATIVE_MODULE_URLS`, kn-dev spec p4/07 C16).
    pub native_modules: core_modules::native::NativeAddresses,
    /// kn-identity's grant route and the issuer base; `None` in a process that makes no module
    /// call, where every call that needs a token fails with `MODULE_TOKEN_UNAVAILABLE`.
    pub principal_tokens: Option<PrincipalTokens>,
    /// The roots of the ACME client's HTTPS (kn-dev spec p9/10 R15): webpki plus
    /// [`ACME_CA_FILE`] ([`acme_roots_from`]).
    pub acme_roots: std::sync::Arc<EgressRoots>,
    /// The push services browsers may enroll at ([`web_push_from`], kn-dev spec p6/14 R12, R16).
    pub web_push: WebPushProviders,
}

impl Outbound {
    /// The webpki roots, no native module and no token client.
    pub fn webpki() -> Self {
        Self {
            acme_roots: std::sync::Arc::new(EgressRoots::webpki()),
            egress_roots: std::sync::Arc::new(EgressRoots::webpki()),
            native_modules: core_modules::native::NativeAddresses::none(),
            principal_tokens: None,
            web_push: WebPushProviders::reviewed(),
        }
    }
}

/// The push services from `KN_WEB_PUSH_STANDIN` and `KELTA_AUTH_ISSUER_URI` (`None` when unset;
/// kn-dev spec p6/14 R16).
pub fn web_push_from(stand_in: Option<&str>, issuer: Option<&str>) -> Result<WebPushProviders, ConfigErrors> {
    WebPushProviders::from_vars(stand_in, issuer)
        .map_err(|problem| key_problem(WEB_PUSH_STANDIN_VAR.name, problem.to_owned()))
}

/// [`web_push_from`] on the process environment.
pub fn web_push_from_env() -> Result<WebPushProviders, ConfigErrors> {
    let name = WEB_PUSH_STANDIN_VAR.name;
    match std::env::var(name) {
        Ok(value) => web_push_from(Some(&value), std::env::var(ISSUER_URI).ok().as_deref()),
        Err(VarError::NotPresent) => web_push_from(None, None),
        Err(VarError::NotUnicode(_)) => Err(key_problem(name, "is not valid UTF-8".to_owned())),
    }
}

/// `KN_NATIVE_MODULE_URLS` from `value` (`None` when unset; blank is unset): comma-separated
/// `<module id>=<url>`, each id once, each URL an absolute `http`/`https` URL without userinfo,
/// query or fragment (stored without a trailing `/`). The problem names the entry's position,
/// never a value.
pub fn native_modules_from(value: Option<&str>) -> Result<core_modules::native::NativeAddresses, ConfigErrors> {
    core_modules::native::NativeAddresses::parse(value.unwrap_or_default())
        .map_err(|error| key_problem(NATIVE_MODULE_URLS, error.to_string()))
}

/// [`native_modules_from`] on the process environment.
pub fn native_modules_from_env() -> Result<core_modules::native::NativeAddresses, ConfigErrors> {
    match std::env::var(NATIVE_MODULE_URLS) {
        Ok(value) => native_modules_from(Some(&value)),
        Err(VarError::NotPresent) => native_modules_from(None),
        Err(VarError::NotUnicode(_)) => Err(key_problem(NATIVE_MODULE_URLS, "is not valid UTF-8".to_owned())),
    }
}

/// `KN_IDENTITY_INTERNAL_URL` from `value` (`None` when unset; blank is unset): an absolute
/// `http`/`https` URL with a host and without userinfo, query or fragment. The problem never
/// carries the value.
pub fn identity_internal_url_from(value: Option<&str>) -> Result<Option<Url>, ConfigErrors> {
    internal_url_from(IDENTITY_INTERNAL_URL, value)
}

/// [`identity_internal_url_from`] on the process environment.
pub fn identity_internal_url_from_env() -> Result<Option<Url>, ConfigErrors> {
    match std::env::var(IDENTITY_INTERNAL_URL) {
        Ok(value) => identity_internal_url_from(Some(&value)),
        Err(VarError::NotPresent) => Ok(None),
        Err(VarError::NotUnicode(_)) => Err(key_problem(IDENTITY_INTERNAL_URL, "is not valid UTF-8".to_owned())),
    }
}

/// An internal listener's URL named `name`, from `value`.
fn internal_url_from(name: &'static str, value: Option<&str>) -> Result<Option<Url>, ConfigErrors> {
    let Some(value) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    match Url::parse(value) {
        Ok(url)
            if matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some_and(|h| !h.is_empty())
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none() =>
        {
            Ok(Some(url))
        }
        _ => Err(key_problem(
            name,
            "must be a private http:// or https:// URL without userinfo, query or fragment".to_owned(),
        )),
    }
}

/// The issuer base (`KELTA_AUTH_ISSUER_URI`), checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssuerBase {
    url: Url,
    value: String,
}

impl IssuerBase {
    /// Checks the rules of spec p1/09a → Bootstrap config (as kn-identity does): absolute;
    /// `https`, or `http` only on a loopback host (`localhost`, `*.localhost`, `127.0.0.0/8`,
    /// `[::1]`); no userinfo, query, fragment or trailing slash. A path is allowed. The problem
    /// never carries the value.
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
        Ok(Self {
            url,
            value: value.to_owned(),
        })
    }

    /// The base as configured: the issuer of a tenant is `{it}/{slug}` (spec p1/09a).
    pub fn as_str(&self) -> &str {
        &self.value
    }

    /// The base's path, `""` when it has none (`https://auth.example.test`), else e.g. `/auth`.
    pub fn path(&self) -> &str {
        let path = self.url.path();
        if path == "/" { "" } else { path.trim_end_matches('/') }
    }
}

/// `localhost`, `*.localhost`, `127.0.0.0/8` or `[::1]`.
fn is_loopback_host(url: &Url) -> bool {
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

/// `KELTA_AUTH_ISSUER_URI` from `value` (the variable's value, `None` when unset): `None` when
/// unset or blank, else the trimmed value checked by [`IssuerBase::parse`].
pub fn issuer_from(value: Option<&str>) -> Result<Option<IssuerBase>, ConfigErrors> {
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(None),
        Some(v) => IssuerBase::parse(v).map(Some).map_err(problem),
    }
}

/// [`issuer_from`] on the process environment; a value that is not UTF-8 is a config error.
pub fn issuer_from_env() -> Result<Option<IssuerBase>, ConfigErrors> {
    match std::env::var(ISSUER_URI) {
        Ok(value) => issuer_from(Some(&value)),
        Err(VarError::NotPresent) => Ok(None),
        Err(VarError::NotUnicode(_)) => Err(problem("is not valid UTF-8".to_owned())),
    }
}

/// The ring of `current` and `previous` (the variable's value, `None` when unset; blank is unset).
/// A problem names the variable and the entry's position, never a value.
pub fn field_keys_from(current: &[u8; 32], previous: Option<&str>) -> Result<FieldKeys, ConfigErrors> {
    let problem = |error: core_protection::KeyRingError| key_problem(PREVIOUS_KEYS, error.to_string());
    let previous = match previous.map(str::trim).filter(|value| !value.is_empty()) {
        None => Vec::new(),
        Some(value) => parse_previous(value).map_err(problem)?,
    };
    FieldKeys::new(*current, previous).map_err(problem)
}

/// [`field_keys_from`] on the process environment; a value that is not UTF-8 is a config error.
pub fn field_keys_from_env(current: &[u8; 32]) -> Result<FieldKeys, ConfigErrors> {
    match std::env::var(PREVIOUS_KEYS) {
        Ok(value) => field_keys_from(current, Some(&value)),
        Err(VarError::NotPresent) => field_keys_from(current, None),
        Err(VarError::NotUnicode(_)) => Err(key_problem(PREVIOUS_KEYS, "is not valid UTF-8".to_owned())),
    }
}

/// The roots of core's outbound TLS from `value` (the `KN_TLS_EXTRA_CA_FILE` value, `None` when
/// unset; blank is unset): the webpki roots, plus every certificate of the PEM file when set. A
/// file that cannot be read or holds no usable CA certificate is a config error naming the
/// variable, never the path or the content.
pub fn egress_roots_from(value: Option<&str>) -> Result<EgressRoots, ConfigErrors> {
    let path = value.map(str::trim).filter(|v| !v.is_empty()).map(std::path::Path::new);
    EgressRoots::from_file(path).map_err(|error| {
        let problem = match error {
            kn_egress::RootsError::Read { .. } => "the file cannot be read",
            kn_egress::RootsError::Invalid { .. } => "the file holds no usable CA certificate (PEM)",
        };
        key_problem(EXTRA_CA_FILE, problem.to_owned())
    })
}

/// [`egress_roots_from`] on the process environment; a value that is not UTF-8 is a config error.
pub fn egress_roots_from_env() -> Result<EgressRoots, ConfigErrors> {
    match std::env::var(EXTRA_CA_FILE) {
        Ok(value) => egress_roots_from(Some(&value)),
        Err(VarError::NotPresent) => egress_roots_from(None),
        Err(VarError::NotUnicode(_)) => Err(key_problem(EXTRA_CA_FILE, "is not valid UTF-8".to_owned())),
    }
}

/// The ACME client's roots: webpki plus the PEM file `value` names ([`ACME_CA_FILE`]); the problem
/// names the variable, never the file's content.
pub fn acme_roots_from(value: Option<&str>) -> Result<EgressRoots, ConfigErrors> {
    let path = value.map(str::trim).filter(|v| !v.is_empty()).map(std::path::Path::new);
    EgressRoots::from_file(path).map_err(|error| {
        let problem = match error {
            kn_egress::RootsError::Read { .. } => "the file cannot be read",
            kn_egress::RootsError::Invalid { .. } => "the file holds no usable CA certificate (PEM)",
        };
        key_problem(ACME_CA_FILE, problem.to_owned())
    })
}

/// [`acme_roots_from`] on the process environment.
pub fn acme_roots_from_env() -> Result<EgressRoots, ConfigErrors> {
    match std::env::var(ACME_CA_FILE) {
        Ok(value) => acme_roots_from(Some(&value)),
        Err(VarError::NotPresent) => acme_roots_from(None),
        Err(VarError::NotUnicode(_)) => Err(key_problem(ACME_CA_FILE, "is not valid UTF-8".to_owned())),
    }
}

/// One config error of `variable`; `problem` holds no value.
pub(crate) fn key_problem(variable: &str, problem: String) -> ConfigErrors {
    ConfigErrors(vec![ConfigError {
        variable: variable.to_owned(),
        problem,
    }])
}

fn problem(problem: String) -> ConfigErrors {
    ConfigErrors(vec![ConfigError {
        variable: ISSUER_URI.to_owned(),
        problem,
    }])
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// Spec p2/21 Annex C: the ring's entries, and refusals that never hold a value.
    #[test]
    fn previous_keys_parse_and_refuse() {
        // Base64 of 32 bytes of 1 to 6.
        let encode = |byte: u8| {
            let (group, tail) = [
                ("AQEB", "AQE="),
                ("AgIC", "AgI="),
                ("AwMD", "AwM="),
                ("BAQE", "BAQ="),
                ("BQUF", "BQU="),
                ("BgYG", "BgY="),
            ][usize::from(byte) - 1];
            format!("{}{tail}", group.repeat(10))
        };
        let current = [1_u8; 32];

        let none = field_keys_from(&current, None).unwrap();
        assert!(!none.knows(core_protection::KeyId::of(&[2; 32])));
        field_keys_from(&current, Some("  ")).unwrap();
        let ring = field_keys_from(&current, Some(&format!("{},{}", encode(2), encode(3)))).unwrap();
        assert_eq!(ring.current(), core_protection::KeyId::of(&current));
        assert!(ring.knows(core_protection::KeyId::of(&[2; 32])));
        assert!(ring.knows(core_protection::KeyId::of(&[3; 32])));

        let many = (2..=6).map(encode).collect::<Vec<_>>().join(",");
        for (value, problem) in [
            ("not-a-key".to_owned(), "entry 1 is not Base64"),
            (format!("{},short", encode(2)), "entry 2 is not Base64"),
            (format!("{},{}", encode(2), encode(2)), "entry 2 is a duplicate"),
            (encode(1), "entry 1 equals KELTA_ENCRYPTION_KEY"),
            (many, "holds more than 4 keys"),
        ] {
            let errors = field_keys_from(&current, Some(&value)).err().unwrap();
            assert_eq!(errors.0.len(), 1, "{problem}");
            assert_eq!(errors.0[0].variable, PREVIOUS_KEYS);
            assert!(errors.0[0].problem.contains(problem), "{}", errors.0[0].problem);
            let printed = errors.to_string();
            for entry in value.split(',') {
                assert!(!printed.contains(entry), "the refusal holds a value");
            }
        }
    }

    /// Spec p1/09a's rules, as kn-identity's `IssuerBase` applies them.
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
            "https://example.test/auth/",
            "https://auth.example.test?x=1",
            "https://auth.example.test#f",
            "https://user@auth.example.test",
            "ftp://auth.example.test",
        ] {
            assert!(IssuerBase::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(IssuerBase::parse("https://example.test/auth").unwrap().path(), "/auth");
        assert_eq!(
            IssuerBase::parse("https://example.test/auth/v1").unwrap().path(),
            "/auth/v1"
        );
        assert_eq!(IssuerBase::parse("http://localhost:8080").unwrap().path(), "");
    }

    /// Q7: the value is optional; a blank one is unset; it is trimmed like kn-identity's.
    #[test]
    fn issuer_is_optional() {
        assert_eq!(issuer_from(None).unwrap(), None);
        assert_eq!(issuer_from(Some("  ")).unwrap(), None);
        let base = issuer_from(Some(" https://example.test/auth ")).unwrap().unwrap();
        assert_eq!(base.path(), "/auth");
    }

    /// A malformed value is a config error naming the variable, never the value.
    #[test]
    fn a_malformed_issuer_is_a_config_error() {
        for bad in [
            "http://sekrit.example.test/auth",
            "https://sekrit.example.test/auth/",
            "not a sekrit url",
        ] {
            let errors = issuer_from(Some(bad)).unwrap_err();
            assert_eq!(errors.0.len(), 1, "{bad}");
            assert_eq!(errors.0[0].variable, ISSUER_URI);
            let text = errors.to_string();
            assert!(text.starts_with("KELTA_AUTH_ISSUER_URI: "), "{text}");
            assert!(!text.contains("sekrit"), "printed the value: {text}");
        }
    }

    /// Kn-dev spec p4/07 C16: `KN_NATIVE_MODULE_URLS` is optional (unset or blank: no native
    /// module); each entry is `<module id>=<url>`, each id once, each URL a plain `http(s)` one,
    /// stored without a trailing `/`. A bad value refuses to start naming the variable and the
    /// entry's position, never a value.
    #[test]
    fn native_module_urls_parse_and_refuse() {
        assert!(native_modules_from(None).unwrap().is_empty());
        assert!(native_modules_from(Some("  ")).unwrap().is_empty());
        let addresses = native_modules_from(Some(
            " kn-notify = http://kn-notify:8081/modules/kn-notify/ ,acc-x=https://x.internal",
        ))
        .unwrap();
        assert_eq!(
            addresses.get("kn-notify"),
            Some("http://kn-notify:8081/modules/kn-notify")
        );
        assert_eq!(addresses.get("acc-x"), Some("https://x.internal"));
        assert_eq!(addresses.ids().collect::<Vec<_>>(), ["acc-x", "kn-notify"]);
        assert_eq!(addresses.get("kn-identity"), None);
        for (bad, problem) in [
            ("kn-notify", "entry 1 is not <module id>=<url>"),
            ("kn-notify=http://a,", "entry 2 is not <module id>=<url>"),
            ("Sekrit=http://a", "entry 1 does not name a module id"),
            (
                "kn-notify=http://a,kn-notify=http://b",
                "entry 2 names a module listed before",
            ),
            ("kn-notify=sekrit:8081", "entry 1 is not an absolute"),
            ("kn-notify=ftp://sekrit", "entry 1 is not an absolute"),
            ("kn-notify=http://user:sekrit@a", "entry 1 is not an absolute"),
            ("kn-notify=http://a/?sekrit", "entry 1 is not an absolute"),
            ("kn-notify=http://a/#sekrit", "entry 1 is not an absolute"),
        ] {
            let errors = native_modules_from(Some(bad)).unwrap_err();
            assert_eq!(errors.0.len(), 1, "{bad}");
            assert_eq!(errors.0[0].variable, NATIVE_MODULE_URLS, "{bad}");
            assert!(errors.0[0].problem.contains(problem), "{bad}: {}", errors.0[0].problem);
            assert!(!errors.to_string().contains("sekrit"), "printed the value: {errors}");
        }
    }

    /// Spec p4/02 C22: `KN_IDENTITY_INTERNAL_URL` (kn-identity's internal listener, for the
    /// principal-token grant) is an optional plain `http(s)` URL; `serve` requires it.
    #[test]
    fn the_identity_internal_url_is_checked() {
        assert_eq!(identity_internal_url_from(None).unwrap(), None);
        assert_eq!(identity_internal_url_from(Some(" ")).unwrap(), None);
        assert_eq!(
            identity_internal_url_from(Some("http://kn-identity:8081"))
                .unwrap()
                .map(String::from),
            Some("http://kn-identity:8081/".to_owned())
        );
        for bad in [
            "kn-identity:8081",
            "http://user:sekrit@kn-identity",
            "http://kn-identity/?sekrit",
        ] {
            let errors = identity_internal_url_from(Some(bad)).unwrap_err();
            assert_eq!(errors.0[0].variable, IDENTITY_INTERNAL_URL, "{bad}");
            assert!(!errors.to_string().contains("sekrit"), "printed the value: {errors}");
        }
    }

    /// Spec p3/05 C22: `KN_TLS_EXTRA_CA_FILE` is a declared variable of kn-core; unset or blank
    /// gives the webpki roots; a file that cannot be read or holds no CA certificate refuses to
    /// start (`78`) naming the variable, never the path or the content.
    #[test]
    fn the_extra_ca_file_is_declared_and_checked() {
        assert_eq!(kn_config::check_declared(&[VARS]), Vec::<String>::new());
        assert_eq!(
            VARS.vars.iter().map(|v| v.name).collect::<Vec<_>>(),
            [
                "KN_TLS_EXTRA_CA_FILE",
                "KN_NATIVE_MODULE_URLS",
                "KN_IDENTITY_INTERNAL_URL",
                "KN_WASM_POOL_SLOTS",
                "KN_WASM_THREADS",
                "KN_WASM_COMPILE_THREADS",
                "KN_WASM_MEMORY_MIB",
                "KN_RENDER_SLOTS",
                "KN_PREVIEW_SLOTS",
                "KN_RENDER_MEMORY_MIB",
                "KN_SCRIPT_SLOTS",
                "KN_DOMAINS_ACME_CA_FILE",
                // Kn-dev spec p10/18: the key provider and the KMS adapter; p10/17: the replica monitor.
                "KN_KEY_PROVIDER",
                "KN_KMS_ENDPOINT",
                "KN_KMS_TOKEN",
                "KN_KMS_CA_FILE",
                "KN_ANALYTICS_REPLICA_URL",
                // Kn-dev spec p6/14 R16: test stacks only; refused with a non-local issuer.
                "KN_WEB_PUSH_STANDIN",
            ]
        );
        egress_roots_from(None).unwrap();
        egress_roots_from(Some("  ")).unwrap();
        let dir = std::env::temp_dir().join(format!("kn-core-extra-ca-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let garbage = dir.join("not-a-ca.pem");
        std::fs::write(&garbage, "sekrit-content").unwrap();
        let missing = dir.join("missing.pem");
        for (path, problem) in [
            (&missing, "the file cannot be read"),
            (&garbage, "the file holds no usable CA certificate (PEM)"),
        ] {
            let errors = egress_roots_from(path.to_str()).err().unwrap();
            assert_eq!(errors.0.len(), 1);
            assert_eq!(errors.0[0].variable, "KN_TLS_EXTRA_CA_FILE");
            assert_eq!(errors.0[0].problem, problem);
            let text = errors.to_string();
            assert!(!text.contains("sekrit") && !text.contains("kn-core-extra-ca"), "{text}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
