//! The `kms` key provider (spec p10/18 R13, R17): the adapter protocol over HTTP
//! (`kn-protocol/openapi/external/kms-adapter.v1.yaml`), with a deadline on every call, at most
//! `kms.max-concurrent-calls` in flight per pod, and a circuit breaker. The wire is a trait: the
//! `https` endpoint goes through `kn-egress` (its guard, its roots), a loopback `http` endpoint
//! (a sidecar, the test stand-in) through a plain client.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use core_protection::provider::{Generated, KekCheck};
use core_protection::{KeyProvider, ProviderError, WrapContext};
use kn_config::Secret;
use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram};
use serde_json::{Value, json};
use url::Url;

/// What the settings give a call (R17), read live on every call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tuning {
    /// `kms.timeout-ms`.
    pub timeout: Duration,
    /// `kms.max-concurrent-calls`.
    pub max_concurrent: usize,
    /// `kms.breaker.failures`.
    pub breaker_failures: u32,
    /// `kms.breaker.open-seconds`.
    pub breaker_open: Duration,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            timeout: Duration::from_millis(2000),
            max_concurrent: 16,
            breaker_failures: 5,
            breaker_open: Duration::from_secs(15),
        }
    }
}

/// The settings' keys of [`Tuning`].
pub const TIMEOUT_MS: &str = "kms.timeout-ms";
/// `kms.max-concurrent-calls`.
pub const MAX_CONCURRENT: &str = "kms.max-concurrent-calls";
/// `kms.breaker.failures`.
pub const BREAKER_FAILURES: &str = "kms.breaker.failures";
/// `kms.breaker.open-seconds`.
pub const BREAKER_OPEN_SECONDS: &str = "kms.breaker.open-seconds";

impl Tuning {
    /// The platform settings now.
    pub fn of(settings: &kn_settings::Settings) -> Self {
        let platform = settings.platform();
        let fallback = Self::default();
        Self {
            timeout: Duration::from_millis(platform.u64_or(TIMEOUT_MS, fallback.timeout.as_millis() as u64)),
            max_concurrent: usize::try_from(platform.u64_or(MAX_CONCURRENT, fallback.max_concurrent as u64))
                .unwrap_or(fallback.max_concurrent)
                .max(1),
            breaker_failures: u32::try_from(platform.u64_or(BREAKER_FAILURES, u64::from(fallback.breaker_failures)))
                .unwrap_or(fallback.breaker_failures)
                .max(1),
            breaker_open: Duration::from_secs(platform.u64_or(BREAKER_OPEN_SECONDS, fallback.breaker_open.as_secs())),
        }
    }
}

/// One HTTP exchange with the adapter: the status and the body. A transport failure is
/// [`ProviderError::Unavailable`].
#[async_trait]
pub trait Wire: Send + Sync {
    /// Sends `body` (JSON) with `method` to `path` within `deadline`.
    async fn send(
        &self,
        method: &'static str,
        path: &str,
        body: Option<Vec<u8>>,
        deadline: Duration,
    ) -> Result<(u16, Vec<u8>), ProviderError>;
}

/// A loopback `http` endpoint, or a test adapter, through a plain client.
pub struct PlainWire {
    client: reqwest::Client,
    base: Url,
    token: Secret<String>,
}

impl PlainWire {
    /// A client for `base` with the adapter's bearer `token`.
    pub fn new(base: Url, token: Secret<String>) -> Result<Self, reqwest::Error> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self { client, base, token })
    }
}

#[async_trait]
impl Wire for PlainWire {
    async fn send(
        &self,
        method: &'static str,
        path: &str,
        body: Option<Vec<u8>>,
        deadline: Duration,
    ) -> Result<(u16, Vec<u8>), ProviderError> {
        let url = self
            .base
            .join(path.trim_start_matches('/'))
            .map_err(|_| ProviderError::Unavailable)?;
        let method = reqwest::Method::from_bytes(method.as_bytes()).map_err(|_| ProviderError::Unavailable)?;
        let mut request = self
            .client
            .request(method, url)
            .bearer_auth(self.token.expose())
            .timeout(deadline);
        if let Some(body) = body {
            request = request.header("content-type", "application/json").body(body);
        }
        let answer = request.send().await.map_err(|_| ProviderError::Unavailable)?;
        let status = answer.status().as_u16();
        let bytes = answer.bytes().await.map_err(|_| ProviderError::Unavailable)?;
        Ok((status, bytes.to_vec()))
    }
}

/// An `https` endpoint through the guarded client: its roots, its limits, no redirect.
pub struct EgressWire {
    egress: kn_egress::Egress,
    policy: kn_egress::Policy,
    base: Url,
    token: Secret<String>,
}

impl EgressWire {
    /// A guarded client for `base`. The endpoint is the platform's own choice, so its exact
    /// `host:port` is the one allowed host (`net.egress.allowed-hosts` semantics, spec p3/05 C18).
    pub fn new(base: Url, token: Secret<String>, roots: &kn_egress::Roots) -> Result<Self, String> {
        let host = base.host_str().ok_or("the endpoint has no host")?;
        let port = base.port_or_known_default().ok_or("the endpoint has no port")?;
        let entry = if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        let policy = kn_egress::Policy::new(&[port], &[entry], &[] as &[&str]).map_err(|e| e.to_string())?;
        let egress = kn_egress::Egress::new(roots).map_err(|e| e.to_string())?;
        Ok(Self {
            egress,
            policy,
            base,
            token,
        })
    }
}

#[async_trait]
impl Wire for EgressWire {
    async fn send(
        &self,
        method: &'static str,
        path: &str,
        body: Option<Vec<u8>>,
        deadline: Duration,
    ) -> Result<(u16, Vec<u8>), ProviderError> {
        let url = self
            .base
            .join(path.trim_start_matches('/'))
            .map_err(|_| ProviderError::Unavailable)?;
        let method = kn_egress_method(method).ok_or(ProviderError::Unavailable)?;
        let mut request = kn_egress::Request::new(method, url)
            .bearer(self.token.expose())
            .map_err(|_| ProviderError::Unavailable)?;
        if let Some(body) = body {
            request = request
                .header(
                    http::header::CONTENT_TYPE,
                    http::HeaderValue::from_static("application/json"),
                )
                .body(body);
        }
        let limits = kn_egress::Limits {
            connect: deadline,
            total: deadline,
            max_body: 64 * 1024,
        };
        let answer = self
            .egress
            .send(&self.policy, request, limits)
            .await
            .map_err(|_| ProviderError::Unavailable)?;
        Ok((answer.status.as_u16(), answer.body.to_vec()))
    }
}

fn kn_egress_method(method: &str) -> Option<http::Method> {
    http::Method::from_bytes(method.as_bytes()).ok()
}

/// The breaker's state (R17).
#[derive(Default)]
struct Breaker {
    consecutive: u32,
    open_until: Option<Instant>,
}

/// The `kms` provider.
pub struct KmsProvider {
    wire: Arc<dyn Wire>,
    tuning: Arc<dyn Fn() -> Tuning + Send + Sync>,
    breaker: Mutex<Breaker>,
    inflight: AtomicUsize,
    slot_freed: tokio::sync::Notify,
}

struct Metrics {
    calls: Counter<u64>,
    seconds: Histogram<f64>,
}

fn metrics() -> &'static Metrics {
    static METRICS: OnceLock<Metrics> = OnceLock::new();
    METRICS.get_or_init(|| {
        let meter = opentelemetry::global::meter("kn-core");
        Metrics {
            calls: meter
                .u64_counter("kn_kms_calls_total")
                .with_description("Calls to the KMS adapter, by operation and outcome (spec p10/18 R36).")
                .build(),
            seconds: meter
                .f64_histogram("kn_kms_call_seconds")
                .with_description("Duration of calls to the KMS adapter, by operation.")
                .build(),
        }
    })
}

/// Whether the breaker is open now: `kn_kms_breaker_state` (R36), `1` open.
static BREAKER_OPEN: AtomicUsize = AtomicUsize::new(0);

/// `kn_kms_breaker_state`: `1` while a breaker is open in this process.
pub fn breaker_open() -> bool {
    BREAKER_OPEN.load(Ordering::Relaxed) == 1
}

impl KmsProvider {
    /// A provider over `wire`, tuned live by `tuning`.
    pub fn new(wire: Arc<dyn Wire>, tuning: impl Fn() -> Tuning + Send + Sync + 'static) -> Self {
        Self {
            wire,
            tuning: Arc::new(tuning),
            breaker: Mutex::new(Breaker::default()),
            inflight: AtomicUsize::new(0),
            slot_freed: tokio::sync::Notify::new(),
        }
    }

    /// Whether the breaker is open now.
    pub fn is_open(&self) -> bool {
        self.breaker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .open_until
            .is_some_and(|until| until > Instant::now())
    }

    /// `Err` while the breaker is open; the first call after it half-opens it goes through and
    /// shuts it again until its answer.
    fn admit(&self, tuning: &Tuning) -> Result<(), ProviderError> {
        let mut breaker = self.breaker.lock().unwrap_or_else(PoisonError::into_inner);
        match breaker.open_until {
            Some(until) if until > Instant::now() => Err(ProviderError::Unavailable),
            Some(_) => {
                // Half open: one probe, the rest wait a window.
                breaker.open_until = Some(Instant::now() + tuning.breaker_open);
                Ok(())
            }
            None => Ok(()),
        }
    }

    fn record(&self, tuning: &Tuning, unavailable: bool) {
        let mut breaker = self.breaker.lock().unwrap_or_else(PoisonError::into_inner);
        if unavailable {
            breaker.consecutive += 1;
            if breaker.consecutive >= tuning.breaker_failures {
                breaker.open_until = Some(Instant::now() + tuning.breaker_open);
                BREAKER_OPEN.store(1, Ordering::Relaxed);
            }
        } else {
            breaker.consecutive = 0;
            breaker.open_until = None;
            BREAKER_OPEN.store(0, Ordering::Relaxed);
        }
    }

    /// A slot among `kms.max-concurrent-calls`, waiting at most `deadline` for one.
    async fn slot(&self, tuning: &Tuning, deadline: Instant) -> Result<Slot<'_>, ProviderError> {
        loop {
            let held = self.inflight.load(Ordering::Acquire);
            if held < tuning.max_concurrent
                && self
                    .inflight
                    .compare_exchange(held, held + 1, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            {
                return Ok(Slot(self));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(ProviderError::Unavailable);
            }
            let _ = tokio::time::timeout(remaining.min(Duration::from_millis(50)), self.slot_freed.notified()).await;
        }
    }

    async fn call(
        &self,
        op: &'static str,
        method: &'static str,
        path: String,
        body: Option<Value>,
    ) -> Result<Value, ProviderError> {
        let tuning = (self.tuning)();
        let started = Instant::now();
        let deadline = started + tuning.timeout;
        let outcome = async {
            self.admit(&tuning)?;
            let _slot = self.slot(&tuning, deadline).await?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(ProviderError::Unavailable);
            }
            let body = body
                .map(|value| serde_json::to_vec(&value))
                .transpose()
                .map_err(|_| ProviderError::Invalid)?;
            // Only what the wire answered, or failed to, counts against the breaker (R17): a call
            // the open breaker or the concurrency cap turned away made no request.
            let sent = tokio::time::timeout(remaining, self.wire.send(method, &path, body, remaining))
                .await
                .unwrap_or(Err(ProviderError::Unavailable));
            let result = sent.and_then(|(status, answer)| read(status, &answer));
            self.record(&tuning, matches!(result, Err(ProviderError::Unavailable)));
            result
        }
        .await;
        let label = match &outcome {
            Ok(_) => "ok",
            Err(ProviderError::Unavailable) => "unavailable",
            Err(ProviderError::Denied) => "denied",
            Err(ProviderError::NotFound) => "not-found",
            Err(ProviderError::Invalid) => "invalid",
        };
        metrics()
            .calls
            .add(1, &[KeyValue::new("op", op), KeyValue::new("outcome", label)]);
        metrics()
            .seconds
            .record(started.elapsed().as_secs_f64(), &[KeyValue::new("op", op)]);
        outcome
    }
}

struct Slot<'a>(&'a KmsProvider);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.inflight.fetch_sub(1, Ordering::AcqRel);
        self.0.slot_freed.notify_one();
    }
}

/// The adapter's status as a result (the mapping in the protocol's description).
fn read(status: u16, body: &[u8]) -> Result<Value, ProviderError> {
    match status {
        200..=299 => serde_json::from_slice(body).map_err(|_| ProviderError::Unavailable),
        403 => Err(ProviderError::Denied),
        404 => Err(ProviderError::NotFound),
        422 => Err(ProviderError::Invalid),
        // 401 is core's own token refused; 429 and 5xx are the KMS being busy or down.
        _ => Err(ProviderError::Unavailable),
    }
}

fn context_json(context: &WrapContext) -> Value {
    Value::Object(
        context
            .map()
            .into_iter()
            .map(|(k, v)| (k.to_owned(), Value::String(v)))
            .collect(),
    )
}

fn key_of(answer: &Value, member: &str) -> Result<Secret<[u8; 32]>, ProviderError> {
    let text = answer
        .get(member)
        .and_then(Value::as_str)
        .ok_or(ProviderError::Invalid)?;
    let bytes = STANDARD.decode(text).map_err(|_| ProviderError::Invalid)?;
    let key: [u8; 32] = bytes.try_into().map_err(|_| ProviderError::Invalid)?;
    Ok(Secret::new(key))
}

fn bytes_of(answer: &Value, member: &str) -> Result<Vec<u8>, ProviderError> {
    let text = answer
        .get(member)
        .and_then(Value::as_str)
        .ok_or(ProviderError::Invalid)?;
    STANDARD.decode(text).map_err(|_| ProviderError::Invalid)
}

fn path_segment(kek_ref: &str) -> String {
    percent_encoding::utf8_percent_encode(kek_ref, percent_encoding::NON_ALPHANUMERIC).to_string()
}

#[async_trait]
impl KeyProvider for KmsProvider {
    fn name(&self) -> &'static str {
        "kms"
    }

    async fn generate(&self, kek_ref: &str, context: &WrapContext, _: Duration) -> Result<Generated, ProviderError> {
        let answer = self
            .call(
                "generate",
                "POST",
                "/v1/generate".to_owned(),
                Some(json!({"kekRef": kek_ref, "context": context_json(context)})),
            )
            .await?;
        Ok(Generated {
            plaintext: key_of(&answer, "plaintext")?,
            wrapped: bytes_of(&answer, "wrapped")?,
        })
    }

    async fn unwrap(
        &self,
        kek_ref: &str,
        wrapped: &[u8],
        context: &WrapContext,
        _: Duration,
    ) -> Result<Secret<[u8; 32]>, ProviderError> {
        let answer = self
            .call(
                "unwrap",
                "POST",
                "/v1/unwrap".to_owned(),
                Some(json!({
                    "kekRef": kek_ref,
                    "wrapped": STANDARD.encode(wrapped),
                    "context": context_json(context),
                })),
            )
            .await?;
        key_of(&answer, "plaintext")
    }

    async fn rewrap(
        &self,
        old_kek_ref: &str,
        new_kek_ref: &str,
        wrapped: &[u8],
        context: &WrapContext,
        _: Duration,
    ) -> Result<Vec<u8>, ProviderError> {
        let answer = self
            .call(
                "rewrap",
                "POST",
                "/v1/rewrap".to_owned(),
                Some(json!({
                    "oldKekRef": old_kek_ref,
                    "newKekRef": new_kek_ref,
                    "wrapped": STANDARD.encode(wrapped),
                    "context": context_json(context),
                })),
            )
            .await?;
        bytes_of(&answer, "wrapped")
    }

    async fn check(&self, kek_ref: &str, _: Duration) -> Result<KekCheck, ProviderError> {
        match self
            .call("check", "GET", format!("/v1/keys/{}", path_segment(kek_ref)), None)
            .await
        {
            Ok(answer) => Ok(KekCheck {
                usable: answer.get("usable").and_then(Value::as_bool).unwrap_or(false),
                reason: answer
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .chars()
                    .take(200)
                    .collect(),
            }),
            // A KEK the KMS refuses or does not know is an answer: not usable.
            Err(ProviderError::Denied) => Ok(KekCheck {
                usable: false,
                reason: "denied".to_owned(),
            }),
            Err(ProviderError::NotFound) => Ok(KekCheck {
                usable: false,
                reason: "not found".to_owned(),
            }),
            Err(error) => Err(error),
        }
    }
}

/// The adapter endpoint as the bootstrap reads it (R14): `https`, or `http` to a loopback host.
pub fn endpoint(text: &str) -> Result<Url, &'static str> {
    let url = Url::parse(text.trim()).map_err(|_| "is not a URL")?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("must not carry credentials");
    }
    match url.scheme() {
        "https" => Ok(url),
        "http" => {
            let loopback = match url.host() {
                Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
                Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                None => false,
            };
            if loopback {
                Ok(url)
            } else {
                Err("must be https (http only to a loopback host)")
            }
        }
        _ => Err("must be an https URL"),
    }
}

#[cfg(test)]
mod tests;
