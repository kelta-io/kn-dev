//! FCM HTTP v1 for Android devices (kn-dev spec p10/13 R40-R42).
//!
//! The key is the `fcm-service-account` platform credential bound to the app id, read through
//! core's vault capability `notify.fcm` ([`crate::core_client::Client::fcm_account`]). It lives
//! only inside [`Account`], which has no `Debug`, `Display` or `Serialize`. The worker signs an
//! RS256 JWT-bearer grant, exchanges it at `notify.push.fcm.token-url` for an access token, keeps
//! that token **in memory only** until 60 s before its expiry, and sends one HTTP v1 request per
//! device under `notify.push.fcm.timeout-ms` (rule 8: both calls). Both URLs are platform guard
//! settings, so no tenant names a host.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use kn_config::Secret;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The scope of the grant.
pub const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
/// A cached access token is dropped this long before it expires.
pub const EARLY: Duration = Duration::from_secs(60);
const GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";

/// A service account: what the grant is signed with. No `Debug`, `Display` or `Serialize`.
pub struct Account {
    /// The Firebase project.
    pub project_id: String,
    client_email: String,
    key: aws_lc_rs::rsa::KeyPair,
}

impl Account {
    /// Parses the PKCS#8 PEM; `None` when it is not an RSA key or a property is out of shape.
    pub fn new(
        project_id: String,
        client_email: String,
        private_key: &Secret<String>,
    ) -> Option<Self> {
        let project = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-';
        if project_id.is_empty()
            || project_id.len() > 30
            || !project_id.bytes().all(project)
            || !client_email.contains('@')
            || client_email.len() > 254
        {
            return None;
        }
        let body: String = private_key
            .expose()
            .lines()
            .map(str::trim)
            .filter(|line| !line.starts_with("-----"))
            .collect();
        let der = Secret::new(STANDARD.decode(body.as_bytes()).ok()?);
        let key = aws_lc_rs::rsa::KeyPair::from_pkcs8(der.expose()).ok()?;
        Some(Self {
            project_id,
            client_email,
            key,
        })
    }

    /// The signed JWT-bearer grant for `token_url` issued at `iat` (seconds).
    pub fn grant(&self, token_url: &str, iat: i64) -> Option<String> {
        let header = json!({"alg": "RS256", "typ": "JWT"});
        let claims = json!({
            "iss": self.client_email,
            "scope": SCOPE,
            "aud": token_url,
            "iat": iat,
            "exp": iat + 3600,
        });
        let signing_input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let mut signature = vec![0_u8; self.key.public_modulus_len()];
        self.key
            .sign(
                &aws_lc_rs::signature::RSA_PKCS1_SHA256,
                &aws_lc_rs::rand::SystemRandom::new(),
                signing_input.as_bytes(),
                &mut signature,
            )
            .ok()?;
        Some(format!(
            "{signing_input}.{}",
            URL_SAFE_NO_PAD.encode(signature)
        ))
    }
}

/// A provider-supplied delay in seconds or as an HTTP date, bounded to one hour.
fn retry_delay(value: &str, now: std::time::SystemTime) -> Option<Duration> {
    let value = value.trim();
    let delay = value
        .parse::<u64>()
        .ok()
        .map(Duration::from_secs)
        .or_else(|| {
            let until = httpdate::parse_http_date(value).ok()?;
            Some(until.duration_since(now).unwrap_or_default())
        })?;
    Some(delay.min(Duration::from_secs(3600)))
}

/// How one device's request ended (R41).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// FCM accepted it.
    Delivered,
    /// The token is gone (`UNREGISTERED`, or `INVALID_ARGUMENT` naming the token): delete the device.
    Unregistered,
    /// `401` or `403`: drop the cached access token once and retry.
    TokenRefused,
    /// `429`, `5xx` or no answer: retried with backoff.
    Temporary,
    /// Refused for good.
    Rejected,
}

/// FCM's answer, by status and body (R41).
pub fn outcome(status: u16, body: &[u8]) -> Outcome {
    let value: Value = if body.len() <= 8192 {
        serde_json::from_slice(body).unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let details = value
        .pointer("/error/details")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let code = details
        .iter()
        .find_map(|detail| detail.get("errorCode").and_then(Value::as_str));
    let names_token = details.iter().any(|detail| {
        detail
            .get("fieldViolations")
            .and_then(Value::as_array)
            .is_some_and(|violations| {
                violations.iter().any(|violation| {
                    violation
                        .get("field")
                        .and_then(Value::as_str)
                        .is_some_and(|field| field.ends_with("token"))
                })
            })
    });
    match status {
        200 => Outcome::Delivered,
        404 => Outcome::Unregistered,
        400 if code == Some("UNREGISTERED") || names_token => Outcome::Unregistered,
        401 | 403 => Outcome::TokenRefused,
        429 | 500..=599 => Outcome::Temporary,
        _ if code == Some("UNREGISTERED") => Outcome::Unregistered,
        _ => Outcome::Rejected,
    }
}

/// What one request is made of; no variable, record or recipient data (R42).
pub struct Parts<'a> {
    /// The rendered title.
    pub title: &'a str,
    /// The rendered body.
    pub body: &'a str,
    /// The template key: the notification's `tag`.
    pub template_key: &'a str,
    /// The tenant's app URL.
    pub workspace: &'a str,
    /// The inbox row's id when there is one, else the push message's.
    pub notification_id: uuid::Uuid,
    /// The route a tap opens.
    pub route: &'a str,
    /// Its params.
    pub params: &'a Value,
    /// R36's collapse key.
    pub collapse_key: Option<&'a str>,
}

/// The `message` of the v1 request for `token`; `validate_only` is the credential test's (R40).
pub fn message(parts: &Parts<'_>, token: &str, validate_only: bool) -> Value {
    let mut android = json!({"notification": {"tag": parts.template_key}});
    if let Some(key) = parts.collapse_key {
        android["collapse_key"] = json!(key);
    }
    let mut request = json!({
        "message": {
            "token": token,
            "notification": {"title": parts.title, "body": parts.body},
            "data": {
                "workspace": parts.workspace,
                "notificationId": parts.notification_id.to_string(),
                "route": parts.route,
                "params": parts.params.to_string(),
            },
            "android": android,
        }
    });
    if validate_only {
        request["validate_only"] = json!(true);
    }
    request
}

struct Cached {
    token: Secret<String>,
    until: Instant,
}

/// The HTTP client and the in-memory access-token cache of one process.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    tokens: Arc<Mutex<HashMap<String, Arc<Cached>>>>,
}

impl Client {
    /// A client trusting `roots`; `None` when no TLS configuration can be made.
    pub fn new(roots: &kn_egress::Roots) -> Option<Self> {
        let tls = roots.client_config().ok()?;
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .https_only(true)
            .tls_backend_preconfigured(tls)
            .build()
            .ok()?;
        Some(Self {
            http,
            tokens: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// The cached access token of `app_id`, unless it expires within [`EARLY`].
    pub fn cached(&self, app_id: &str) -> Option<Secret<String>> {
        let tokens = self.tokens.lock().ok()?;
        let cached = tokens.get(app_id)?;
        (Instant::now() < cached.until).then(|| Secret::new(cached.token.expose().clone()))
    }

    /// Forgets the access token of `app_id` (after a `401` or `403`).
    pub fn drop_token(&self, app_id: &str) {
        if let Ok(mut tokens) = self.tokens.lock() {
            tokens.remove(app_id);
        }
    }

    /// Exchanges a grant for an access token and caches it in memory until 60 s before expiry.
    pub async fn exchange(
        &self,
        app_id: &str,
        account: &Account,
        token_url: &str,
        timeout: Duration,
    ) -> Result<Secret<String>, Outcome> {
        let iat = jiff::Timestamp::now().as_second();
        let assertion = account.grant(token_url, iat).ok_or(Outcome::Rejected)?;
        let request = self
            .http
            .post(token_url)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(
                url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("grant_type", GRANT_TYPE)
                    .append_pair("assertion", &assertion)
                    .finish(),
            );
        let answer = tokio::time::timeout(timeout, async {
            let mut response = request.send().await.ok()?;
            let status = response.status().as_u16();
            let mut body = Vec::new();
            while let Ok(Some(chunk)) = response.chunk().await {
                if body.len() + chunk.len() > 16 * 1024 {
                    return None;
                }
                body.extend_from_slice(&chunk);
            }
            Some((status, body))
        })
        .await;
        let Ok(Some((status, body))) = answer else {
            return Err(Outcome::Temporary);
        };
        if status != 200 {
            return Err(match status {
                429 | 500..=599 => Outcome::Temporary,
                _ => Outcome::Rejected,
            });
        }
        let value: Value = serde_json::from_slice(&body).map_err(|_| Outcome::Temporary)?;
        let token = value
            .get("access_token")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .ok_or(Outcome::Rejected)?;
        let lifetime = Duration::from_secs(
            value
                .get("expires_in")
                .and_then(Value::as_u64)
                .unwrap_or(3600)
                .min(3600),
        );
        let until = Instant::now() + lifetime.saturating_sub(EARLY);
        if let Ok(mut tokens) = self.tokens.lock() {
            tokens.insert(
                app_id.to_owned(),
                Arc::new(Cached {
                    token: Secret::new(token.to_owned()),
                    until,
                }),
            );
        }
        Ok(Secret::new(token.to_owned()))
    }

    /// One `messages:send` request; the answer's `Retry-After` (seconds) rides with a `Temporary`.
    pub async fn send(
        &self,
        base: &str,
        project_id: &str,
        access: &Secret<String>,
        request: &Value,
        timeout: Duration,
    ) -> (Outcome, Option<Duration>) {
        let url = format!(
            "{}/v1/projects/{project_id}/messages:send",
            base.trim_end_matches('/')
        );
        let builder = self
            .http
            .post(url)
            .bearer_auth(access.expose())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(request.to_string());
        let answer = tokio::time::timeout(timeout, async {
            let mut response = builder.send().await.ok()?;
            let status = response.status().as_u16();
            let retry = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| retry_delay(value, std::time::SystemTime::now()));
            let mut body = Vec::new();
            while let Ok(Some(chunk)) = response.chunk().await {
                if body.len() + chunk.len() > 8192 {
                    break;
                }
                body.extend_from_slice(&chunk);
            }
            Some((status, body, retry))
        })
        .await;
        match answer {
            Ok(Some((status, body, retry))) => (outcome(status, &body), retry),
            _ => (Outcome::Temporary, None),
        }
    }
}

#[cfg(test)]
mod tests;
