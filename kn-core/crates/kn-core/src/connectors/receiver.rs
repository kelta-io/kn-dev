//! The signed inbound receiver (kn-dev spec p10/16 R20-R24), a security path:
//! `POST /{slug}/connector-events/{connector}`, a public route whose tenant is the edge
//! assertion's `tid`, never the URL's slug (as the webhook receiver, spec p3/14 C6).
//!
//! The checks run in this order, and nothing is written before the signature verifies (R21):
//!
//! 1. The request alone: a declared `Content-Length` over `connectors.inbound.max-body-bytes` is
//!    `413`; a media type other than JSON, or any `Content-Encoding` but `identity`, is `415`.
//! 2. A slot of the tenant's deliveries in flight on this replica: over
//!    `connectors.inbound.max-concurrent-verifications` is `503` with `Retry-After: 1`. It is taken
//!    before the body is read, so a slow upload holds it, and before any lookup, so the answer
//!    tells nothing about the name.
//! 3. The connector: [`Registry`], filled only by `ConfigChanged` on `connectors` (rule 3). An
//!    unknown, disabled or foreign name reads no database and is the same `401` as a bad signature.
//! 4. The headers and the signature: the verify-only capability `connectors.inbound` (R24), with
//!    the credential the registry names; the header grammar and the tolerance are its checks.
//! 5. The body: an I-JSON object (`400`), then the connector's `inboundPerMinute` (`429`, after
//!    authentication so it cannot probe), then [`Connectors::receive`] (R22, R23).
//!
//! Every failure to authenticate is one `401` of `application/problem+json`, identical in status,
//! headers and body. A `202` has no body. Logs name the outcome only, never the body, a header
//! value, the key or the query.

use axum::body::{Body, Bytes};
use axum::extract::rejection::PathRejection;
use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_authz::Authenticator;
use core_connectors::call::Admission;
use core_settings::api::RequestHead;
use kn_service::Routes;
use kn_settings::Settings;
use opentelemetry::KeyValue;
use opentelemetry::metrics::Counter;
use serde_json::Value;

use super::inbound::Outcome as Applied;
use super::registry::Registry;
use super::runtime::Connectors;
use crate::inbound_slots::Slots;
use crate::vault::connector_inbound::{Capability, Material, Verdict};
use crate::webhooks::problem;

/// The receiver's route: any path below `connector-events`, so a name outside the grammar answers
/// the receiver's `401`, not the API's `404`.
pub const PATH: &str = "/{slug}/connector-events/{*connector}";
/// The first segment after the slug (a reserved UI segment, R20).
pub const SEGMENT: &str = "connector-events";
/// `connectors.inbound.max-body-bytes`.
pub const MAX_BODY_BYTES: &str = "connectors.inbound.max-body-bytes";
/// `connectors.inbound.max-concurrent-verifications`.
const MAX_CONCURRENT: &str = "connectors.inbound.max-concurrent-verifications";
/// `connectors.inbound.max-tolerance-seconds`.
const MAX_TOLERANCE: &str = "connectors.inbound.max-tolerance-seconds";

/// Whether `path` (the slug included) is the receiver's: the body-limit layer's `413` answers as
/// the receiver does there.
pub fn is_event_path(path: &str) -> bool {
    let mut segments = path.strip_prefix('/').unwrap_or(path).split('/');
    segments.next().is_some_and(|slug| !slug.is_empty()) && segments.next() == Some(SEGMENT)
}

/// The receiver's `413`, for the body-limit layer.
pub fn too_large() -> Response {
    Counters::global().count("too_large");
    problem(StatusCode::PAYLOAD_TOO_LARGE, None)
}

/// `kn_connector_inbound_total{outcome}` (R41): no tenant, connector or reference label.
#[derive(Clone, Debug)]
struct Counters(Counter<u64>);

impl Counters {
    fn global() -> Self {
        Self(
            opentelemetry::global::meter("kn-core")
                .u64_counter("kn.connector.inbound")
                .with_description("Inbound connector deliveries by outcome (kn-dev spec p10/16 R41).")
                .build(),
        )
    }

    fn count(&self, outcome: &'static str) {
        self.0.add(1, &[KeyValue::new("outcome", outcome)]);
    }
}

/// The receiver's state.
#[derive(Clone)]
pub struct ConnectorsState {
    auth: Authenticator,
    settings: Settings,
    registry: Registry,
    capability: Capability,
    runtime: Connectors,
    in_flight: Slots,
    counters: Counters,
}

impl std::fmt::Debug for ConnectorsState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectorsState").finish_non_exhaustive()
    }
}

impl ConnectorsState {
    /// The receiver over its parts, wired once in `service()`.
    pub fn new(
        auth: Authenticator,
        settings: Settings,
        registry: Registry,
        capability: Capability,
        runtime: Connectors,
    ) -> Self {
        Self {
            auth,
            settings,
            registry,
            capability,
            runtime,
            in_flight: Slots::default(),
            counters: Counters::global(),
        }
    }

    /// The registry, for the dispatcher.
    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// The runtime, for the other doors.
    pub fn runtime(&self) -> &Connectors {
        &self.runtime
    }

    /// The capability, for the self-test.
    pub fn capability(&self) -> &Capability {
        &self.capability
    }
}

/// Adds the receiver.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ConnectorsState: FromRef<S>,
{
    routes.post(PATH, receive)
}

fn values<'h>(headers: &'h HeaderMap, name: &str) -> Vec<&'h [u8]> {
    headers.get_all(name).iter().map(HeaderValue::as_bytes).collect()
}

fn declared_length(headers: &HeaderMap) -> Option<u64> {
    headers.get(header::CONTENT_LENGTH)?.to_str().ok()?.trim().parse().ok()
}

fn accepted() -> Response {
    let mut response = StatusCode::ACCEPTED.into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn retry_after(mut response: Response, seconds: u64) -> Response {
    if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
        response.headers_mut().insert(header::RETRY_AFTER, value);
    }
    response
}

/// `POST /{slug}/connector-events/{connector}`.
async fn receive(
    State(state): State<ConnectorsState>,
    head: RequestHead,
    path: Result<Path<(String, String)>, PathRejection>,
    body: Body,
) -> Response {
    let (outcome, response) = match path {
        Ok(Path((_slug, connector))) => deliver(&state, &head, &connector, body).await,
        // A path that does not decode names no connector: the receiver's `401`.
        Err(_) => ("refused", problem(StatusCode::UNAUTHORIZED, None)),
    };
    state.counters.count(outcome);
    tracing::debug!(outcome, "connector delivery");
    response
}

fn unauthenticated() -> (&'static str, Response) {
    ("refused", problem(StatusCode::UNAUTHORIZED, None))
}

/// R40: counts a refused delivery for the audit window, after the answer is decided: a task of its
/// own, so the answer waits for no write.
fn refused(state: &ConnectorsState, scope: &kn_db::TenantScope, connector: &str) {
    let (runtime, scope, connector) = (state.runtime.clone(), scope.clone(), connector.to_owned());
    tokio::spawn(async move {
        let _ = super::refused::record(&runtime, &scope, &connector).await;
    });
}

async fn deliver(state: &ConnectorsState, head: &RequestHead, connector: &str, body: Body) -> (&'static str, Response) {
    // The tenant is the assertion's `tid`; an assertion that does not verify is a `401`.
    let Ok((tenant, _assertion)) = state.auth.asserted_tenant(head) else {
        return unauthenticated();
    };
    let view = state
        .settings
        .tenant(tenant.id)
        .await
        .unwrap_or_else(|_| state.settings.platform());
    // (a) the request alone.
    let cap = view.u64_or(MAX_BODY_BYTES, 262_144);
    let too_big = || ("too_large", problem(StatusCode::PAYLOAD_TOO_LARGE, None));
    if declared_length(&head.headers).is_some_and(|declared| declared > cap) {
        return too_big();
    }
    let content_types = values(&head.headers, header::CONTENT_TYPE.as_str());
    let encodings = values(&head.headers, header::CONTENT_ENCODING.as_str());
    if !core_flows::webhooks::media_type(&content_types, &encodings) {
        return ("unsupported_type", problem(StatusCode::UNSUPPORTED_MEDIA_TYPE, None));
    }
    // The slot, before the body and before the name is looked up.
    let slots = view.u64_or(MAX_CONCURRENT, 16).clamp(1, 256);
    let Some(_slot) = state.in_flight.take(tenant.id, slots) else {
        return ("busy", retry_after(problem(StatusCode::SERVICE_UNAVAILABLE, None), 1));
    };
    let Ok(body): Result<Bytes, _> = axum::body::to_bytes(body, usize::try_from(cap).unwrap_or(usize::MAX)).await
    else {
        return too_big();
    };
    // (b) the connector, from memory: unknown, disabled and foreign names read no database.
    let Some(entry) = state.registry.get(tenant.id, connector) else {
        return unauthenticated();
    };
    // (c, d) the headers and the signature, by the verify-only capability.
    let max_tolerance = view.u64_or(MAX_TOLERANCE, 900);
    let signature = values(&head.headers, &entry.signature_header);
    let timestamp = entry
        .timestamp_header
        .as_deref()
        .map(|name| values(&head.headers, name))
        .unwrap_or_default();
    let material = Material {
        scheme: entry.scheme,
        signature: &signature,
        timestamp: if entry.scheme == core_vault::capabilities::Scheme::StandardWebhooks {
            &[]
        } else {
            &timestamp
        },
        id: &[],
        tolerance: entry.tolerance.min(max_tolerance),
        body: &body,
    };
    // Standard Webhooks names its own headers.
    let standard_id = values(&head.headers, core_flows::webhooks::signature::ID);
    let standard_timestamp = values(&head.headers, core_flows::webhooks::signature::TIMESTAMP);
    let standard_signature = values(&head.headers, core_flows::webhooks::signature::SIGNATURE);
    let material = if entry.scheme == core_vault::capabilities::Scheme::StandardWebhooks {
        Material {
            signature: &standard_signature,
            timestamp: &standard_timestamp,
            id: &standard_id,
            ..material
        }
    } else {
        material
    };
    let scope = tenant.scope();
    match state
        .capability
        .verify(&scope, connector, &entry.secret, &material)
        .await
    {
        Ok(Verdict::Verified) => {}
        Ok(Verdict::Signature) => {
            refused(state, &scope, connector);
            return unauthenticated();
        }
        Ok(Verdict::Unavailable(reason)) => {
            tracing::warn!(reason, "an inbound connector's secret cannot verify deliveries");
            return unauthenticated();
        }
        Err(error) => {
            tracing::error!(%error, "verifying a connector delivery failed");
            return ("error", problem(StatusCode::INTERNAL_SERVER_ERROR, None));
        }
    }
    // (e) the body, then the connector's inbound limit (after authentication).
    let Ok(parsed) = core_flows::webhooks::input(&body) else {
        let errors = [(String::new(), "type")];
        return ("invalid", problem(StatusCode::BAD_REQUEST, Some(&errors)));
    };
    let loaded = match state.runtime.load(&scope, connector).await {
        Ok(Some(loaded)) if loaded.connector.enabled && loaded.connector.inbound.is_some() => loaded,
        // The registry has not followed a change yet: as a bad signature.
        Ok(_) => return unauthenticated(),
        Err(error) => {
            tracing::error!(%error, "reading a connector for a delivery failed");
            return ("error", problem(StatusCode::INTERNAL_SERVER_ERROR, None));
        }
    };
    let store = state.runtime.store_of(&scope).await;
    match store
        .admit_inbound(connector, &loaded.connector.limits, jiff::Timestamp::now().as_second())
        .await
    {
        Ok(Admission::Granted) => {}
        Ok(Admission::Wait(seconds)) => {
            return (
                "rate_limited",
                retry_after(problem(StatusCode::TOO_MANY_REQUESTS, None), seconds),
            );
        }
        Err(_) => return ("error", problem(StatusCode::INTERNAL_SERVER_ERROR, None)),
    }
    apply(state, &scope, &loaded, &parsed, &body).await
}

async fn apply(
    state: &ConnectorsState,
    scope: &kn_db::TenantScope,
    loaded: &super::runtime::Loaded,
    body: &Value,
    raw: &[u8],
) -> (&'static str, Response) {
    match state.runtime.receive(scope, loaded, "vendor", body, raw).await {
        Ok(outcome) => (
            match outcome {
                Applied::Duplicate => "duplicate",
                Applied::Orphan => "orphan",
                Applied::Ignored(_) => "ignored",
                Applied::NoChange(_) | Applied::Applied(..) => "matched",
            },
            accepted(),
        ),
        Err(error) => {
            tracing::error!(%error, "storing a connector delivery failed");
            ("error", problem(StatusCode::INTERNAL_SERVER_ERROR, None))
        }
    }
}

impl ConnectorsState {
    /// R38: the self-test of connector `name`: its credential, one operation marked `safeToTest`
    /// against the vendor in `live` mode, and a message of its own scheme signed through the
    /// verify-only capability's twin and verified by the capability, so the key never leaves the
    /// vault. Each answer is `PASSED` or a code; `None` when the connector does not exist.
    pub async fn self_test(
        &self,
        scope: &kn_db::TenantScope,
        name: &str,
        _by: uuid::Uuid,
    ) -> Result<Option<Value>, kn_service::BoxError> {
        use core_connectors::config::{Kind, Mode};
        use core_vault::capabilities::{HeaderNames, Scheme};

        let Some(loaded) = self.runtime.load(scope, name).await? else {
            return Ok(None);
        };
        let connector = &loaded.connector;
        // (1) The credential.
        let credential = match (&connector.kind, &connector.api) {
            (Some(Kind::Api), Some(api)) => self.test_credential(scope, api).await?,
            _ => "NOT_APPLICABLE".to_owned(),
        };
        // (2) One safe operation, live.
        let operation = match loaded.operations.iter().find(|op| op.safe_to_test) {
            None => "NOT_APPLICABLE".to_owned(),
            Some(_) if connector.mode == Mode::Double || !connector.enabled => "SKIPPED".to_owned(),
            Some(op) => {
                let request = super::runtime::Request {
                    connector: name.to_owned(),
                    operation: op.key.clone(),
                    caller_kind: core_connectors::config::CallerKind::Flow,
                    caller: "self-test".to_owned(),
                    input: op.test_input.clone().unwrap_or_else(|| serde_json::json!({})),
                    idempotency_key: format!("selftest-{}", uuid::Uuid::now_v7()),
                    correlation: None,
                    asynchronous: false,
                    timeout_ms: None,
                };
                match self.runtime.call(scope, request).await {
                    Ok(outcome) => match outcome.failure {
                        None => "PASSED".to_owned(),
                        Some(failure) => failure.name.as_str().to_owned(),
                    },
                    Err(_) => "REFUSED".to_owned(),
                }
            }
        };
        // (3) The inbound path: signed by the vault's twin, verified by the capability.
        let inbound = match connector.inbound.as_ref() {
            None => "NOT_APPLICABLE".to_owned(),
            Some(config) => match (config.secret.as_deref(), Scheme::parse(&config.scheme)) {
                (Some(secret), Some(scheme)) => {
                    let body = br#"{"selfTest":true}"#;
                    let names = HeaderNames {
                        signature: &config.signature_header,
                        timestamp: config.timestamp_header.as_deref(),
                    };
                    match self.capability.sign(scope, name, secret, scheme, names, body).await {
                        Err(reason) => {
                            tracing::debug!(reason, "the connector self-test could not sign");
                            "SECRET_UNAVAILABLE".to_owned()
                        }
                        Ok(headers) => {
                            let of = |header: &str| -> Vec<Vec<u8>> {
                                headers
                                    .iter()
                                    .filter(|(n, _)| n.eq_ignore_ascii_case(header))
                                    .map(|(_, v)| v.clone().into_bytes())
                                    .collect()
                            };
                            let (signature, timestamp, id) = if scheme == Scheme::StandardWebhooks {
                                (
                                    of(core_flows::webhooks::signature::SIGNATURE),
                                    of(core_flows::webhooks::signature::TIMESTAMP),
                                    of(core_flows::webhooks::signature::ID),
                                )
                            } else {
                                (
                                    of(&config.signature_header),
                                    config.timestamp_header.as_deref().map(of).unwrap_or_default(),
                                    Vec::new(),
                                )
                            };
                            fn refs(v: &[Vec<u8>]) -> Vec<&[u8]> {
                                v.iter().map(Vec::as_slice).collect()
                            }
                            let (signature, timestamp, id) = (refs(&signature), refs(&timestamp), refs(&id));
                            let material = Material {
                                scheme,
                                signature: &signature,
                                timestamp: &timestamp,
                                id: &id,
                                tolerance: config.tolerance_seconds,
                                body,
                            };
                            match self.capability.verify(scope, name, secret, &material).await? {
                                Verdict::Verified => "PASSED".to_owned(),
                                Verdict::Signature => "SIGNATURE_REFUSED".to_owned(),
                                Verdict::Unavailable(_) => "SECRET_UNAVAILABLE".to_owned(),
                            }
                        }
                    }
                }
                _ => "SECRET_UNAVAILABLE".to_owned(),
            },
        };
        Ok(Some(
            serde_json::json!({"credential": credential, "operation": operation, "inbound": inbound}),
        ))
    }

    /// R9: the credential's test. An OAuth 2.0 credential requests a token and discards it; any
    /// other type only reports whether the credential is ready (active, with a secret).
    async fn test_credential(&self, scope: &kn_db::TenantScope, api: &str) -> Result<String, kn_service::BoxError> {
        use super::oauth2::Refused;
        let mut tx = self
            .runtime
            .db()
            .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:connectors/self-test"))
            .await?;
        let found: Option<(String, Option<String>)> =
            sqlx::query_as("SELECT base_url, credential FROM api WHERE tenant_id = $1 AND name = $2")
                .bind(tx.tenant().as_uuid())
                .bind(api)
                .fetch_optional(tx.conn())
                .await?;
        let Some((base_url, Some(credential))) = found else {
            tx.rollback().await?;
            return Ok("NOT_APPLICABLE".to_owned());
        };
        let row = crate::vault::store::api_credential(&mut tx, &credential).await?;
        tx.rollback().await?;
        let Some(row) = row else {
            return Ok("CREDENTIAL_UNAVAILABLE".to_owned());
        };
        if row.credential_type != core_vault::capabilities::OAUTH2_TYPE {
            return Ok(if row.active && row.secret_set {
                "PASSED"
            } else {
                "CREDENTIAL_UNAVAILABLE"
            }
            .to_owned());
        }
        Ok(match self.runtime.minter().test(scope, &credential, &base_url).await {
            Ok(()) => "PASSED",
            Err(Refused::Rejected) => "REJECTED",
            Err(Refused::Unreachable) => "UNREACHABLE",
            Err(Refused::Timeout) => "TIMEOUT",
            Err(Refused::Blocked) => "DESTINATION_BLOCKED",
            Err(Refused::Credential(_) | Refused::Malformed(_)) => "CREDENTIAL_UNAVAILABLE",
            Err(Refused::Internal) => "INTERNAL",
        }
        .to_owned())
    }
}
