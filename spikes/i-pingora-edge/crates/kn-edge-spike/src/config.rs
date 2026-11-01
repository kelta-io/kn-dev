//! The one typed bootstrap config (rule 6). Loaded from the JSON file named by `KN_EDGE_CONFIG`
//! and validated at startup; a missing or invalid value refuses to start. Everything that would
//! be tenant/operator data in `kn-edge` (routes, tenants, domains) is in the route table instead,
//! which is hot-swapped (see `routes.rs`).

use std::path::PathBuf;

use ipnet::IpNet;
use serde::Deserialize;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("KN_EDGE_CONFIG is not set")]
    MissingEnv,
    #[error("cannot read {0}: {1}")]
    Read(PathBuf, std::io::Error),
    #[error("invalid config: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("invalid trusted proxy entry '{0}'")]
    BadCidr(String),
    #[error("invalid jwt key '{0}': {1}")]
    BadKey(String, String),
}

/// What to do with a PROXY-protocol listener connection whose socket peer is not trusted.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UntrustedPolicy {
    /// Serve it as a direct connection (client IP = socket peer); a PROXY header from it is
    /// refused (connection closed).
    Direct,
    /// Close every connection from an untrusted peer.
    Refuse,
}

#[derive(Debug, Clone, Deserialize)]
pub struct JwtKeyConfig {
    pub kid: String,
    /// `HS256` or `ES256`
    pub alg: String,
    /// HS256: base64 (standard) secret
    pub secret_b64: Option<String>,
    /// ES256: SPKI PEM public key
    pub public_pem: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EdgeConfig {
    /// Main listener: HTTP/1.1 + h2c, PROXY protocol aware.
    pub listen: String,
    /// Health/metrics listener (no PROXY protocol, so kubelet probes work).
    pub health_listen: String,
    /// CIDRs (or bare addresses) of proxies allowed to send PROXY headers / X-Forwarded-For.
    #[serde(default)]
    pub trusted_proxies: Vec<String>,
    /// When true, a trusted peer MUST send a PROXY v1/v2 header (HAProxy `accept-proxy`).
    #[serde(default)]
    pub proxy_protocol: bool,
    #[serde(default = "default_untrusted")]
    pub untrusted_policy: UntrustedPolicy,
    #[serde(default = "default_pp_timeout")]
    pub proxy_header_timeout_ms: u64,
    pub routes_file: PathBuf,
    #[serde(default = "default_poll")]
    pub routes_poll_ms: u64,
    #[serde(default)]
    pub jwt_keys: Vec<JwtKeyConfig>,
    /// Defaults applied to routes that do not set their own.
    #[serde(default = "default_connect")]
    pub connect_timeout_ms: u64,
    #[serde(default = "default_read")]
    pub read_timeout_ms: u64,
    #[serde(default = "default_write")]
    pub write_timeout_ms: u64,
    /// Accept HTTP/2 cleartext (prior knowledge) on the main listener.
    #[serde(default = "default_true")]
    pub h2c: bool,
    /// Per-connection L4 read buffer on the main listener (pingora default 64 KiB).
    pub downstream_read_buffer_kib: Option<usize>,
    /// Downstream HTTP/1 keep-alive idle timeout.
    #[serde(default = "default_keepalive")]
    pub downstream_keepalive_s: u64,
}

fn default_true() -> bool {
    true
}
fn default_untrusted() -> UntrustedPolicy {
    UntrustedPolicy::Direct
}
fn default_pp_timeout() -> u64 {
    3000
}
fn default_poll() -> u64 {
    250
}
fn default_connect() -> u64 {
    2000
}
fn default_read() -> u64 {
    60_000
}
fn default_write() -> u64 {
    60_000
}
fn default_keepalive() -> u64 {
    60
}

impl EdgeConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        let path = std::env::var_os("KN_EDGE_CONFIG").ok_or(ConfigError::MissingEnv)?;
        let path = PathBuf::from(path);
        let text = std::fs::read_to_string(&path).map_err(|e| ConfigError::Read(path, e))?;
        let cfg: EdgeConfig = serde_json::from_str(&text)?;
        cfg.trusted_nets()?;
        crate::auth::JwtVerifier::from_config(&cfg.jwt_keys)?;
        Ok(cfg)
    }

    pub fn trusted_nets(&self) -> Result<Vec<IpNet>, ConfigError> {
        self.trusted_proxies
            .iter()
            .map(|s| {
                let s = s.trim();
                s.parse::<IpNet>()
                    .or_else(|_| s.parse::<std::net::IpAddr>().map(IpNet::from))
                    .map_err(|_| ConfigError::BadCidr(s.to_string()))
            })
            .collect()
    }
}
