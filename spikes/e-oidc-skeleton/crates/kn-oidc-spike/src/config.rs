//! Bootstrap config (one typed struct, validated at start-up; CLAUDE.md rule 6) and the seed
//! data the in-memory store starts from (clients, users, lifetime settings).
//!
//! In Kelta Next the seed data is not a file: clients come from the registered-client and
//! connected-app tables, users from `core-identity-data`, and lifetimes from the settings
//! service with these values as seeded defaults (rule 1).

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::secret::Secret;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {0}: {1}")]
    Read(PathBuf, std::io::Error),
    #[error("invalid config {0}: {1}")]
    Parse(PathBuf, serde_json::Error),
    #[error("invalid config: {0}")]
    Invalid(String),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BootstrapConfig {
    /// Exact issuer URL: https, no query, no fragment, no trailing slash.
    pub issuer: String,
    pub bind: SocketAddr,
    /// Required unless the issuer is a loopback http URL (tests).
    pub tls: Option<TlsConfig>,
    /// Today's `JWK_SET` value, as a file.
    pub jwk_set_path: PathBuf,
    pub seed_path: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TlsConfig {
    pub cert_pem: PathBuf,
    pub key_pem: PathBuf,
}

impl BootstrapConfig {
    pub fn load(path: &PathBuf) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|e| ConfigError::Read(path.clone(), e))?;
        let cfg: Self =
            serde_json::from_str(&text).map_err(|e| ConfigError::Parse(path.clone(), e))?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        validate_issuer(&self.issuer, self.tls.is_some())
    }
}

pub fn validate_issuer(issuer: &str, tls: bool) -> Result<(), ConfigError> {
    let url = url::Url::parse(issuer)
        .map_err(|e| ConfigError::Invalid(format!("issuer is not a URL: {e}")))?;
    if url.query().is_some() || url.fragment().is_some() || issuer.ends_with('/') {
        return Err(ConfigError::Invalid(
            "issuer must have no query, fragment or trailing slash".into(),
        ));
    }
    let loopback = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    match url.scheme() {
        "https" if tls => Ok(()),
        "https" => Err(ConfigError::Invalid(
            "https issuer needs a `tls` block".into(),
        )),
        "http" if loopback => Ok(()),
        _ => Err(ConfigError::Invalid(
            "issuer must be https (http only on loopback, for tests)".into(),
        )),
    }
}

/// Lifetimes in seconds. Defaults are today's: Spring Authorization Server's code (5 min) and
/// ID-token (30 min) defaults, the platform client's access (1 h) and refresh (30 d) TTLs from
/// `ConnectedAppRegistrar`, and `spring.session.timeout` / `authenticated-timeout`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    pub authorization_code_ttl: i64,
    pub access_token_ttl: i64,
    pub id_token_ttl: i64,
    pub refresh_token_ttl: i64,
    /// Sign-in in progress (login form, saved authorization request).
    pub pending_login_ttl: i64,
    /// Idle timeout of a signed-in session.
    pub session_idle_ttl: i64,
    /// `acr` of a password sign-in, the only method this skeleton has. Kelta Next takes acr
    /// values from the `auth-methods` catalog (password, MFA, federation).
    pub password_acr: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            authorization_code_ttl: 300,
            access_token_ttl: 3600,
            id_token_ttl: 1800,
            refresh_token_ttl: 30 * 24 * 3600,
            pending_login_ttl: 1800,
            session_idle_ttl: 8 * 3600,
            password_acr: "password".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    ClientSecretBasic,
    ClientSecretPost,
    None,
}

impl AuthMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            AuthMethod::ClientSecretBasic => "client_secret_basic",
            AuthMethod::ClientSecretPost => "client_secret_post",
            AuthMethod::None => "none",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantType {
    AuthorizationCode,
    RefreshToken,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Client {
    pub client_id: String,
    /// Absent for a public client. Kelta Next stores a `{bcrypt}`/argon2 hash, never the value.
    #[serde(default)]
    pub client_secret: Option<Secret<String>>,
    pub auth_methods: BTreeSet<AuthMethod>,
    /// Exact-match list. Today's `PlatformRedirectUriValidator` also allows tenant-scoped paths
    /// under the UI origin and loopback ports for the CLI; that is a 09a spec item.
    pub redirect_uris: Vec<String>,
    pub grant_types: BTreeSet<GrantType>,
    pub scopes: BTreeSet<String>,
    #[serde(default)]
    pub require_pkce: bool,
    #[serde(default)]
    pub access_token_ttl: Option<i64>,
    #[serde(default)]
    pub refresh_token_ttl: Option<i64>,
    /// Claims this client always gets in its ID tokens (when the user has them and, for
    /// standard claims, the grant's scope covers them). Today's platform UI reads `email`,
    /// `name` and `preferred_username` from the ID token, and `KeltaTokenCustomizer` adds the
    /// tenant claims for every client; here that is per-client data. Default: none, which is
    /// the OIDC default (scope claims come from `/userinfo`).
    #[serde(default)]
    pub id_token_claims: Vec<String>,
}

impl Client {
    pub fn is_public(&self) -> bool {
        self.auth_methods.contains(&AuthMethod::None)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct User {
    pub username: String,
    /// Kelta Next verifies `{bcrypt}` / `{argon2}` hashes (spike g); the seed holds plaintext.
    pub password: Secret<String>,
    pub sub: String,
    /// Standard claims (OIDC Core 5.1) this user has.
    pub claims: Map<String, Value>,
    /// Kelta claims carried in tokens today (`KeltaTokenCustomizer`).
    pub tenant_id: String,
    pub profile_id: String,
    pub profile_name: String,
    pub user_type: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seed {
    #[serde(default, rename = "_comment")]
    pub comment: Option<String>,
    #[serde(default)]
    pub settings: Settings,
    pub clients: Vec<Client>,
    pub users: Vec<User>,
}

impl Seed {
    pub fn load(path: &PathBuf) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|e| ConfigError::Read(path.clone(), e))?;
        let seed: Self =
            serde_json::from_str(&text).map_err(|e| ConfigError::Parse(path.clone(), e))?;
        seed.validate()?;
        Ok(seed)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        let mut ids = BTreeSet::new();
        for c in &self.clients {
            if !ids.insert(&c.client_id) {
                return Err(ConfigError::Invalid(format!(
                    "duplicate client {}",
                    c.client_id
                )));
            }
            if c.auth_methods.is_empty() || c.redirect_uris.is_empty() {
                return Err(ConfigError::Invalid(format!(
                    "client {} needs auth_methods and redirect_uris",
                    c.client_id
                )));
            }
            if c.is_public() {
                if c.auth_methods.len() != 1 || c.client_secret.is_some() || !c.require_pkce {
                    return Err(ConfigError::Invalid(format!(
                        "public client {} must use only `none`, have no secret and require PKCE",
                        c.client_id
                    )));
                }
            } else if c.client_secret.is_none() {
                return Err(ConfigError::Invalid(format!(
                    "confidential client {} has no secret",
                    c.client_id
                )));
            }
            if !c.scopes.contains("openid") {
                return Err(ConfigError::Invalid(format!(
                    "client {} must allow the openid scope",
                    c.client_id
                )));
            }
            for uri in &c.redirect_uris {
                let u = url::Url::parse(uri).map_err(|e| {
                    ConfigError::Invalid(format!("client {} redirect_uri {uri}: {e}", c.client_id))
                })?;
                if u.fragment().is_some() {
                    return Err(ConfigError::Invalid(format!(
                        "redirect_uri {uri} has a fragment"
                    )));
                }
            }
        }
        let mut names = BTreeSet::new();
        for u in &self.users {
            if !names.insert(&u.username) {
                return Err(ConfigError::Invalid(format!(
                    "duplicate user {}",
                    u.username
                )));
            }
        }
        Ok(())
    }

    pub fn client(&self, client_id: &str) -> Option<&Client> {
        self.clients.iter().find(|c| c.client_id == client_id)
    }

    pub fn user_by_name(&self, username: &str) -> Option<&User> {
        self.users.iter().find(|u| u.username == username)
    }

    pub fn user_by_sub(&self, sub: &str) -> Option<&User> {
        self.users.iter().find(|u| u.sub == sub)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issuer_rules() {
        assert!(validate_issuer("https://op.example.test", true).is_ok());
        assert!(validate_issuer("https://op.example.test", false).is_err());
        assert!(validate_issuer("https://op.example.test/", true).is_err());
        assert!(validate_issuer("http://op.example.test", false).is_err());
        assert!(validate_issuer("http://127.0.0.1:8080", false).is_ok());
    }
}
