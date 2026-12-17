//! Exact-byte mail through core's port broker (spec p4/07 C9, C25, Annex C): each attempt is
//! one `POST {core}/internal/port-calls` for the port `kn-notify.send`, behind
//! `KN_INTERNAL_TOKEN`, with a `Kn-System-Call` kn-identity signs for that attempt with its own
//! access-token key. Core takes the caller and the tenant from the signed call, never from the
//! body. No template lookup, request reconstruction, credential logging, database access or
//! automatic HTTP redirect is performed here.
use std::time::Duration;

use kn_config::Secret;
use kn_jose::system_call::{self, SystemCallKey};
use serde::Deserialize;
use url::Url;
use uuid::Uuid;

use super::crypto::{FrozenRequest, OP, PORT, SOURCE};

/// The route on core's internal listener.
pub const PATH: &str = "/internal/port-calls";
/// The port's provider: the port's first segment.
const PROVIDER: &str = "kn-notify";
/// The port version kn-identity's manifest requires (`requires[0].version`).
const PORT_VERSION: u32 = 1;
/// core's bounds on `timeoutMs` (kn-protocol `port-calls.v1#/$defs/timeoutMs`).
const TIMEOUT_MS: std::ops::RangeInclusive<u128> = 100..=30_000;
/// The largest answer read. A result's `error.cause` can be long; any larger answer is treated
/// as unavailable, which is retryable, as every answer but a confirmed `output` is.
const MAX_ANSWER_BYTES: usize = 16 * 1024;

/// Every failure is ambiguous/retryable until the same idempotency key receives a confirmed
/// durable Notify identity. Error bodies may contain caller content and are never retained.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("identity notification acceptance unavailable")]
pub struct Unavailable;

/// The broker client: core's internal address, the internal token and the system-call key.
pub struct Client {
    http: reqwest::Client,
    core: Url,
    endpoint: Url,
    token: Secret<String>,
    key: SystemCallKey,
    issuer: String,
}
impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IdentityNotifyClient(<redacted>)")
    }
}

/// core's `200` answer (kn-protocol `port-calls.v1#/$defs/result`), closed.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Answer {
    port: String,
    op: String,
    version: u32,
    provider: String,
    outcome: String,
    output: Option<Summary>,
    // Never retained or logged: a provider's cause may echo caller content.
    #[allow(dead_code)]
    error: serde::de::IgnoredAny,
    #[allow(dead_code)]
    duration_ms: u64,
}

/// The `kn-notify.send` output (kn-protocol `kn-notify.send.v1#/$defs/output`), closed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Summary {
    id: Uuid,
    status: String,
    locale: String,
    #[allow(dead_code)]
    replayed: bool,
}

impl Client {
    /// Creates a client for core's internal base `core` without following redirects, which
    /// could disclose sealed payload plaintext, the internal token or a system call to a
    /// location selected by a dependency response. `key` is the identity ring's signing key,
    /// `issuer` the issuer base (`KELTA_AUTH_ISSUER_URI`): the system call's `iss`.
    pub fn new(core: Url, token: Secret<String>, key: SystemCallKey, issuer: String) -> Result<Self, Unavailable> {
        if !matches!(core.scheme(), "http" | "https")
            || !core.username().is_empty()
            || core.password().is_some()
            || core.query().is_some()
            || core.fragment().is_some()
        {
            return Err(Unavailable);
        }
        Ok(Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| Unavailable)?,
            endpoint: core.join(PATH).map_err(|_| Unavailable)?,
            core,
            token,
            key,
            issuer,
        })
    }

    /// The client kn-identity runs: core's internal base, the internal token, and the system-call
    /// key of the ring's signing key (`keys`), issued by the issuer base.
    pub fn of_identity(
        core: Url,
        token: Secret<String>,
        keys: &crate::keys::SigningKeys,
        issuer: &crate::config::IssuerBase,
    ) -> Result<Self, Unavailable> {
        let key = SystemCallKey::from_pkcs1_der(keys.private_der(), keys.kid()).map_err(|_| Unavailable)?;
        Self::new(core, token, key, issuer.as_str().to_owned())
    }

    /// Sends the frozen bytes for `tenant`, with `timeoutMs` the attempt's budget, and a system
    /// call signed for this attempt. Only `outcome: output` with a well-formed message (a new or
    /// a replayed one) confirms logical durable acceptance, regardless of the message's later
    /// SMTP status. Every other answer, an `error` outcome, `403 PORT_NOT_DECLARED` and a
    /// missing provider (kn-notify is an optional requirement) included, is retryable.
    pub async fn accept(&self, tenant: Uuid, request: &FrozenRequest, timeout: Duration) -> Result<Uuid, Unavailable> {
        if timeout.is_zero() {
            return Err(Unavailable);
        }
        let body = Secret::new(body(request, timeout)?);
        let now = jiff::Timestamp::now().as_second();
        let assertion = Secret::new(
            system_call::sign(
                &self.key,
                &self.issuer,
                SOURCE,
                &tenant.hyphenated().to_string(),
                body.expose(),
                now,
            )
            .map_err(|_| Unavailable)?,
        );
        let call = async {
            let mut response = self
                .http
                .post(self.endpoint.clone())
                .header("authorization", format!("Bearer {}", self.token.expose()))
                .header(system_call::HEADER, assertion.expose())
                .header("content-type", "application/json")
                .header("cache-control", "no-store")
                .body(body.expose().clone())
                .send()
                .await
                .map_err(|_| Unavailable)?;
            let status = response.status().as_u16();
            if status != 200 {
                return Err(Unavailable);
            }
            // Check each chunk before extending so absent/false Content-Length cannot grow an
            // unbounded allocation.
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| Unavailable)? {
                if chunk.len() > MAX_ANSWER_BYTES.saturating_sub(bytes.len()) {
                    return Err(Unavailable);
                }
                bytes.extend_from_slice(&chunk);
            }
            confirmed(status, &bytes)
        };
        tokio::time::timeout(timeout, call).await.map_err(|_| Unavailable)?
    }
}

/// core's answer to an email stamp (kn-dev spec p5/03 C9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stamp {
    /// `204`: the email is verified (also when it already was).
    Stamped,
    /// `404`: the user is missing or not `ACTIVE`.
    Gone,
    /// `409`: the user's email is another address now.
    Changed,
}

/// The stamp route on core's internal listener (kn-dev spec p5/03 C9).
pub const STAMP_PATH: &str = "/internal/users/{userId}/email-verifications";

impl Client {
    /// `POST {core}/internal/users/{user}/email-verifications` `{tenantId, email}` with a
    /// `Kn-System-Call` signed for this call (kn-dev spec p5/03 C9): core marks `user`'s email
    /// verified when it is still `email`. Bounded by `timeout`; every answer but `204`, `404` and
    /// `409` is [`Unavailable`]. The body and the email are never logged.
    pub async fn stamp_email(
        &self,
        tenant: Uuid,
        user: Uuid,
        email: &str,
        timeout: Duration,
    ) -> Result<Stamp, Unavailable> {
        if timeout.is_zero() {
            return Err(Unavailable);
        }
        let url = self
            .core
            .join(&STAMP_PATH.replace("{userId}", &user.hyphenated().to_string()))
            .map_err(|_| Unavailable)?;
        let body =
            serde_json::to_vec(&serde_json::json!({ "tenantId": tenant, "email": email })).map_err(|_| Unavailable)?;
        let now = jiff::Timestamp::now().as_second();
        let assertion = Secret::new(
            system_call::sign(
                &self.key,
                &self.issuer,
                SOURCE,
                &tenant.hyphenated().to_string(),
                &body,
                now,
            )
            .map_err(|_| Unavailable)?,
        );
        let call = async {
            let response = self
                .http
                .post(url)
                .header("authorization", format!("Bearer {}", self.token.expose()))
                .header(system_call::HEADER, assertion.expose())
                .header("content-type", "application/json")
                .header("cache-control", "no-store")
                .body(body)
                .send()
                .await
                .map_err(|_| Unavailable)?;
            match response.status().as_u16() {
                204 => Ok(Stamp::Stamped),
                404 => Ok(Stamp::Gone),
                409 => Ok(Stamp::Changed),
                _ => Err(Unavailable),
            }
        };
        tokio::time::timeout(timeout, call).await.map_err(|_| Unavailable)?
    }

    /// `POST {core}{path}` with `body` (JSON), `KN_INTERNAL_TOKEN` and a `Kn-System-Call` signed
    /// for this call with `tenant` (kn-dev spec p5/11 → Core's signup route: the portal-signup
    /// routes take the same caller rule as p5/03's stamp). Answers the status and at most
    /// `max_answer` bytes of the body; a larger answer, a transport failure or the timeout is
    /// [`Unavailable`]. Neither body is logged.
    pub async fn signed_post(
        &self,
        path: &str,
        tenant: Uuid,
        body: Vec<u8>,
        max_answer: usize,
        timeout: Duration,
    ) -> Result<(u16, Vec<u8>), Unavailable> {
        if timeout.is_zero() {
            return Err(Unavailable);
        }
        let url = self.core.join(path).map_err(|_| Unavailable)?;
        let now = jiff::Timestamp::now().as_second();
        let assertion = Secret::new(
            system_call::sign(
                &self.key,
                &self.issuer,
                SOURCE,
                &tenant.hyphenated().to_string(),
                &body,
                now,
            )
            .map_err(|_| Unavailable)?,
        );
        let call = async {
            let mut response = self
                .http
                .post(url)
                .header("authorization", format!("Bearer {}", self.token.expose()))
                .header(system_call::HEADER, assertion.expose())
                .header("content-type", "application/json")
                .header("cache-control", "no-store")
                .body(body)
                .send()
                .await
                .map_err(|_| Unavailable)?;
            let status = response.status().as_u16();
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| Unavailable)? {
                if bytes.len() + chunk.len() > max_answer {
                    return Err(Unavailable);
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok((status, bytes))
        };
        tokio::time::timeout(timeout, call).await.map_err(|_| Unavailable)?
    }

    /// core's internal base, for a test's stand-in.
    #[cfg(test)]
    pub(crate) fn core_base(&self) -> &Url {
        &self.core
    }
}

/// Converts the stored user linkage to the Notify port's wire ID and adds the attempt budget.
/// The encrypted request and its idempotency key stay stable across retries.
fn body(request: &FrozenRequest, timeout: Duration) -> Result<Vec<u8>, Unavailable> {
    let mut body: serde_json::Value = serde_json::from_slice(request.bytes()).map_err(|_| Unavailable)?;
    let id = &mut body["input"]["record"]["id"];
    let user = id.as_str().and_then(|id| Uuid::parse_str(id).ok()).ok_or(Unavailable)?;
    *id = serde_json::json!(crate::wire::wire(crate::wire::USER, user));
    let millis = timeout.as_millis().clamp(*TIMEOUT_MS.start(), *TIMEOUT_MS.end());
    body["timeoutMs"] = serde_json::json!(millis);
    serde_json::to_vec(&body).map_err(|_| Unavailable)
}

/// The answer mapping (spec p4/07 C25): the message id when core answered `200` with
/// `outcome: output` from `kn-notify` for `kn-notify.send`/`send` v1 and a well-formed message;
/// else [`Unavailable`].
fn confirmed(status: u16, bytes: &[u8]) -> Result<Uuid, Unavailable> {
    if status != 200 {
        return Err(Unavailable);
    }
    let answer: Answer = serde_json::from_slice(bytes).map_err(|_| Unavailable)?;
    let summary = match answer {
        Answer {
            port,
            op,
            version: PORT_VERSION,
            provider,
            outcome,
            output: Some(summary),
            ..
        } if port == PORT && op == OP && provider == PROVIDER && outcome == "output" => summary,
        _ => return Err(Unavailable),
    };
    if summary.id.is_nil()
        || !matches!(
            summary.status.as_str(),
            "QUEUED" | "SENDING" | "SENT" | "FAILED" | "SUPPRESSED"
        )
        || summary.locale.is_empty()
        || summary.locale.len() > 64
    {
        return Err(Unavailable);
    }
    Ok(summary.id)
}

/// A broker stand-in for tests: verifies the internal token and the `Kn-System-Call` with
/// kn-jose's verifier against the identity ring, as core does, and records each accepted body.
#[cfg(test)]
pub(crate) mod testing {
    use std::sync::{Arc, Mutex};

    use axum::http::{HeaderMap, StatusCode};
    use kn_jose::system_call::{RsaKeySet, SystemCallVerifier};
    use kn_jose::verify::MemoryReplayGuard;
    use serde_json::Value;

    use super::*;

    /// One call core admitted: the verified tenant and the body, `timeoutMs` removed.
    #[derive(Clone, Debug)]
    pub(crate) struct Admitted {
        pub tenant: Uuid,
        pub body: Vec<u8>,
        pub timeout_ms: u64,
    }

    /// One email stamp the stand-in admitted (kn-dev spec p5/03 C9).
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) struct Stamped {
        pub tenant: Uuid,
        pub user: Uuid,
        pub email: String,
    }

    type StampLog = Arc<Mutex<Vec<Stamped>>>;

    /// Each stand-in's stamps, by its base URL.
    static STAMPS: std::sync::LazyLock<Mutex<std::collections::HashMap<String, StampLog>>> =
        std::sync::LazyLock::new(Default::default);

    /// A stamp answer other than `204` for a user (`404`, `409`, `503`).
    static STAMP_ANSWER: std::sync::LazyLock<Mutex<std::collections::HashMap<Uuid, StatusCode>>> =
        std::sync::LazyLock::new(Default::default);

    /// The stamps the stand-in behind `client` admitted.
    pub(crate) fn stamps(client: &Client) -> Vec<Stamped> {
        STAMPS
            .lock()
            .unwrap()
            .get(client.core_base().as_str())
            .map(|log| log.lock().unwrap().clone())
            .unwrap_or_default()
    }

    /// Makes every stand-in answer `status` to a stamp of `user`.
    pub(crate) fn answer_stamps(user: Uuid, status: StatusCode) {
        STAMP_ANSWER.lock().unwrap().insert(user, status);
    }

    /// What the stand-in answers for the n-th admitted call (1-based).
    pub(crate) type Answerer =
        Arc<dyn Fn(usize, Admitted) -> futures::future::BoxFuture<'static, (StatusCode, Value)> + Send + Sync>;

    /// An [`Answerer`] that answers at once.
    pub(crate) fn answering(f: impl Fn(usize) -> (StatusCode, Value) + Send + Sync + 'static) -> Answerer {
        Arc::new(move |n, _| {
            let answer = f(n);
            Box::pin(async move { answer })
        })
    }

    /// A broker trusting the test harness's identity ring and internal token, and the client
    /// the harness's kn-identity would build for it.
    pub(crate) async fn harness_broker(
        answer: Answerer,
    ) -> (Client, Arc<Mutex<Vec<Admitted>>>, tokio::task::JoinHandle<()>) {
        use crate::testing::{INTERNAL_TOKEN, ISSUER_BASE};
        let keys = crate::keys::SigningKeys::from_jwk_set(&crate::keys::testing::jwk_set()).unwrap();
        let (base, calls, server) = broker(keys.jwks(), ISSUER_BASE, INTERNAL_TOKEN, answer).await;
        let issuer = crate::config::IssuerBase::parse(ISSUER_BASE).unwrap();
        let client = Client::of_identity(base, Secret::new(INTERNAL_TOKEN.to_owned()), &keys, &issuer).unwrap();
        (client, calls, server)
    }

    /// The `200` result of `outcome: output` for `message`.
    pub(crate) fn output(message: Uuid, replayed: bool) -> (StatusCode, Value) {
        (
            StatusCode::OK,
            serde_json::json!({
                "port": PORT, "op": OP, "version": 1, "provider": PROVIDER, "outcome": "output",
                "output": {"id": message, "status": "QUEUED", "locale": "en", "replayed": replayed},
                "error": null, "durationMs": 3
            }),
        )
    }

    /// The `200` result of `outcome: error` named `name`.
    pub(crate) fn error(name: &str) -> (StatusCode, Value) {
        (
            StatusCode::OK,
            serde_json::json!({
                "port": PORT, "op": OP, "version": 1, "provider": PROVIDER, "outcome": "error",
                "output": null, "error": {"name": name}, "durationMs": 3
            }),
        )
    }

    /// A broker on a loopback port trusting `keys` (the identity JWKS) and `token`; its base
    /// URL and the calls it admitted. A refused call answers `401` with no body, as core does.
    pub(crate) async fn broker(
        keys: &Value,
        issuer: &str,
        token: &str,
        answer: Answerer,
    ) -> (Url, Arc<Mutex<Vec<Admitted>>>, tokio::task::JoinHandle<()>) {
        let keys = Arc::new(RsaKeySet::from_value(keys).unwrap());
        let verifier = Arc::new(SystemCallVerifier::new(issuer, 30).unwrap());
        let replay = Arc::new(MemoryReplayGuard::default());
        let calls = Arc::new(Mutex::new(Vec::<Admitted>::new()));
        let token = format!("Bearer {token}");
        let seen = calls.clone();
        let stamp_token = token.clone();
        let stamped = Arc::new(Mutex::new(Vec::<Stamped>::new()));
        let stamp_seen = stamped.clone();
        let stamp_keys = keys.clone();
        let stamp_verifier = verifier.clone();
        let stamp_replay = replay.clone();
        let route = axum::Router::new().route(
            &STAMP_PATH.replace("{userId}", "{user}"),
            axum::routing::post(
                move |axum::extract::Path(user): axum::extract::Path<Uuid>,
                      headers: HeaderMap,
                      body: axum::body::Bytes| {
                    let (keys, verifier, replay, seen, token) = (
                        stamp_keys.clone(),
                        stamp_verifier.clone(),
                        stamp_replay.clone(),
                        stamp_seen.clone(),
                        stamp_token.clone(),
                    );
                    async move {
                        if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(token.as_str()) {
                            return StatusCode::UNAUTHORIZED;
                        }
                        let header = headers.get(system_call::HEADER).and_then(|v| v.to_str().ok());
                        let now = jiff::Timestamp::now().as_second();
                        let Ok(verified) = verifier.verify_with(header, &body, &keys, now, replay.as_ref()).await
                        else {
                            return StatusCode::FORBIDDEN;
                        };
                        let value: Value = serde_json::from_slice(&body).unwrap();
                        let stamp = Stamped {
                            tenant: verified.tenant_id.parse().unwrap(),
                            user,
                            email: value["email"].as_str().unwrap().to_owned(),
                        };
                        let answer = STAMP_ANSWER.lock().unwrap().get(&stamp.user).copied();
                        seen.lock().unwrap().push(stamp);
                        answer.unwrap_or(StatusCode::NO_CONTENT)
                    }
                },
            ),
        );
        let route = route.route(
            PATH,
            axum::routing::post(move |headers: HeaderMap, body: axum::body::Bytes| {
                let (keys, verifier, replay, calls, token, answer) = (
                    keys.clone(),
                    verifier.clone(),
                    replay.clone(),
                    seen.clone(),
                    token.clone(),
                    answer.clone(),
                );
                async move {
                    let refused = (StatusCode::UNAUTHORIZED, axum::Json(Value::Null));
                    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(token.as_str()) {
                        return refused;
                    }
                    let header = headers.get(system_call::HEADER).and_then(|v| v.to_str().ok());
                    let now = jiff::Timestamp::now().as_second();
                    let Ok(verified) = verifier.verify_with(header, &body, &keys, now, replay.as_ref()).await else {
                        return refused;
                    };
                    assert_eq!(verified.sub, "kn-identity");
                    let mut value: serde_json::Map<String, Value> = serde_json::from_slice(&body).unwrap();
                    assert!(!value.contains_key("module") && !value.contains_key("tenantId"));
                    let timeout_ms = value.remove("timeoutMs").and_then(|v| v.as_u64()).unwrap();
                    let admitted = Admitted {
                        tenant: verified.tenant_id.parse().unwrap(),
                        body: serde_json::to_vec(&value).unwrap(),
                        timeout_ms,
                    };
                    let n = {
                        let mut calls = calls.lock().unwrap();
                        calls.push(admitted.clone());
                        calls.len()
                    };
                    let (status, value) = answer(n, admitted).await;
                    (status, axum::Json(value))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        STAMPS.lock().unwrap().insert(base.to_string(), stamped);
        let server = tokio::spawn(async move {
            axum::serve(listener, route).await.unwrap();
        });
        (base, calls, server)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::BTreeMap;

    use super::testing::{answering, broker, error, output};
    use super::*;
    use crate::delivery::crypto::{Identity, Purpose};
    use crate::keys::SigningKeys;
    use crate::keys::testing::jwk_set;

    const ISSUER: &str = "https://auth.example.test";
    const TOKEN: &str = "synthetic-internal-token";

    fn tenant() -> Uuid {
        Uuid::from_u128(1)
    }

    fn frozen() -> FrozenRequest {
        let identity = Identity::new(
            tenant(),
            Uuid::from_u128(2),
            Uuid::from_u128(3),
            None,
            Purpose::PasswordChanged,
        )
        .unwrap();
        FrozenRequest::freeze(
            identity,
            "synthetic@example.test",
            BTreeMap::from([("changedAt", "2026-11-03T00:00:00Z")]),
            None,
            65536,
        )
        .unwrap()
    }

    fn signing() -> SigningKeys {
        SigningKeys::from_jwk_set(&jwk_set()).unwrap()
    }

    fn client(base: Url, token: &str) -> Client {
        let issuer = crate::config::IssuerBase::parse(ISSUER).unwrap();
        Client::of_identity(base, Secret::new(token.to_owned()), &signing(), &issuer).unwrap()
    }

    /// Spec p4/07 C25, Annex C: one signed call to core's `POST /internal/port-calls` per
    /// attempt, for the intent's tenant, carrying the frozen bytes (`port`, `op`, `input`,
    /// `idempotencyKey`) byte for byte plus the attempt's `timeoutMs`, never `module` or
    /// `tenantId`; a retry repeats the bytes and signs a new system call (a fresh `jti`).
    #[tokio::test]
    async fn sends_through_the_broker() {
        let message = Uuid::from_u128(4);
        let (base, calls, _server) = broker(
            signing().jwks(),
            ISSUER,
            TOKEN,
            answering(move |n| output(message, n > 1)),
        )
        .await;
        let client = client(base, TOKEN);
        let request = frozen();
        for _ in 0..2 {
            assert_eq!(
                client.accept(tenant(), &request, Duration::from_secs(2)).await.unwrap(),
                message
            );
        }
        let calls = calls.lock().unwrap().clone();
        assert_eq!(
            calls.len(),
            2,
            "the stand-in's replay guard admitted both: each had its own jti"
        );
        for call in &calls {
            assert_eq!(call.tenant, tenant());
            // Keep byte assertions opaque: a failure must not print credential-bearing bodies.
            let mut expected: serde_json::Value = serde_json::from_slice(request.bytes()).unwrap();
            let id = &mut expected["input"]["record"]["id"];
            let user = Uuid::parse_str(id.as_str().unwrap()).unwrap();
            *id = serde_json::json!(crate::wire::wire(crate::wire::USER, user));
            assert!(call.body == serde_json::to_vec(&expected).unwrap());
            assert_eq!(call.timeout_ms, 2000);
        }
        let sent: serde_json::Value = serde_json::from_slice(request.bytes()).unwrap();
        assert_eq!(sent["port"], "kn-notify.send");
        assert_eq!(sent["op"], "send");
        assert_eq!(sent["idempotencyKey"], Uuid::from_u128(2).to_string());
        assert_eq!(sent["input"]["templateKey"], "user.password_changed");
    }

    /// A wrong internal token or a system call core cannot verify is `401`: never confirmed.
    #[tokio::test]
    async fn a_refused_system_call_is_never_confirmed() {
        let (base, calls, _server) = broker(
            signing().jwks(),
            ISSUER,
            TOKEN,
            answering(|_| output(Uuid::from_u128(4), false)),
        )
        .await;
        assert!(
            client(base.clone(), "another-token")
                .accept(tenant(), &frozen(), Duration::from_secs(2))
                .await
                .is_err()
        );
        // Signed by a key the broker does not trust.
        let other = SigningKeys::from_jwk_set(
            &serde_json::json!({"keys": [crate::keys::testing::private_jwk(crate::keys::testing::key_b(), Some("other"))]})
                .to_string(),
        )
        .unwrap();
        let foreign = Client::new(
            base,
            Secret::new(TOKEN.to_owned()),
            SystemCallKey::from_pkcs1_der(other.private_der(), other.kid()).unwrap(),
            ISSUER.to_owned(),
        )
        .unwrap();
        assert!(
            foreign
                .accept(tenant(), &frozen(), Duration::from_secs(2))
                .await
                .is_err()
        );
        assert!(calls.lock().unwrap().is_empty());
    }

    /// Kn-dev spec p5/13 C26: an address kn-notify suppressed (a `BOUNCE`) answers `output` with
    /// status `SUPPRESSED`; that confirms the intent, so it is not retried.
    #[test]
    fn suppressed_output_confirms_the_intent() {
        let message = Uuid::from_u128(5);
        let mut answer = output(message, false).1;
        answer["output"]["status"] = "SUPPRESSED".into();
        assert_eq!(confirmed(200, answer.to_string().as_bytes()).unwrap(), message);
    }

    /// Spec p4/07 C25: only `outcome: output` (a queued or replayed message) confirms. An
    /// `error` outcome, core's refusals (`403 PORT_NOT_DECLARED`, `404 TENANT_NOT_FOUND`, `503`
    /// while kn-notify, an optional requirement, is absent), a malformed or oversized answer and
    /// an answer from another port or provider all stay retryable.
    #[tokio::test]
    async fn answer_mapping() {
        let message = Uuid::from_u128(4);
        let ok = output(message, false).1;
        assert_eq!(confirmed(200, ok.to_string().as_bytes()).unwrap(), message);
        assert_eq!(
            confirmed(200, output(message, true).1.to_string().as_bytes()).unwrap(),
            message
        );
        let altered = |pointer: &str, value: serde_json::Value| {
            let mut answer = ok.clone();
            *answer.pointer_mut(pointer).unwrap() = value;
            answer.to_string()
        };
        let refusals = [
            (200, error("Notify.UnknownTemplate").1.to_string()),
            (200, error("Notify.Invalid").1.to_string()),
            (403, r#"{"errors":[{"code":"PORT_NOT_DECLARED"}]}"#.to_owned()),
            (404, r#"{"errors":[{"code":"TENANT_NOT_FOUND"}]}"#.to_owned()),
            (503, r#"{"errors":[{"code":"PORT_PROVIDER_UNAVAILABLE"}]}"#.to_owned()),
            (401, String::new()),
            (201, ok.to_string()),
            (200, "{}".to_owned()),
            (200, altered("/port", "acc-crm.lookup".into())),
            (200, altered("/op", "find".into())),
            (200, altered("/version", 2.into())),
            (200, altered("/provider", "acc-crm".into())),
            (200, altered("/outcome", "error".into())),
            (200, altered("/output/id", Uuid::nil().to_string().into())),
            (200, altered("/output/status", "LOST".into())),
            (200, altered("/output/locale", "".into())),
            (200, altered("/output", serde_json::json!({"id": message}))),
            (200, altered("/durationMs", serde_json::json!({}))),
        ];
        for (status, body) in &refusals {
            assert!(confirmed(*status, body.as_bytes()).is_err(), "{status}");
        }
        let mut extra = ok.clone();
        extra["tenantId"] = "x".into();
        assert!(confirmed(200, extra.to_string().as_bytes()).is_err());
        // Over the wire, with the size bound and the dependency detail kept private.
        for (status, body) in [
            (200, "x".repeat(MAX_ANSWER_BYTES + 1)),
            (503, "dependency detail must stay private".to_owned()),
            (200, error("Notify.LimitExceeded").1.to_string()),
        ] {
            let (base, _calls, _server) = broker(
                signing().jwks(),
                ISSUER,
                TOKEN,
                answering(move |_| {
                    (
                        axum::http::StatusCode::from_u16(status).unwrap(),
                        serde_json::Value::String(body.clone()),
                    )
                }),
            )
            .await;
            let failure = client(base, TOKEN)
                .accept(tenant(), &frozen(), Duration::from_secs(2))
                .await
                .unwrap_err();
            assert_eq!(failure.to_string(), "identity notification acceptance unavailable");
        }
    }

    /// Rule 8: the attempt's deadline is enforced locally, whatever the broker does.
    #[tokio::test]
    async fn the_deadline_is_enforced() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let _hold = tokio::spawn(async move {
            let (_socket, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        let started = std::time::Instant::now();
        assert!(
            client(base.clone(), TOKEN)
                .accept(tenant(), &frozen(), Duration::from_millis(200))
                .await
                .is_err()
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(
            client(base, TOKEN)
                .accept(tenant(), &frozen(), Duration::ZERO)
                .await
                .is_err()
        );
    }

    /// `timeoutMs` stays in core's bounds; the frozen members are untouched.
    #[test]
    fn the_body_translates_only_the_user_linkage_and_adds_the_timeout() {
        let request = frozen();
        let expected: serde_json::Value = serde_json::from_slice(request.bytes()).unwrap();
        let stored = expected["input"]["record"]["id"].as_str().unwrap();
        for (budget, millis) in [(10, 100), (5000, 5000), (60_000, 30_000)] {
            let body = body(&request, Duration::from_millis(budget)).unwrap();
            let mut value: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(&body).unwrap();
            assert_eq!(value.remove("timeoutMs").unwrap(), millis);
            let mut value = serde_json::Value::Object(value);
            let record_id = &mut value["input"]["record"]["id"];
            let user = crate::wire::stored(crate::wire::USER, record_id.as_str().unwrap()).unwrap();
            assert_eq!(user.to_string(), stored);
            *record_id = serde_json::json!(stored);
            assert!(value == expected);
        }
    }
}
