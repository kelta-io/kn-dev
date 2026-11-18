//! The backend credential (kn-dev spec p5/17 C18). **Security path** (rule 10).
//!
//! The setting `observability.backends.credential` names a platform credential of the type
//! `kn-observability-backend`, whose secret is `{authorization}`: the whole `Authorization`
//! header value. It is read through core's generic capability `module.platform-credential`
//! (`POST {core}/internal/vault/capabilities/module.platform-credential/reads`, behind
//! `KN_INTERNAL_TOKEN`), within a 5 s deadline and a 64 KiB answer cap (rule 8). The value is a
//! [`Secret`] (rule 5): never logged, sent only to the configured backends
//! ([`crate::query::Http::get`]). It is cached until the vault's or the settings'
//! `ConfigChanged` ([`CredentialReader::invalidate`], rule 3), and for at most 60 s.
use bytes::BytesMut;
use kn_config::Secret;
use serde_json::Value;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::time::Instant;
use url::Url;

/// The capability's read path on core's internal listener.
pub const READ_PATH: &str = "/internal/vault/capabilities/module.platform-credential/reads";
/// The read's whole-call deadline.
pub const DEADLINE: Duration = Duration::from_secs(5);
/// The largest answer read.
pub const MAX_ANSWER_BYTES: usize = 64 * 1024;
/// The longest a read value is kept.
pub const MAX_AGE: Duration = Duration::from_secs(60);
/// The vault's `ConfigChanged` collection of platform credentials.
pub const CONFIG_NAME: &str = "platform-credentials";

/// Why the credential could not be read: no value in any variant.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CredentialError {
    /// Core is unreachable, timed out or answered `5xx`.
    #[error("the vault is unavailable")]
    Unavailable,
    /// Core answered `404`: no such credential of this module's type.
    #[error("the backend credential is not a platform credential of kn-observability-backend")]
    NotFound,
    /// Core answered something else.
    #[error("the vault answered status {0}")]
    Refused(u16),
    /// The answer is over the cap.
    #[error("the vault's answer is over {MAX_ANSWER_BYTES} bytes")]
    TooLarge,
    /// The answer holds no valid `authorization`.
    #[error("the credential holds no valid authorization")]
    Malformed,
}

struct Cached {
    name: String,
    value: Secret<String>,
    at: Instant,
}

/// Reads and caches the backend credential.
pub struct CredentialReader {
    http: reqwest::Client,
    url: Url,
    token: Secret<String>,
    deadline: Duration,
    cache: Mutex<Option<Cached>>,
    generation: AtomicU64,
}

/// `^(Basic|Bearer) [A-Za-z0-9._~+/=-]{1,4096}$`.
fn valid(authorization: &str) -> bool {
    let Some(token) = authorization
        .strip_prefix("Basic ")
        .or_else(|| authorization.strip_prefix("Bearer "))
    else {
        return false;
    };
    (1..=4096).contains(&token.len())
        && token.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-')
        })
}

/// The `authorization` of a capability answer: spec p3/05 C14's `{credential, credentialType,
/// properties, secret}`, or the same under `data` or `data.attributes`.
pub fn parse_answer(body: &[u8]) -> Option<Secret<String>> {
    let answer: Value = serde_json::from_slice(body).ok()?;
    let secret = ["/secret", "/data/secret", "/data/attributes/secret"]
        .iter()
        .find_map(|pointer| answer.pointer(pointer))?;
    secret
        .get("authorization")
        .and_then(Value::as_str)
        .filter(|value| valid(value))
        .map(|value| Secret::new(value.to_owned()))
}

impl CredentialReader {
    /// A reader of core at `core_url`, authenticated with the internal token.
    ///
    /// # Errors
    /// The HTTP client cannot be built.
    pub fn new(core_url: &Url, token: Secret<String>) -> Result<Self, reqwest::Error> {
        let mut url = core_url.clone();
        url.set_path(READ_PATH);
        Ok(Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            url,
            token,
            deadline: DEADLINE,
            cache: Mutex::new(None),
            generation: AtomicU64::new(0),
        })
    }

    #[cfg(test)]
    pub(crate) fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// Drops the cached value: the `ConfigChanged` handler of the vault's platform credentials
    /// and of the settings (rule 3).
    pub fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        *self
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    /// The `Authorization` value of the credential `name`, or `None` when no credential is set.
    ///
    /// # Errors
    /// [`CredentialError`]; the caller answers `424 TELEMETRY_UNAVAILABLE`.
    pub async fn authorization(
        &self,
        name: Option<&str>,
    ) -> Result<Option<Secret<String>>, CredentialError> {
        let Some(name) = name else {
            return Ok(None);
        };
        {
            let cache = self
                .cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(cached) = cache.as_ref()
                && cached.name == name
                && cached.at.elapsed() < MAX_AGE
            {
                return Ok(Some(cached.value.clone()));
            }
        }
        let generation = self.generation.load(Ordering::Acquire);
        let value = tokio::time::timeout(self.deadline, self.read(name))
            .await
            .unwrap_or(Err(CredentialError::Unavailable))?;
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A change delivered during the read leaves the value uncached.
        if self.generation.load(Ordering::Acquire) == generation {
            *cache = Some(Cached {
                name: name.to_owned(),
                value: value.clone(),
                at: Instant::now(),
            });
        }
        Ok(Some(value))
    }

    async fn read(&self, name: &str) -> Result<Secret<String>, CredentialError> {
        let mut bearer = http::HeaderValue::from_str(&format!("Bearer {}", self.token.expose()))
            .map_err(|_| CredentialError::Unavailable)?;
        bearer.set_sensitive(true);
        let mut response = self
            .http
            .post(self.url.clone())
            .header(http::header::AUTHORIZATION, bearer)
            .json(&serde_json::json!({"module": crate::config::MODULE_ID, "credential": name}))
            .send()
            .await
            .map_err(|_| CredentialError::Unavailable)?;
        let status = response.status();
        if status == http::StatusCode::NOT_FOUND {
            return Err(CredentialError::NotFound);
        }
        if status.is_server_error() {
            return Err(CredentialError::Unavailable);
        }
        if !status.is_success() {
            return Err(CredentialError::Refused(status.as_u16()));
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_ANSWER_BYTES as u64)
        {
            return Err(CredentialError::TooLarge);
        }
        let mut body = BytesMut::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| CredentialError::Unavailable)?
        {
            if body.len() + chunk.len() > MAX_ANSWER_BYTES {
                return Err(CredentialError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        parse_answer(&body).ok_or(CredentialError::Malformed)
    }

    /// Ages the cached value by `by`, as if it had been read that long ago.
    #[cfg(test)]
    pub(crate) fn age_cache(&self, by: Duration) {
        if let Some(cached) = self
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
        {
            cached.at = cached.at.checked_sub(by).unwrap_or(cached.at);
        }
    }
}

#[cfg(test)]
mod tests;
