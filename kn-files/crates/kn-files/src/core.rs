//! kn-files' calls to core's internal listener (rule 8: each with its deadline, no redirect,
//! `KN_INTERNAL_TOKEN` as a sensitive header): the record-access check (kn-dev spec p6/04 C6),
//! the tenant list (the audit pending pass), the audit receipt lookup and the store credential
//! read (spec p5/17 C18). **Security path** (rule 10).
use bytes::{Bytes, BytesMut};
use kn_audit::receipts::{Lookup, LookupRequest, LookupResponse};
use kn_config::Secret;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;
use url::Url;
use uuid::Uuid;

/// C6's route.
pub const RECORD_ACCESS: &str = "/internal/modules/record-access";
/// Closed native Files public-media receipt capability (P6/15).
pub const PUBLIC_MEDIA: &str = "/internal/modules/kn-files/public-media";
/// Core's tenant list.
pub const TENANTS: &str = "/internal/tenants";
/// Core's audit receipt lookup (spec p2/11).
pub const AUDIT_RECEIPTS: &str = "/internal/audit-receipts/lookup";
/// The generic module platform-credential read (spec p5/17 C18).
pub const CREDENTIAL_READ: &str = "/internal/vault/capabilities/module.platform-credential/reads";
/// The deadline of the reads that have no setting of their own (the tenant list, the receipts,
/// the credential: spec p5/17 C18's 5 s).
pub const DEADLINE: Duration = Duration::from_secs(5);
/// The largest answer read.
pub const MAX_ANSWER_BYTES: usize = 1024 * 1024;
/// The largest credential answer read (spec p5/17 C18).
pub const MAX_CREDENTIAL_BYTES: usize = 64 * 1024;

/// What C6 asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    /// The `GET` decision.
    Read,
    /// The empty-`PATCH` decision.
    Update,
    /// Whether the records (and the collection) exist: a job's only question.
    Exists,
}

/// Why a call to core failed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CoreError {
    /// A timeout, a transport failure, a `5xx` or an answer over the cap: never "allowed".
    #[error("core is unavailable")]
    Unavailable,
    /// Core refused the request (`400`, `401`, `403`): for C6, nothing is allowed.
    #[error("core refused the request with {0}")]
    Refused(u16),
    /// `404` (the credential read: no credential of kn-files' type).
    #[error("not found")]
    NotFound,
    /// The answer is not the contract's.
    #[error("core's answer is malformed")]
    Malformed,
}

/// The store's access key: the credential's `accessKeyId` and secret.
pub struct StoreCredential {
    /// `properties.accessKeyId`.
    pub access_key_id: String,
    /// `secret.secretAccessKey`.
    pub secret: Secret<String>,
}

impl std::fmt::Debug for StoreCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StoreCredential([redacted])")
    }
}

/// C6's exists answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Existence {
    /// Whether the collection exists.
    pub collection: bool,
    /// Each asked id's existence.
    pub records: BTreeMap<String, bool>,
}

/// The client.
#[derive(Clone)]
pub struct Core {
    http: reqwest::Client,
    base: Url,
    token: Secret<String>,
}

impl std::fmt::Debug for Core {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Core")
    }
}

#[derive(Serialize)]
struct AccessBody<'a> {
    assertion: &'a str,
    collection: &'a str,
    records: &'a [String],
    action: Action,
}

#[derive(Deserialize)]
struct AllowedAnswer {
    records: Vec<Allowed>,
}

#[derive(Deserialize)]
struct Allowed {
    id: String,
    allowed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExistsAnswer {
    collection_exists: bool,
    records: Vec<Exists>,
}

#[derive(Deserialize)]
struct Exists {
    id: String,
    exists: bool,
}

impl Core {
    /// A client of core at `base`.
    ///
    /// # Errors
    /// The HTTP client cannot be built.
    pub fn new(base: Url, token: Secret<String>) -> Result<Self, reqwest::Error> {
        Ok(Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            base,
            token,
        })
    }

    fn url(&self, path: &str) -> Url {
        let mut url = self.base.clone();
        url.set_path(path);
        url
    }

    async fn send(
        &self,
        request: reqwest::RequestBuilder,
        deadline: Duration,
        cap: usize,
    ) -> Result<Bytes, CoreError> {
        let mut bearer = http::HeaderValue::from_str(&format!("Bearer {}", self.token.expose()))
            .map_err(|_| CoreError::Unavailable)?;
        bearer.set_sensitive(true);
        let call = async {
            let mut response = request
                .header(http::header::AUTHORIZATION, bearer)
                .send()
                .await
                .map_err(|_| CoreError::Unavailable)?;
            let status = response.status();
            if status.is_server_error() {
                return Err(CoreError::Unavailable);
            }
            if status == http::StatusCode::NOT_FOUND {
                return Err(CoreError::NotFound);
            }
            if !status.is_success() {
                return Err(CoreError::Refused(status.as_u16()));
            }
            let mut body = BytesMut::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| CoreError::Unavailable)? {
                if body.len() + chunk.len() > cap {
                    return Err(CoreError::Unavailable);
                }
                body.extend_from_slice(&chunk);
            }
            Ok(body.freeze())
        };
        tokio::time::timeout(deadline, call)
            .await
            .unwrap_or(Err(CoreError::Unavailable))
    }

    /// The closed native public-media capability, over the same internal listener and bounded
    /// transport. `operation` is an exact implementation-owned object, never caller JSON.
    pub async fn public_media<T: serde::de::DeserializeOwned>(
        &self,
        assertion: &Secret<String>,
        mut operation: serde_json::Map<String, Value>,
        deadline: Duration,
    ) -> Result<T, CoreError> {
        operation.insert(
            "assertion".into(),
            Value::String(assertion.expose().clone()),
        );
        let request = self.http.post(self.url(PUBLIC_MEDIA)).json(&operation);
        let bytes = self.send(request, deadline, MAX_ANSWER_BYTES).await?;
        serde_json::from_slice(&bytes).map_err(|_| CoreError::Malformed)
    }

    /// Domain-separated cursor MAC, keyed by the internal service secret already shared by
    /// native Files replicas. Cursor context includes current policy generation and tenant.
    pub fn public_media_cursor_mac(&self, context: &[u8]) -> Result<[u8; 32], CoreError> {
        use hmac::{KeyInit, Mac};
        let mut mac =
            <hmac::Hmac<sha2::Sha256> as KeyInit>::new_from_slice(self.token.expose().as_bytes())
                .map_err(|_| CoreError::Unavailable)?;
        mac.update(b"kn-files public media cursor v1\0");
        mac.update(context);
        Ok(mac.finalize().into_bytes().into())
    }

    /// C6 `read` or `update`: whether the call's principal may, per asked id. A record core
    /// does not answer for is not allowed.
    ///
    /// # Errors
    /// [`CoreError::Unavailable`] (`424 FILES_ACCESS_UNAVAILABLE`); a refusal is [`CoreError::Refused`].
    pub async fn record_access(
        &self,
        assertion: &Secret<String>,
        collection: &str,
        records: &[String],
        action: Action,
        deadline: Duration,
    ) -> Result<BTreeMap<String, bool>, CoreError> {
        let body = AccessBody {
            assertion: assertion.expose(),
            collection,
            records,
            action,
        };
        let request = self.http.post(self.url(RECORD_ACCESS)).json(&body);
        let bytes = self.send(request, deadline, MAX_ANSWER_BYTES).await?;
        let answer: AllowedAnswer =
            serde_json::from_slice(&bytes).map_err(|_| CoreError::Malformed)?;
        let answered: BTreeMap<String, bool> = answer
            .records
            .into_iter()
            .map(|r| (r.id, r.allowed))
            .collect();
        Ok(records
            .iter()
            .map(|id| (id.clone(), answered.get(id).copied().unwrap_or(false)))
            .collect())
    }

    /// C6 `exists`: a job assertion's one question.
    ///
    /// # Errors
    /// As [`Self::record_access`]; an answer that leaves an asked id out is [`CoreError::Malformed`]
    /// (the sweep must never take "not answered" for "gone").
    pub async fn exists(
        &self,
        assertion: &Secret<String>,
        collection: &str,
        records: &[String],
        deadline: Duration,
    ) -> Result<Existence, CoreError> {
        let body = AccessBody {
            assertion: assertion.expose(),
            collection,
            records,
            action: Action::Exists,
        };
        let request = self.http.post(self.url(RECORD_ACCESS)).json(&body);
        let bytes = self.send(request, deadline, MAX_ANSWER_BYTES).await?;
        let answer: ExistsAnswer =
            serde_json::from_slice(&bytes).map_err(|_| CoreError::Malformed)?;
        let answered: BTreeMap<String, bool> = answer
            .records
            .into_iter()
            .map(|r| (r.id, r.exists))
            .collect();
        if records.iter().any(|id| !answered.contains_key(id)) {
            return Err(CoreError::Malformed);
        }
        Ok(Existence {
            collection: answer.collection_exists,
            records: answered,
        })
    }

    /// Every tenant's id (`GET /internal/tenants`).
    ///
    /// # Errors
    /// [`CoreError`].
    pub async fn tenants(&self) -> Result<Vec<Uuid>, CoreError> {
        let request = self.http.get(self.url(TENANTS));
        let bytes = self.send(request, DEADLINE, MAX_ANSWER_BYTES).await?;
        let answer: Value = serde_json::from_slice(&bytes).map_err(|_| CoreError::Malformed)?;
        let tenants = answer
            .get("tenants")
            .and_then(Value::as_array)
            .ok_or(CoreError::Malformed)?;
        Ok(tenants
            .iter()
            .filter_map(|tenant| tenant.get("id").and_then(Value::as_str))
            .filter_map(|id| Uuid::parse_str(id).ok())
            .collect())
    }

    /// The audit receipt lookup of the pending pass.
    ///
    /// # Errors
    /// [`CoreError`].
    pub async fn audit_receipts(&self, request: &LookupRequest) -> Result<Lookup, CoreError> {
        let call = self.http.post(self.url(AUDIT_RECEIPTS)).json(request);
        let bytes = self.send(call, DEADLINE, MAX_ANSWER_BYTES).await?;
        let response: LookupResponse =
            serde_json::from_slice(&bytes).map_err(|_| CoreError::Malformed)?;
        Ok(Lookup::from(response))
    }

    /// The store credential `name` (a platform credential of `kn-files-s3-access-key`).
    ///
    /// # Errors
    /// [`CoreError::NotFound`] when there is no such credential of kn-files' type.
    pub async fn store_credential(&self, name: &str) -> Result<StoreCredential, CoreError> {
        let call = self
            .http
            .post(self.url(CREDENTIAL_READ))
            .json(&serde_json::json!({"module": crate::config::MODULE_ID, "credential": name}));
        let bytes = self.send(call, DEADLINE, MAX_CREDENTIAL_BYTES).await?;
        parse_credential(&bytes).ok_or(CoreError::Malformed)
    }
}

/// The access key of a capability answer: spec p3/05 C14's `{properties, secret}`, or the same
/// under `data` or `data.attributes`.
pub fn parse_credential(body: &[u8]) -> Option<StoreCredential> {
    let answer: Value = serde_json::from_slice(body).ok()?;
    let at = |member: &str| {
        [
            format!("/{member}"),
            format!("/data/{member}"),
            format!("/data/attributes/{member}"),
        ]
        .iter()
        .find_map(|pointer| answer.pointer(pointer).cloned())
    };
    let id = at("properties")?
        .get("accessKeyId")
        .and_then(Value::as_str)
        .filter(|id| (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic()))?
        .to_owned();
    let secret = at("secret")?
        .get("secretAccessKey")
        .and_then(Value::as_str)
        .filter(|s| (1..=256).contains(&s.len()))?
        .to_owned();
    Some(StoreCredential {
        access_key_id: id,
        secret: Secret::new(secret),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_credential_answer_holds_the_key() {
        let body = br#"{"credential":"k","credentialType":"kn-files-s3-access-key","properties":{"accessKeyId":"AKIA1"},"secret":{"secretAccessKey":"s3cr3t"}}"#;
        let key = parse_credential(body).unwrap();
        assert_eq!(key.access_key_id, "AKIA1");
        assert_eq!(key.secret.expose(), "s3cr3t");
        assert!(!format!("{key:?}").contains("s3cr3t"));
        assert!(parse_credential(br#"{"properties":{"accessKeyId":"a"},"secret":{}}"#).is_none());
    }

    /// C6: a check that times out, answers `5xx` or answers garbage is unavailable (`424`), never
    /// allowed; a `403` is a refusal (nothing allowed).
    #[tokio::test]
    async fn a_timeout_or_5xx_is_unavailable_never_allowed() {
        use crate::it::{CoreState, start_core};
        use std::sync::atomic::Ordering;
        let state = std::sync::Arc::new(CoreState::default());
        let core = Core::new(
            start_core(state.clone()).await,
            Secret::new("internal-token-0123456789".to_owned()),
        )
        .unwrap();
        let assertion = Secret::new("a".to_owned());
        let ids = ["r1".to_owned()];
        let ask = || {
            core.record_access(
                &assertion,
                "cases",
                &ids,
                Action::Read,
                Duration::from_millis(300),
            )
        };
        assert_eq!(ask().await.unwrap().get("r1"), Some(&true));
        for status in [500, 502, 503, 504] {
            state.fail.store(status, Ordering::Relaxed);
            assert!(
                matches!(ask().await, Err(CoreError::Unavailable)),
                "{status}"
            );
        }
        state.fail.store(403, Ordering::Relaxed);
        assert!(matches!(ask().await, Err(CoreError::Refused(_))));
        state.fail.store(0, Ordering::Relaxed);
        state.hang.store(true, Ordering::Relaxed);
        let started = std::time::Instant::now();
        assert!(matches!(ask().await, Err(CoreError::Unavailable)));
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
