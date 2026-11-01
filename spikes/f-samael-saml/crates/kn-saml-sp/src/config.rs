//! Typed bootstrap config. One JSON file; the SP refuses to start if it does not parse.
//! In Kelta Next the provider list is tenant metadata (`saml-providers`) fed by `ConfigChanged`;
//! here it is static and `POST /__spike/providers/{reg}/reload` stands in for the broadcast.

use serde::Deserialize;
use std::net::SocketAddr;
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize)]
pub struct BootstrapConfig {
    pub listen: SocketAddr,
    /// Public base URL, e.g. `http://127.0.0.1:18480`. Entity id, ACS and SLO URLs derive from it.
    pub base_url: String,
    /// Platform SP signing pair (today's `kelta.auth.saml.sp-signing-*`): X.509 PEM + PKCS#8 PEM.
    pub sp_signing_cert_pem: PathBuf,
    pub sp_signing_key_pem: PathBuf,
    /// Separate decryption pair (new; today's SP has no decryption credential).
    pub sp_encryption_cert_pem: PathBuf,
    pub sp_encryption_key_pem: PathBuf,
    pub providers: Vec<ProviderConfig>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Binding {
    #[default]
    Redirect,
    Post,
}

/// One tenant SAML IdP. Field names follow today's `saml_provider` columns; fields marked
/// "new" are settings today's Kelta does not have.
#[derive(Debug, Clone, Deserialize)]
pub struct ProviderConfig {
    pub tenant_id: String,
    pub provider_id: String,
    pub name: String,
    pub registration_id: String,
    /// new: import the IdP from its metadata URL (fetched with a 5 s timeout) ...
    pub idp_metadata_url: Option<String>,
    /// new: ... or from a metadata XML file.
    pub idp_metadata_file: Option<PathBuf>,
    /// today's inline columns (used when no metadata is given).
    pub idp_entity_id: Option<String>,
    pub sso_url: Option<String>,
    pub slo_url: Option<String>,
    /// today: one PEM. new: a list, so a rollover can trust old + new.
    #[serde(default)]
    pub idp_certificates: Vec<String>,
    pub name_id_format: Option<String>,
    pub email_attribute: Option<String>,
    /// new
    pub first_name_attribute: Option<String>,
    /// new
    pub last_name_attribute: Option<String>,
    /// new (today only `profile_attribute`)
    pub groups_attribute: Option<String>,
    pub profile_attribute: Option<String>,
    /// new: today's Spring SP always accepts unsolicited responses.
    #[serde(default)]
    pub allow_idp_initiated: bool,
    /// today: on when the platform SP keypair is configured.
    #[serde(default = "default_true")]
    pub sign_authn_requests: bool,
    /// new: today is Redirect only.
    #[serde(default)]
    pub authn_request_binding: Binding,
    /// new: reject plaintext assertions for this IdP.
    #[serde(default)]
    pub want_encrypted_assertions: bool,
    #[serde(default = "default_skew")]
    pub clock_skew_seconds: i64,
    /// samael's `max_issue_delay`: IssueInstant older than this is refused.
    #[serde(default = "default_issue_delay")]
    pub max_issue_delay_seconds: i64,
}

fn default_true() -> bool {
    true
}
fn default_skew() -> i64 {
    120
}
fn default_issue_delay() -> i64 {
    90
}

impl ProviderConfig {
    /// Today's registration id shape: `{tenantId}:{providerId}`.
    pub fn registration_key(&self) -> String {
        format!("{}:{}", self.tenant_id, self.provider_id)
    }
}

impl BootstrapConfig {
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let raw = std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let cfg: Self = serde_json::from_str(&raw).map_err(|e| format!("parse config: {e}"))?;
        if !cfg.base_url.starts_with("http") {
            return Err("base_url must be absolute http(s)".into());
        }
        let mut seen = std::collections::HashSet::new();
        for p in &cfg.providers {
            if !seen.insert(p.registration_key()) {
                return Err(format!("duplicate provider {}", p.registration_key()));
            }
        }
        Ok(cfg)
    }
}
