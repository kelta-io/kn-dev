//! The edge's bootstrap values (spec p1/10 → Bootstrap config).
//!
//! Every value is checked up front and every problem is reported together, one line per
//! variable, never with the value (exit `78`). [`VARS`] declares the edge-specific names;
//! kn-config's NATS-only reader checks unknown KN_* names without requiring database secrets.
//! Shared values (NATS, KN_INTERNAL_TOKEN, SERVER_PORT and telemetry) retain kn-config's rules.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::process::ExitCode;

use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use kn_config::{ConfigError, ConfigErrors, EXIT_CONFIG, Nats, NatsBootstrap, Secret, ServiceVars, Telemetry, VarSpec};
use url::Url;

/// The issuer base: each tenant's issuer is `{issuer base}/{slug}` (spec p1/09a).
pub const ISSUER_URI: &str = "KELTA_AUTH_ISSUER_URI";
/// Core's address: its routes and its internal API.
pub const CORE_URL: &str = "KN_CORE_URL";
/// kn-notify's public listener.
pub const NOTIFY_URL: &str = "KN_NOTIFY_URL";
/// kn-identity's public listener.
pub const IDENTITY_URL: &str = "KN_IDENTITY_URL";
/// kn-identity's internal listener (`GET /internal/jwks`).
pub const IDENTITY_INTERNAL_URL: &str = "KN_IDENTITY_INTERNAL_URL";
/// The shell's static server (optional in both topologies, spec p1/11 X20).
pub const SHELL_URL: &str = "KN_SHELL_URL";
/// kn-cli's static server: the CLI's binaries and installer (optional in both topologies, spec
/// p5/19 C25).
pub const CLI_URL: &str = "KN_CLI_URL";
/// A health-only listener without PROXY.
pub const HEALTH_PORT: &str = "KN_EDGE_HEALTH_PORT";
/// The TLS listener for custom hosts (kn-dev spec p9/10 R22); unset: no TLS listener.
pub const TLS_PORT: &str = "KN_EDGE_TLS_PORT";
/// `off` or `required`.
pub const PROXY_PROTOCOL: &str = "KN_EDGE_PROXY_PROTOCOL";
/// `http` or `https`.
pub const PUBLIC_SCHEME: &str = "KN_EDGE_PUBLIC_SCHEME";
/// Worker threads.
pub const THREADS: &str = "KN_EDGE_THREADS";
/// Pooled upstream connections kept.
pub const UPSTREAM_POOL_MAX: &str = "KN_EDGE_UPSTREAM_POOL_MAX";
/// A file holding the assertion signing key (preferred).
pub const SIGNING_KEY_FILE: &str = "KN_EDGE_ASSERTION_SIGNING_KEY_FILE";
/// The assertion signing key itself.
pub const SIGNING_KEY: &str = "KN_EDGE_ASSERTION_SIGNING_KEY";

/// Every variable this crate reads that `kn_config::SCHEMA` does not list.
pub const NAMES: [&str; 15] = [
    ISSUER_URI,
    CORE_URL,
    NOTIFY_URL,
    IDENTITY_URL,
    IDENTITY_INTERNAL_URL,
    SHELL_URL,
    CLI_URL,
    HEALTH_PORT,
    TLS_PORT,
    PROXY_PROTOCOL,
    PUBLIC_SCHEME,
    THREADS,
    UPSTREAM_POOL_MAX,
    SIGNING_KEY_FILE,
    SIGNING_KEY,
];

/// The edge-specific bootstrap variables. Shared SCHEMA names are not redeclared.
pub const VARS: ServiceVars = ServiceVars {
    service: "kn-edge",
    vars: &[
        VarSpec {
            name: ISSUER_URI,
            required: true,
            default: None,
            secret: false,
            format: "absolute https:// URL (http only loopback), no trailing slash/userinfo/query/fragment",
        },
        VarSpec {
            name: CORE_URL,
            required: true,
            default: None,
            secret: false,
            format: "http:// upstream; required in split topology, supplied in-process by kn",
        },
        VarSpec {
            name: NOTIFY_URL,
            required: true,
            default: None,
            secret: false,
            format: "http:// upstream; required in split topology, supplied in-process by kn",
        },
        VarSpec {
            name: IDENTITY_URL,
            required: true,
            default: None,
            secret: false,
            format: "http:// upstream; required in split topology, supplied in-process by kn",
        },
        VarSpec {
            name: IDENTITY_INTERNAL_URL,
            required: true,
            default: None,
            secret: false,
            format: "http:// upstream; required in split topology, supplied in-process by kn",
        },
        VarSpec {
            name: SHELL_URL,
            required: false,
            default: None,
            secret: false,
            format: "optional http:// upstream",
        },
        VarSpec {
            name: CLI_URL,
            required: false,
            default: None,
            secret: false,
            format: "optional http:// upstream",
        },
        VarSpec {
            name: HEALTH_PORT,
            required: false,
            default: None,
            secret: false,
            format: "integer 1-65535, different from SERVER_PORT",
        },
        VarSpec {
            name: TLS_PORT,
            required: false,
            default: None,
            secret: false,
            format: "integer 1-65535, different from SERVER_PORT and KN_EDGE_HEALTH_PORT; the custom hosts' TLS listener",
        },
        VarSpec {
            name: PROXY_PROTOCOL,
            required: false,
            default: Some("off"),
            secret: false,
            format: "off|required",
        },
        VarSpec {
            name: PUBLIC_SCHEME,
            required: false,
            default: Some("http"),
            secret: false,
            format: "http|https; https required when PROXY protocol is required",
        },
        VarSpec {
            name: THREADS,
            required: false,
            default: None,
            secret: false,
            format: "integer 1-256; unset uses CPUs available to the process",
        },
        VarSpec {
            name: UPSTREAM_POOL_MAX,
            required: false,
            default: Some("2000"),
            secret: false,
            format: "integer 0-100000",
        },
        VarSpec {
            name: SIGNING_KEY_FILE,
            required: false,
            default: None,
            secret: true,
            format: "readable PKCS#8 PEM path; exactly one of signing key file/value",
        },
        VarSpec {
            name: SIGNING_KEY,
            required: false,
            default: None,
            secret: true,
            format: "PKCS#8 PEM P-256 private key; exactly one of signing key file/value",
        },
    ],
};

/// Which binary runs the edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topology {
    /// `kn-edge serve`: `KN_CORE_URL`, `KN_NOTIFY_URL`, `KN_IDENTITY_URL` and `KN_IDENTITY_INTERNAL_URL` are
    /// required, and an unknown `KN_*` variable is an error.
    Split,
    /// `kn serve`: `main()` hands the in-process services' loopback addresses to the edge, so
    /// those four are not read; `kn_config::Bootstrap` reports unknown `KN_*` variables.
    AllInOne,
}

/// `KN_EDGE_PROXY_PROTOCOL`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyProtocol {
    /// No PROXY header is read (compose).
    Off,
    /// Every connection on the public listener must come from a trusted sender and start with a
    /// PROXY v1 or v2 header (Kubernetes behind Traefik).
    Required,
}

/// `KN_EDGE_PUBLIC_SCHEME`: the scheme clients use to reach the edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublicScheme {
    /// `http`.
    Http,
    /// `https` (TLS ends in front of the edge).
    Https,
}

impl PublicScheme {
    /// `http` or `https`.
    pub fn as_str(self) -> &'static str {
        match self {
            PublicScheme::Http => "http",
            PublicScheme::Https => "https",
        }
    }

    /// The port a URL of this scheme leaves out.
    pub fn default_port(self) -> u16 {
        match self {
            PublicScheme::Http => 80,
            PublicScheme::Https => 443,
        }
    }
}

/// The issuer base (`KELTA_AUTH_ISSUER_URI`), with spec p1/09a's rules.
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
        Ok(Self {
            text: value.to_owned(),
            url,
        })
    }

    /// The base as configured.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The base's path: `""` when it has none (`https://auth.example.test`), else e.g. `/auth`.
    pub fn path(&self) -> &str {
        let path = self.url.path();
        if path == "/" { "" } else { path.trim_end_matches('/') }
    }

    /// The base's path segments (empty when it has no path).
    pub fn path_segments(&self) -> Vec<&str> {
        self.path().split('/').filter(|s| !s.is_empty()).collect()
    }

    /// `scheme://host[:port]`, without the scheme's default port.
    pub fn origin(&self) -> String {
        self.url.origin().ascii_serialization()
    }

    /// The host as `Host` headers are compared (Matching 1): lowercased, no trailing dot, with
    /// the port only when it is not the scheme's default.
    pub fn normalized_host(&self) -> String {
        let host = self
            .url
            .host_str()
            .unwrap_or_default()
            .trim_end_matches('.')
            .to_ascii_lowercase();
        match self.url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host,
        }
    }

    /// The scheme's default port (`http` 80, `https` 443).
    pub fn default_port(&self) -> u16 {
        if self.url.scheme() == "https" { 443 } else { 80 }
    }

    /// The tenant issuer `{issuer base}/{slug}`.
    pub fn tenant_issuer(&self, slug: &str) -> String {
        format!("{}/{slug}", self.text)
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

/// An upstream address, `http://host[:port]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpstreamUrl {
    url: Url,
}

impl UpstreamUrl {
    /// `http://host[:port]` only: no path, userinfo, query or fragment. Phase 1 upstreams are
    /// cluster-internal plaintext.
    pub fn parse(value: &str) -> Result<Self, String> {
        let url = Url::parse(value).map_err(|_| "must be an absolute http:// URL".to_owned())?;
        if url.scheme() != "http" {
            return Err("must be an http:// URL".into());
        }
        if url.host_str().is_none_or(str::is_empty) {
            return Err("must name a host".into());
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err("must not carry userinfo".into());
        }
        if url.path() != "/" || url.query().is_some() || url.fragment().is_some() || value.contains('?') {
            return Err("must not carry a path, a query or a fragment".into());
        }
        Ok(Self { url })
    }

    /// The URL (`http://host[:port]/`).
    pub fn url(&self) -> &Url {
        &self.url
    }

    /// `host:port`, the port defaulting to 80: what the adapter connects to.
    pub fn authority(&self) -> String {
        let host = match self.url.host() {
            Some(url::Host::Ipv6(ip)) => format!("[{ip}]"),
            _ => self.url.host_str().unwrap_or_default().to_owned(),
        };
        format!("{host}:{}", self.url.port_or_known_default().unwrap_or(80))
    }
}

/// The addresses of the services the edge talks to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Upstreams {
    /// Core: its routes and its internal API. In the all-in-one binary `main()` sets it.
    pub core: Option<UpstreamUrl>,
    /// kn-notify's public listener. In the all-in-one binary `main()` sets it.
    pub notify: Option<UpstreamUrl>,
    /// kn-identity's public listener. In the all-in-one binary `main()` sets it.
    pub identity: Option<UpstreamUrl>,
    /// kn-identity's internal listener. In the all-in-one binary `main()` sets it.
    pub identity_internal: Option<UpstreamUrl>,
    /// The shell's static server; optional in both topologies.
    pub shell: Option<UpstreamUrl>,
    /// kn-cli's static server; optional in both topologies.
    pub cli: Option<UpstreamUrl>,
}

/// The validated bootstrap config of kn-edge. The edge has no database and holds no encryption
/// key, so neither is read. `Debug` never prints a secret.
#[derive(Clone, Debug)]
pub struct EdgeConfig {
    /// NATS servers.
    pub nats: Nats,
    /// `KN_INTERNAL_TOKEN`, sent on every internal call.
    pub internal_token: Secret<String>,
    /// `KELTA_AUTH_ISSUER_URI`.
    pub issuer: IssuerBase,
    /// `SERVER_PORT`: the public listener.
    pub server_port: u16,
    /// `KN_EDGE_HEALTH_PORT`: a health-only listener without PROXY.
    pub health_port: Option<u16>,
    /// `KN_EDGE_TLS_PORT`: the custom hosts' TLS listener (kn-dev spec p9/10 R22). Unset: none,
    /// and custom hosts are served on the public listener.
    pub tls_port: Option<u16>,
    /// `KN_EDGE_PROXY_PROTOCOL`.
    pub proxy_protocol: ProxyProtocol,
    /// `KN_EDGE_PUBLIC_SCHEME`.
    pub public_scheme: PublicScheme,
    /// `KN_EDGE_THREADS`: worker threads; `None` = the CPUs the cgroup allows.
    pub threads: Option<usize>,
    /// `KN_EDGE_UPSTREAM_POOL_MAX`: pooled upstream connections kept.
    pub upstream_pool_max: usize,
    /// The PEM PKCS#8 P-256 key that signs `Kn-Assertion`.
    pub assertion_signing_key: Secret<String>,
    /// Upstream addresses.
    pub upstreams: Upstreams,
    /// Logging and OTLP export.
    pub telemetry: Telemetry,
}

/// The process environment as UTF-8 pairs; a variable that is not UTF-8 is dropped here and
/// reported when it is one the edge reads.
pub fn env_vars() -> Vec<(String, String)> {
    std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}

/// Reads the split binary's config from the process environment. On any problem it prints one
/// `config error: NAME: problem` line per variable to stderr and returns exit code `78`.
pub fn read_split() -> Result<EdgeConfig, ExitCode> {
    let vars: BTreeMap<String, String> = env_vars().into_iter().collect();
    EdgeConfig::from_vars(&vars, Topology::Split).map_err(|errors| {
        for line in errors.to_string().lines() {
            eprintln!("config error: {line}");
        }
        ExitCode::from(EXIT_CONFIG)
    })
}

struct Reader<'a> {
    vars: &'a BTreeMap<String, String>,
    errors: Vec<ConfigError>,
}

impl<'a> Reader<'a> {
    /// The trimmed value, `None` when unset or blank.
    fn raw(&self, name: &str) -> Option<&'a str> {
        let vars: &'a BTreeMap<String, String> = self.vars;
        vars.get(name).map(|v| v.trim()).filter(|v| !v.is_empty())
    }

    fn error(&mut self, variable: &str, problem: impl Into<String>) {
        self.errors.push(ConfigError {
            variable: variable.to_owned(),
            problem: problem.into(),
        });
    }

    fn check<T>(&mut self, name: &str, value: &str, parse: impl FnOnce(&str) -> Result<T, String>) -> Option<T> {
        match parse(value) {
            Ok(v) => Some(v),
            Err(problem) => {
                self.error(name, problem);
                None
            }
        }
    }

    fn required<T>(&mut self, name: &str, parse: impl FnOnce(&str) -> Result<T, String>) -> Option<T> {
        match self.raw(name) {
            Some(value) => self.check(name, value, parse),
            None => {
                self.error(name, "is required");
                None
            }
        }
    }

    /// `Some(None)` when unset, `None` when set and refused.
    fn optional<T>(&mut self, name: &str, parse: impl FnOnce(&str) -> Result<T, String>) -> Option<Option<T>> {
        match self.raw(name) {
            Some(value) => self.check(name, value, parse).map(Some),
            None => Some(None),
        }
    }

    fn with_default<T>(&mut self, name: &str, default: T, parse: impl FnOnce(&str) -> Result<T, String>) -> Option<T> {
        match self.raw(name) {
            Some(value) => self.check(name, value, parse),
            None => Some(default),
        }
    }

    fn nats(&mut self, topology: Topology) -> Option<Nats> {
        let parsed = if topology == Topology::Split {
            NatsBootstrap::from_vars_with(self.vars.clone(), &[VARS])
        } else {
            NatsBootstrap::from_vars(self.vars.clone())
        };
        match parsed {
            Ok(bootstrap) => Some(bootstrap.nats),
            Err(errors) => {
                self.errors.extend(errors.0);
                None
            }
        }
    }

    fn telemetry(&mut self) -> Option<Telemetry> {
        let otlp_endpoint = self.optional("OTEL_EXPORTER_OTLP_ENDPOINT", parse_otlp_endpoint);
        let service_name = self.optional("OTEL_SERVICE_NAME", |v| Ok(v.to_owned()));
        let log_filter_override = self.raw("KN_LOG").is_some();
        let log_filter = self.with_default("KN_LOG", "info".to_owned(), parse_log_filter);
        Some(Telemetry {
            otlp_endpoint: otlp_endpoint?,
            service_name: service_name?,
            log_filter: log_filter?,
            log_filter_override,
        })
    }

    /// Exactly one of `KN_EDGE_ASSERTION_SIGNING_KEY_FILE` and `KN_EDGE_ASSERTION_SIGNING_KEY`.
    fn signing_key(&mut self) -> Option<Secret<String>> {
        match (self.raw(SIGNING_KEY_FILE), self.raw(SIGNING_KEY)) {
            (Some(_), Some(_)) => {
                self.error(SIGNING_KEY, format!("must not be set together with {SIGNING_KEY_FILE}"));
                None
            }
            (Some(path), None) => self.check(SIGNING_KEY_FILE, path, |p| {
                let text = std::fs::read_to_string(p).map_err(|_| "must name a readable file".to_owned())?;
                parse_signing_key(&text)
            }),
            (None, Some(pem)) => self.check(SIGNING_KEY, pem, parse_signing_key),
            (None, None) => {
                self.error(SIGNING_KEY_FILE, format!("is required (or {SIGNING_KEY})"));
                None
            }
        }
    }

    fn upstreams(&mut self, topology: Topology) -> Option<Upstreams> {
        let shell = self.optional(SHELL_URL, UpstreamUrl::parse);
        let cli = self.optional(CLI_URL, UpstreamUrl::parse);
        if topology == Topology::AllInOne {
            return Some(Upstreams {
                shell: shell?,
                cli: cli?,
                ..Upstreams::default()
            });
        }
        let core = self.required(CORE_URL, UpstreamUrl::parse);
        let notify = self.required(NOTIFY_URL, UpstreamUrl::parse);
        let identity = self.required(IDENTITY_URL, UpstreamUrl::parse);
        let identity_internal = self.required(IDENTITY_INTERNAL_URL, UpstreamUrl::parse);
        Some(Upstreams {
            core: Some(core?),
            notify: Some(notify?),
            identity: Some(identity?),
            identity_internal: Some(identity_internal?),
            shell: shell?,
            cli: cli?,
        })
    }
}

impl EdgeConfig {
    /// Checks the edge's variables. `vars` holds the whole environment in the split binary; in
    /// the all-in-one binary `main()` sets the upstream addresses afterwards, and unknown `KN_*`
    /// variables are left to `kn_config::Bootstrap`.
    pub fn from_vars(vars: &BTreeMap<String, String>, topology: Topology) -> Result<Self, ConfigErrors> {
        let mut r = Reader {
            vars,
            errors: Vec::new(),
        };
        let nats = r.nats(topology);
        let internal_token = r.required("KN_INTERNAL_TOKEN", parse_internal_token);
        let issuer = r.required(ISSUER_URI, IssuerBase::parse);
        let server_port = r.with_default("SERVER_PORT", 8080, |v| parse_int::<u16>(v, 1, u16::MAX));
        let health_port = r.optional(HEALTH_PORT, |v| parse_int::<u16>(v, 1, u16::MAX));
        let tls_port = r.optional(TLS_PORT, |v| parse_int::<u16>(v, 1, u16::MAX));
        let proxy_protocol = r.with_default(PROXY_PROTOCOL, ProxyProtocol::Off, parse_proxy_protocol);
        let public_scheme = r.with_default(PUBLIC_SCHEME, PublicScheme::Http, parse_public_scheme);
        let threads = r.optional(THREADS, |v| parse_int::<usize>(v, 1, 256));
        let upstream_pool_max = r.with_default(UPSTREAM_POOL_MAX, 2000, |v| parse_int::<usize>(v, 0, 100_000));
        let assertion_signing_key = r.signing_key();
        let upstreams = r.upstreams(topology);
        let telemetry = r.telemetry();
        if let (Some(ProxyProtocol::Required), Some(PublicScheme::Http)) = (proxy_protocol, public_scheme) {
            r.error(
                PUBLIC_SCHEME,
                format!("must be https when {PROXY_PROTOCOL} is required"),
            );
        }
        if let (Some(Some(health)), Some(server)) = (health_port, server_port)
            && health == server
        {
            r.error(HEALTH_PORT, "must differ from SERVER_PORT");
        }
        if let (Some(Some(tls)), Some(server)) = (tls_port, server_port)
            && (tls == server || health_port.flatten() == Some(tls))
        {
            r.error(TLS_PORT, "must differ from SERVER_PORT and KN_EDGE_HEALTH_PORT");
        }
        let errors = std::mem::take(&mut r.errors);
        match (
            nats,
            internal_token,
            issuer,
            server_port,
            health_port,
            tls_port,
            proxy_protocol,
            public_scheme,
            threads,
            upstream_pool_max,
            assertion_signing_key,
            upstreams,
            telemetry,
        ) {
            (
                Some(nats),
                Some(internal_token),
                Some(issuer),
                Some(server_port),
                Some(health_port),
                Some(tls_port),
                Some(proxy_protocol),
                Some(public_scheme),
                Some(threads),
                Some(upstream_pool_max),
                Some(assertion_signing_key),
                Some(upstreams),
                Some(telemetry),
            ) if errors.is_empty() => Ok(Self {
                nats,
                internal_token: Secret::new(internal_token),
                issuer,
                server_port,
                health_port,
                tls_port,
                proxy_protocol,
                public_scheme,
                threads,
                upstream_pool_max,
                assertion_signing_key,
                upstreams,
                telemetry,
            }),
            _ => Err(ConfigErrors(errors)),
        }
    }
}

fn parse_int<T>(value: &str, min: T, max: T) -> Result<T, String>
where
    T: std::str::FromStr + PartialOrd + std::fmt::Display,
{
    match value.parse::<T>() {
        Ok(n) if n >= min && n <= max => Ok(n),
        _ => Err(format!("must be an integer from {min} to {max}")),
    }
}

/// kn-config's rule for `KN_INTERNAL_TOKEN`.
fn parse_internal_token(value: &str) -> Result<String, String> {
    let length = value.chars().count();
    if !(32..=512).contains(&length) || value.chars().any(char::is_whitespace) {
        return Err("must be 32-512 characters without whitespace".into());
    }
    Ok(value.to_owned())
}

/// kn-config's rule for `OTEL_EXPORTER_OTLP_ENDPOINT`.
fn parse_otlp_endpoint(value: &str) -> Result<Url, String> {
    let url = Url::parse(value).map_err(|_| "must be an http:// or https:// URL".to_owned())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("must be an http:// or https:// URL".into());
    }
    Ok(url)
}

/// kn-config's rule for `KN_LOG`: `tracing` EnvFilter directives.
fn parse_log_filter(value: &str) -> Result<String, String> {
    tracing_subscriber::EnvFilter::builder()
        .parse(value)
        .map(|_| value.to_owned())
        .map_err(|e| format!("is not a valid filter: {e}"))
}

fn parse_proxy_protocol(value: &str) -> Result<ProxyProtocol, String> {
    match value {
        "off" => Ok(ProxyProtocol::Off),
        "required" => Ok(ProxyProtocol::Required),
        _ => Err("must be off or required".into()),
    }
}

fn parse_public_scheme(value: &str) -> Result<PublicScheme, String> {
    match value {
        "http" => Ok(PublicScheme::Http),
        "https" => Ok(PublicScheme::Https),
        _ => Err("must be http or https".into()),
    }
}

/// One PKCS#8 P-256 private key. A problem never quotes the text.
fn parse_signing_key(value: &str) -> Result<Secret<String>, String> {
    // A PEM on one line with literal `\n` separators is accepted.
    let text = value.replace("\\n", "\n");
    let text = text.trim();
    if text.contains("-----BEGIN EC PRIVATE KEY-----") {
        return Err("SEC1 keys are refused; convert to PKCS#8 (openssl pkcs8 -topk8 -nocrypt)".into());
    }
    if text.matches("-----BEGIN ").count() != 1 {
        return Err("must be exactly one PKCS#8 PEM block".into());
    }
    let der = pem_der(text, "PRIVATE KEY").ok_or_else(|| "must be a P-256 PKCS#8 private key".to_owned())?;
    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der)
        .map_err(|_| "must be a P-256 PKCS#8 private key".to_owned())?;
    Ok(Secret::new(format!("{text}\n")))
}

/// The DER of the one PEM block labelled `label`.
pub(crate) fn pem_der(text: &str, label: &str) -> Option<Vec<u8>> {
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let body = text.trim().strip_prefix(&begin)?.trim_end().strip_suffix(&end)?;
    let compact: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    STANDARD.decode(compact).ok()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use aws_lc_rs::rand::SystemRandom;
    use aws_lc_rs::signature::ECDSA_P384_SHA384_FIXED_SIGNING;

    use super::*;
    use crate::testing;

    const TOKEN: &str = "internal-token-0123456789abcdefghij";

    fn p384_pem() -> String {
        let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P384_SHA384_FIXED_SIGNING, &SystemRandom::new()).unwrap();
        testing::pem("PRIVATE KEY", doc.as_ref())
    }

    fn split() -> BTreeMap<String, String> {
        [
            ("NATS_URL", "nats://nats.internal:4222".to_owned()),
            ("KN_INTERNAL_TOKEN", TOKEN.to_owned()),
            (ISSUER_URI, "https://auth.example.test".to_owned()),
            (SIGNING_KEY, testing::signing_key_pem()),
            (CORE_URL, "http://core.internal:8080".to_owned()),
            (NOTIFY_URL, "http://notify.internal:8080".to_owned()),
            (IDENTITY_URL, "http://identity.internal:8080".to_owned()),
            (IDENTITY_INTERNAL_URL, "http://identity.internal:8081".to_owned()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect()
    }

    fn with(mut vars: BTreeMap<String, String>, extra: &[(&str, &str)]) -> BTreeMap<String, String> {
        for (k, v) in extra {
            vars.insert((*k).to_owned(), (*v).to_owned());
        }
        vars
    }

    fn without(mut vars: BTreeMap<String, String>, names: &[&str]) -> BTreeMap<String, String> {
        for name in names {
            vars.remove(*name);
        }
        vars
    }

    fn problem(vars: &BTreeMap<String, String>, topology: Topology, name: &str) -> String {
        EdgeConfig::from_vars(vars, topology)
            .expect_err("config should be refused")
            .0
            .into_iter()
            .find(|e| e.variable == name)
            .map(|e| e.problem)
            .unwrap_or_else(|| panic!("no error for {name}"))
    }

    #[test]
    fn split_minimal_config_has_the_defaults() {
        let config = EdgeConfig::from_vars(&split(), Topology::Split).unwrap();
        assert_eq!(config.server_port, 8080);
        assert_eq!(config.health_port, None);
        assert_eq!(config.proxy_protocol, ProxyProtocol::Off);
        assert_eq!(config.public_scheme, PublicScheme::Http);
        assert_eq!(config.threads, None);
        assert_eq!(config.upstream_pool_max, 2000);
        assert_eq!(config.issuer.path(), "");
        assert_eq!(config.issuer.origin(), "https://auth.example.test");
        assert_eq!(config.upstreams.shell, None);
        assert_eq!(
            config.upstreams.core.as_ref().unwrap().authority(),
            "core.internal:8080"
        );
        assert_eq!(config.telemetry.log_filter, "info");
        let debug = format!("{config:?}");
        assert!(!debug.contains(TOKEN), "the token reached Debug");
        assert!(!debug.contains("PRIVATE KEY"), "the key reached Debug");
    }

    #[test]
    fn split_requires_the_upstream_addresses() {
        let vars = without(split(), &[CORE_URL]);
        assert_eq!(problem(&vars, Topology::Split, CORE_URL), "is required");
    }

    #[test]
    fn split_notify_address_is_required_and_invalid_values_are_not_echoed() {
        let missing = without(split(), &[NOTIFY_URL]);
        assert!(problem(&missing, Topology::Split, NOTIFY_URL).contains("required"));
        let invalid = with(split(), &[(NOTIFY_URL, "http://user:SECRET@notify.internal:8080")]);
        let errors = EdgeConfig::from_vars(&invalid, Topology::Split)
            .unwrap_err()
            .to_string();
        assert!(errors.contains(NOTIFY_URL));
        assert!(!errors.contains("SECRET"));
        let config = EdgeConfig::from_vars(&split(), Topology::Split).unwrap();
        assert_eq!(
            config.upstreams.notify.as_ref().unwrap().authority(),
            "notify.internal:8080"
        );
    }

    #[test]
    fn all_in_one_reads_no_upstream_address_but_the_shell() {
        let vars = with(
            without(split(), &[CORE_URL, NOTIFY_URL, IDENTITY_URL, IDENTITY_INTERNAL_URL]),
            &[(SHELL_URL, "http://shell.internal:8080")],
        );
        let config = EdgeConfig::from_vars(&vars, Topology::AllInOne).unwrap();
        assert_eq!(config.upstreams.core, None);
        assert_eq!(config.upstreams.notify, None);
        assert_eq!(
            config.upstreams.shell.map(|u| u.authority()),
            Some("shell.internal:8080".to_owned())
        );
    }

    #[test]
    fn cli_url_is_optional() {
        let config = EdgeConfig::from_vars(&split(), Topology::Split).unwrap();
        assert_eq!(config.upstreams.cli, None);
        for topology in [Topology::Split, Topology::AllInOne] {
            let vars = with(split(), &[(CLI_URL, "http://kn-cli.internal:8080")]);
            let config = EdgeConfig::from_vars(&vars, topology).unwrap();
            assert_eq!(
                config.upstreams.cli.map(|u| u.authority()),
                Some("kn-cli.internal:8080".to_owned()),
                "{topology:?}"
            );
        }
        let invalid = with(split(), &[(CLI_URL, "https://kn-cli.internal")]);
        assert!(!problem(&invalid, Topology::Split, CLI_URL).is_empty());
    }

    #[test]
    fn upstream_urls_are_plain_http_without_a_path() {
        for bad in [
            "https://core.internal",
            "http://core.internal/api",
            "http://u:p@core.internal",
            "core.internal:8080",
            "http://core.internal?x=1",
        ] {
            let vars = with(split(), &[(CORE_URL, bad)]);
            assert!(
                EdgeConfig::from_vars(&vars, Topology::Split).is_err(),
                "{bad} should be refused"
            );
        }
        assert_eq!(
            UpstreamUrl::parse("http://core.internal").unwrap().authority(),
            "core.internal:80"
        );
    }

    #[test]
    fn proxy_required_needs_https_public_scheme() {
        let vars = with(split(), &[(PROXY_PROTOCOL, "required")]);
        assert_eq!(
            problem(&vars, Topology::Split, PUBLIC_SCHEME),
            "must be https when KN_EDGE_PROXY_PROTOCOL is required"
        );
        let vars = with(split(), &[(PROXY_PROTOCOL, "required"), (PUBLIC_SCHEME, "https")]);
        let config = EdgeConfig::from_vars(&vars, Topology::Split).unwrap();
        assert_eq!(config.proxy_protocol, ProxyProtocol::Required);
        assert_eq!(config.public_scheme, PublicScheme::Https);
        let vars = with(split(), &[(PROXY_PROTOCOL, "maybe")]);
        assert_eq!(
            problem(&vars, Topology::Split, PROXY_PROTOCOL),
            "must be off or required"
        );
    }

    #[test]
    fn threads_and_ports_are_bounded() {
        let vars = with(split(), &[(THREADS, "0")]);
        assert!(problem(&vars, Topology::Split, THREADS).contains("from 1 to 256"));
        let vars = with(split(), &[(THREADS, "4")]);
        assert_eq!(EdgeConfig::from_vars(&vars, Topology::Split).unwrap().threads, Some(4));
        let vars = with(split(), &[(HEALTH_PORT, "8080")]);
        assert_eq!(
            problem(&vars, Topology::Split, HEALTH_PORT),
            "must differ from SERVER_PORT"
        );
        // Kn-dev spec p9/10 R22: the TLS listener is optional and has its own port.
        assert_eq!(EdgeConfig::from_vars(&split(), Topology::Split).unwrap().tls_port, None);
        let vars = with(split(), &[(TLS_PORT, "8443")]);
        assert_eq!(
            EdgeConfig::from_vars(&vars, Topology::Split).unwrap().tls_port,
            Some(8443)
        );
        let vars = with(split(), &[(TLS_PORT, "8080")]);
        assert_eq!(
            problem(&vars, Topology::Split, TLS_PORT),
            "must differ from SERVER_PORT and KN_EDGE_HEALTH_PORT"
        );
        let vars = with(split(), &[(TLS_PORT, "9000"), (HEALTH_PORT, "9000")]);
        assert!(problem(&vars, Topology::Split, TLS_PORT).contains("KN_EDGE_HEALTH_PORT"));
    }

    #[test]
    fn signing_key_file_or_value_exactly_one() {
        let dir = std::env::temp_dir().join(format!("kn-edge-bootstrap-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("signing.pem");
        std::fs::write(&file, testing::signing_key_pem()).unwrap();
        let path = file.to_str().unwrap().to_owned();

        let both = with(split(), &[(SIGNING_KEY_FILE, &path)]);
        assert_eq!(
            problem(&both, Topology::Split, SIGNING_KEY),
            "must not be set together with KN_EDGE_ASSERTION_SIGNING_KEY_FILE"
        );
        let file_only = with(without(split(), &[SIGNING_KEY]), &[(SIGNING_KEY_FILE, &path)]);
        let config = EdgeConfig::from_vars(&file_only, Topology::Split).unwrap();
        assert!(
            config
                .assertion_signing_key
                .expose()
                .starts_with("-----BEGIN PRIVATE KEY-----")
        );
        let neither = without(split(), &[SIGNING_KEY]);
        assert_eq!(
            problem(&neither, Topology::Split, SIGNING_KEY_FILE),
            "is required (or KN_EDGE_ASSERTION_SIGNING_KEY)"
        );
        let unreadable = with(
            without(split(), &[SIGNING_KEY]),
            &[(SIGNING_KEY_FILE, dir.join("missing.pem").to_str().unwrap())],
        );
        assert_eq!(
            problem(&unreadable, Topology::Split, SIGNING_KEY_FILE),
            "must name a readable file"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn signing_key_must_be_p256_pkcs8_and_is_never_quoted() {
        let p384 = p384_pem();
        let vars = with(split(), &[(SIGNING_KEY, &p384)]);
        assert_eq!(
            problem(&vars, Topology::Split, SIGNING_KEY),
            "must be a P-256 PKCS#8 private key"
        );
        let sec1 = "-----BEGIN EC PRIVATE KEY-----\nAAAA\n-----END EC PRIVATE KEY-----";
        let vars = with(split(), &[(SIGNING_KEY, sec1)]);
        assert!(problem(&vars, Topology::Split, SIGNING_KEY).starts_with("SEC1"));
        let two = format!("{}{}", testing::signing_key_pem(), testing::signing_key_pem());
        let vars = with(split(), &[(SIGNING_KEY, &two)]);
        assert_eq!(
            problem(&vars, Topology::Split, SIGNING_KEY),
            "must be exactly one PKCS#8 PEM block"
        );
        let one_line = testing::signing_key_pem().replace('\n', "\\n");
        let vars = with(split(), &[(SIGNING_KEY, &one_line)]);
        assert!(EdgeConfig::from_vars(&vars, Topology::Split).is_ok());
        let errors = EdgeConfig::from_vars(&with(split(), &[(SIGNING_KEY, &p384)]), Topology::Split)
            .unwrap_err()
            .to_string();
        assert!(!errors.contains("MI"), "a problem quoted the key");
    }

    #[test]
    fn internal_token_follows_kn_config() {
        let vars = with(split(), &[("KN_INTERNAL_TOKEN", "short")]);
        assert_eq!(
            problem(&vars, Topology::Split, "KN_INTERNAL_TOKEN"),
            "must be 32-512 characters without whitespace"
        );
        let vars = without(split(), &["NATS_URL"]);
        assert_eq!(problem(&vars, Topology::Split, "NATS_URL"), "is required");
    }

    #[test]
    fn issuer_base_follows_spec_09a() {
        assert!(IssuerBase::parse("https://auth.example.test").is_ok());
        let with_path = IssuerBase::parse("https://example.test/auth").unwrap();
        assert_eq!(with_path.path(), "/auth");
        assert_eq!(with_path.path_segments(), ["auth"]);
        assert_eq!(with_path.tenant_issuer("acme"), "https://example.test/auth/acme");
        assert!(IssuerBase::parse("http://localhost:8080").is_ok());
        assert_eq!(
            IssuerBase::parse("https://Auth.Example.Test.:8443")
                .unwrap()
                .normalized_host(),
            "auth.example.test:8443"
        );
        assert_eq!(
            IssuerBase::parse("http://LocalHost:8080").unwrap().normalized_host(),
            "localhost:8080"
        );
        for bad in [
            "http://auth.example.test",
            "https://auth.example.test/",
            "https://u@auth.example.test",
            "https://auth.example.test?x",
            "https://auth.example.test#x",
            "auth.example.test",
        ] {
            assert!(IssuerBase::parse(bad).is_err(), "{bad} should be refused");
        }
    }

    #[test]
    fn split_refuses_unknown_kn_variables_and_all_in_one_leaves_that_to_bootstrap() {
        let vars = with(split(), &[("KN_EDGE_THREADZ", "4")]);
        assert!(problem(&vars, Topology::Split, "KN_EDGE_THREADZ").contains("not a known"));
        let all_in_one = without(vars, &[CORE_URL, NOTIFY_URL, IDENTITY_URL, IDENTITY_INTERNAL_URL]);
        assert!(EdgeConfig::from_vars(&all_in_one, Topology::AllInOne).is_ok());
        let schema_var = with(split(), &[("KN_ASSERTION_PUBLIC_KEYS", "x")]);
        assert!(EdgeConfig::from_vars(&schema_var, Topology::Split).is_ok());
    }

    #[test]
    fn vars_declare_every_name_with_its_rule() {
        assert!(kn_config::check_declared(&[VARS]).is_empty());
        let mut declared: Vec<_> = VARS.vars.iter().map(|v| v.name).collect();
        let mut names = NAMES.to_vec();
        declared.sort();
        names.sort();
        assert_eq!(declared, names);
        let proxy = VARS.vars.iter().find(|v| v.name == PROXY_PROTOCOL).unwrap();
        assert_eq!(proxy.default, Some("off"));
        assert_eq!(proxy.format, "off|required");
        assert!(
            VARS.vars
                .iter()
                .filter(|v| [SIGNING_KEY, SIGNING_KEY_FILE].contains(&v.name))
                .all(|v| v.secret)
        );
    }
}
