//! JWT check (HS256 / ES256 test keys). The key is chosen by `kid`, and the token's `alg` must
//! equal the key's algorithm, so an HS256 token can never be verified with an ES256 public key
//! used as an HMAC secret. Tenant-claim rules follow the reference (`missing_tenant_claim`,
//! `tenant_mismatch`, refresh tokens refused). PATs (`klt_…`) are a stub: they belong to the
//! NATS-KV revocation work (spike h).

use std::collections::HashMap;

use base64::Engine;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;

use crate::config::{ConfigError, JwtKeyConfig};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Principal {
    pub username: String,
    /// email, else preferred_username, else sub (reference `HeaderTransformationFilter`)
    pub user_id: String,
    pub user_type: String,
    pub groups: Vec<String>,
    pub tenant_id: Option<String>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AuthError {
    #[error("missing_token")]
    MissingToken,
    #[error("malformed_token")]
    Malformed,
    #[error("unknown_key")]
    UnknownKid,
    #[error("alg_mismatch")]
    AlgMismatch,
    #[error("invalid_token")]
    Invalid,
    #[error("token_expired")]
    Expired,
    #[error("missing_tenant_claim")]
    MissingTenantClaim,
    #[error("tenant_mismatch")]
    TenantMismatch,
    #[error("refresh_token_not_allowed")]
    RefreshToken,
    #[error("pat_not_supported_in_spike")]
    Pat,
}

#[derive(Debug, Deserialize)]
struct Claims {
    sub: Option<String>,
    email: Option<String>,
    preferred_username: Option<String>,
    tenant_id: Option<String>,
    user_type: Option<String>,
    #[serde(default)]
    groups: Vec<String>,
    token_type: Option<String>,
}

struct Key {
    alg: Algorithm,
    key: DecodingKey,
}

pub struct JwtVerifier {
    keys: HashMap<String, Key>,
}

impl JwtVerifier {
    pub fn from_config(cfg: &[JwtKeyConfig]) -> Result<Self, ConfigError> {
        let mut keys = HashMap::new();
        for k in cfg {
            let bad = |m: &str| ConfigError::BadKey(k.kid.clone(), m.to_string());
            let (alg, key) = match k.alg.as_str() {
                "HS256" => {
                    let s = k.secret_b64.as_deref().ok_or_else(|| bad("secret_b64 missing"))?;
                    let raw = base64::engine::general_purpose::STANDARD
                        .decode(s)
                        .map_err(|e| bad(&e.to_string()))?;
                    if raw.len() < 32 {
                        return Err(bad("HS256 secret shorter than 32 bytes"));
                    }
                    (Algorithm::HS256, DecodingKey::from_secret(&raw))
                }
                "ES256" => {
                    let pem = k.public_pem.as_deref().ok_or_else(|| bad("public_pem missing"))?;
                    let key =
                        DecodingKey::from_ec_pem(pem.as_bytes()).map_err(|e| bad(&e.to_string()))?;
                    (Algorithm::ES256, key)
                }
                other => return Err(bad(&format!("unsupported alg {other}"))),
            };
            keys.insert(k.kid.clone(), Key { alg, key });
        }
        Ok(JwtVerifier { keys })
    }

    /// Validates `Authorization` and applies the tenant rules for `tenant` (the URL tenant).
    pub fn authenticate(
        &self,
        authorization: Option<&[u8]>,
        tenant: Option<&str>,
    ) -> Result<Principal, AuthError> {
        let raw = authorization.ok_or(AuthError::MissingToken)?;
        let raw = std::str::from_utf8(raw).map_err(|_| AuthError::Malformed)?;
        let token = raw
            .strip_prefix("Bearer ")
            .or_else(|| raw.strip_prefix("bearer "))
            .ok_or(AuthError::Malformed)?
            .trim();
        if token.starts_with("klt_") {
            return Err(AuthError::Pat);
        }
        let header = decode_header(token).map_err(|_| AuthError::Malformed)?;
        let kid = header.kid.ok_or(AuthError::UnknownKid)?;
        let key = self.keys.get(&kid).ok_or(AuthError::UnknownKid)?;
        if header.alg != key.alg {
            return Err(AuthError::AlgMismatch);
        }
        let mut v = Validation::new(key.alg);
        v.set_required_spec_claims(&["exp"]);
        v.validate_aud = false;
        v.leeway = 30;
        let data = decode::<Claims>(token, &key.key, &v).map_err(|e| match e.kind() {
            jsonwebtoken::errors::ErrorKind::ExpiredSignature => AuthError::Expired,
            _ => AuthError::Invalid,
        })?;
        let c = data.claims;
        if c.token_type.as_deref() == Some("refresh") {
            return Err(AuthError::RefreshToken);
        }
        if let Some(t) = tenant {
            match c.tenant_id.as_deref() {
                None => return Err(AuthError::MissingTenantClaim),
                Some(ct) if ct != t => return Err(AuthError::TenantMismatch),
                _ => {}
            }
        }
        let username = c
            .preferred_username
            .clone()
            .or_else(|| c.email.clone())
            .or_else(|| c.sub.clone())
            .unwrap_or_default();
        let user_id = c
            .email
            .filter(|s| !s.is_empty())
            .or(c.preferred_username.filter(|s| !s.is_empty()))
            .unwrap_or_else(|| username.clone());
        Ok(Principal {
            username,
            user_id,
            user_type: c
                .user_type
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "INTERNAL".to_string()),
            groups: c.groups,
            tenant_id: c.tenant_id,
        })
    }
}
