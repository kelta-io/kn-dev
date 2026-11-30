//! APNs over HTTP/2 with token-based authentication (kn-dev spec p8/02 R52).
//!
//! The key is the `apns` platform credential bound to the app id, read from core's vault
//! capability `notify.apns` (`core_client::Client::apns_key`). It lives only inside [`Key`], which
//! has no `Debug`, `Display` or `Serialize`; the provider token it signs (ES256, header
//! `{alg, kid}`, claims `{iss, iat}`) is cached per app id and signed again after
//! [`TOKEN_LIFETIME`], or at once after a `403 InvalidProviderToken` or `ExpiredProviderToken`.
//!
//! The endpoints are the platform guard settings `notify.push.apns.production-url` and
//! `.sandbox-url`: no tenant names a host, so the send needs no egress policy. TLS verifies the
//! certificate against the webpki roots plus `KN_TLS_EXTRA_CA_FILE`, and ALPN offers `h2` only.
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use kn_config::Secret;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A provider token is signed again after this long (Apple refuses one older than an hour and
/// one refreshed more often than every 20 minutes).
pub const TOKEN_LIFETIME: Duration = Duration::from_secs(30 * 60);

/// The APNs token-signing key of one app. No `Debug`: the private half never leaves.
pub struct Key {
    team_id: String,
    key_id: String,
    pair: kn_jose::SigningKey,
}

impl Key {
    /// The key of Apple's `.p8` file (a P-256 PKCS#8 PEM, or its base64 body), for the team and
    /// key ids. `None` for anything else; the error names nothing.
    pub fn new(team_id: String, key_id: String, auth_key: &Secret<String>) -> Option<Self> {
        let valid_id = |id: &str| {
            id.len() == 10
                && id
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        };
        if !valid_id(&team_id) || !valid_id(&key_id) {
            return None;
        }
        let body: String = auth_key
            .expose()
            .lines()
            .map(str::trim)
            .filter(|line| !line.starts_with("-----"))
            .collect();
        let der = Secret::new(STANDARD.decode(body.as_bytes()).ok()?);
        let pair = kn_jose::SigningKey::from_pkcs8(&der).ok()?;
        Some(Self {
            team_id,
            key_id,
            pair,
        })
    }

    /// The provider token for `iat` (Unix seconds).
    pub fn provider_token(&self, iat: i64) -> Option<String> {
        let header = serde_json::json!({"alg": "ES256", "kid": self.key_id});
        let claims = serde_json::json!({"iss": self.team_id, "iat": iat});
        let signing_input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let signature = self.pair.sign_bytes(signing_input.as_bytes()).ok()?;
        Some(format!(
            "{signing_input}.{}",
            URL_SAFE_NO_PAD.encode(signature)
        ))
    }
}

/// Which APNs environment a device token belongs to (its `aps-environment`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Environment {
    /// `api.push.apple.com`.
    Production,
    /// `api.sandbox.push.apple.com`.
    Sandbox,
}

impl Environment {
    /// The stored and served spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Production => "production",
            Self::Sandbox => "sandbox",
        }
    }
    /// The stored spelling back, else `None`.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "production" => Some(Self::Production),
            "sandbox" => Some(Self::Sandbox),
            _ => None,
        }
    }
}

/// One notification to one device.
pub struct Notification<'a> {
    /// The APNs base URL of the device's environment (a platform setting).
    pub base: &'a url::Url,
    /// `<TEAMID>.<bundle id>`; the topic is the bundle id.
    pub app_id: &'a str,
    /// The device token, lower-case hex.
    pub device_token: &'a Secret<String>,
    /// The payload bytes (`push-message.v1`'s `apnsPayload`).
    pub payload: &'a [u8],
    /// `apns-collapse-id`: the push message's id, so a retried send replaces, never repeats.
    pub collapse_id: &'a str,
    /// The whole request's deadline (`notify.push.apns.timeout-ms`).
    pub timeout: Duration,
}

/// What one send did. No variant keeps Apple's body beyond its reason code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// `200`: delivered to APNs.
    Delivered,
    /// The device is gone (`410 Unregistered`, `400 BadDeviceToken`, `400 DeviceTokenNotForTopic`):
    /// its row is deleted.
    Unregistered,
    /// The provider token was refused (`403 InvalidProviderToken`, `ExpiredProviderToken`): sign a
    /// new one and retry this send once.
    TokenRefused,
    /// `429`, a `5xx`, a timeout or a transport failure: retried with the backoff.
    Temporary,
    /// Any other answer: the message fails for this device, nothing is retried.
    Rejected,
}

/// The reason member of Apple's error body, bounded; `None` when absent or malformed.
fn reason(body: &[u8]) -> Option<String> {
    if body.len() > 4096 {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let reason = value.get("reason")?.as_str()?;
    (reason.len() <= 64 && reason.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| reason.to_owned())
}

/// The outcome of an answer's status and body (Apple's "Handling notification responses").
pub fn outcome(status: u16, body: &[u8]) -> Outcome {
    let reason = reason(body);
    match (status, reason.as_deref()) {
        (200, _) => Outcome::Delivered,
        (410, _) => Outcome::Unregistered,
        (400, Some("BadDeviceToken" | "DeviceTokenNotForTopic")) => Outcome::Unregistered,
        (403, Some("InvalidProviderToken" | "ExpiredProviderToken")) => Outcome::TokenRefused,
        (429 | 500..=599, _) => Outcome::Temporary,
        _ => Outcome::Rejected,
    }
}

struct Token {
    value: Secret<String>,
    signed: Instant,
}

/// The APNs client of a process: one HTTP/2 connection pool, the provider tokens by app id.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    tokens: Arc<Mutex<HashMap<String, Arc<Token>>>>,
}

impl Client {
    /// An HTTP/2-only client trusting `roots`; `None` when no TLS configuration can be made.
    pub fn new(roots: &kn_egress::Roots) -> Option<Self> {
        let mut tls = roots.client_config().ok()?;
        tls.alpn_protocols = vec![b"h2".to_vec()];
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .https_only(true)
            .http2_prior_knowledge()
            .tls_backend_preconfigured(tls)
            .build()
            .ok()?;
        Some(Self {
            http,
            tokens: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// The cached provider token of `app_id`, if still fresh.
    pub fn cached_token(&self, app_id: &str) -> Option<Secret<String>> {
        let tokens = self.tokens.lock().ok()?;
        let token = tokens.get(app_id)?;
        (token.signed.elapsed() < TOKEN_LIFETIME).then(|| Secret::new(token.value.expose().clone()))
    }

    /// Signs and caches a new provider token for `app_id`.
    pub fn sign_token(&self, app_id: &str, key: &Key) -> Option<Secret<String>> {
        let iat = jiff::Timestamp::now().as_second();
        let value = key.provider_token(iat)?;
        if let Ok(mut tokens) = self.tokens.lock() {
            tokens.insert(
                app_id.to_owned(),
                Arc::new(Token {
                    value: Secret::new(value.clone()),
                    signed: Instant::now(),
                }),
            );
        }
        Some(Secret::new(value))
    }

    /// Forgets `app_id`'s token (after APNs refused it).
    pub fn drop_token(&self, app_id: &str) {
        if let Ok(mut tokens) = self.tokens.lock() {
            tokens.remove(app_id);
        }
    }

    /// One `POST {base}/3/device/{token}` within the notification's deadline.
    pub async fn send(&self, notification: &Notification<'_>, token: &Secret<String>) -> Outcome {
        let Some((_, topic)) = notification.app_id.split_once('.') else {
            return Outcome::Rejected;
        };
        let Ok(url) = notification
            .base
            .join(&format!("3/device/{}", notification.device_token.expose()))
        else {
            return Outcome::Rejected;
        };
        let request = self
            .http
            .post(url)
            .bearer_auth(token.expose())
            .header("apns-topic", topic)
            .header("apns-push-type", "alert")
            .header("apns-priority", "10")
            .header("apns-expiration", "0")
            .header("apns-collapse-id", notification.collapse_id)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(notification.payload.to_vec());
        let answer = tokio::time::timeout(notification.timeout, async {
            let response = request.send().await.ok()?;
            let status = response.status().as_u16();
            let mut body = Vec::new();
            let mut response = response;
            while let Ok(Some(chunk)) = response.chunk().await {
                if body.len() + chunk.len() > 4096 {
                    break;
                }
                body.extend_from_slice(&chunk);
            }
            Some((status, body))
        })
        .await;
        match answer {
            Ok(Some((status, body))) => outcome(status, &body),
            _ => Outcome::Temporary,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
