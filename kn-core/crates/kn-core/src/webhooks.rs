//! The webhook receiver (spec p3/14 C6–C13), a security path: `POST /{slug}/hooks/{flow}`, a
//! public route whose tenant is the edge assertion's `tid`, never the URL's slug (C6).
//!
//! The checks run in this order, and nothing is written before the signature verifies:
//!
//! 1. The request alone (C7): a declared `Content-Length` over the cap is `413` (the smaller of
//!    `flows.webhook.max-body-bytes` and `flows.run.max-state-bytes` less 4096); a media type
//!    other than JSON, or any `Content-Encoding` but `identity`, is `415`.
//! 2. The headers (C8 a): `webhook-id`, `webhook-timestamp`, `webhook-signature`, each once, in
//!    their grammars, the timestamp within `flows.webhook.tolerance-seconds`.
//! 3. The tenant's verifications in flight on this replica (C8 b): over
//!    `flows.webhook.max-concurrent-verifications` is `503` with `Retry-After: 1`. The slot is
//!    taken before the body is read, so a slow upload holds it; a body without a length that
//!    passes the cap is `413` here.
//! 4. The flow (C8 c): [`WebhookRegistry`], filled and changed only by `ConfigChanged` on
//!    `flows` (rule 3). An unknown name reads no database. A path that does not decode is the
//!    same `401`.
//! 5. The signature (C8 d): the vault's verify-only capability `flows.webhook` (C5), with the
//!    credential the registry names; the run starts only while the flow's row still names it.
//! 6. The body (C9): an I-JSON object, else `400` at `""` with code `type`; then
//!    [`core_flow_runs::WebhookStart`]: the flow's row and its credential, the `inputSchema`, the
//!    run-as user, the queue bound and the delivery's id (C10).
//!
//! Every failure of 2, 4 and 5, and a flow row that no longer names the verifying credential, is
//! the same `401`. Answers are RFC 9457 problem documents with only `type`, `title` and
//! `status` (and a `400`'s `errors`); a `202` has no body (C11). The
//! receiver's logs name the outcome, and the flow only after authentication; never the body, a
//! header value, the key or the query (C13).

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::rejection::PathRejection;
use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_authz::Authenticator;
use core_events::{ConfigDelivery, ConfigDispatcher, ConfigRegistry};
use core_flow_runs::{Started, WebhookStart};
use core_flows::webhooks::signature::{self, Delivery};
use core_flows::webhooks::{
    MAX_BODY_BYTES, MAX_CONCURRENT_VERIFICATIONS, TOLERANCE_SECONDS, TRIGGER_TYPE, body_cap, input, media_type,
};
use core_settings::api::RequestHead;
use core_tenancy::TenantRegistry;
use kn_db::{Db, TenantId, TenantScope};
use kn_service::Routes;
use kn_settings::{Settings, View};
use opentelemetry::KeyValue;
use opentelemetry::metrics::Counter;
use serde_json::{Value, json};

use crate::vault::webhook::{Capability, Verdict};

#[cfg(test)]
mod tests;

/// The receiver's route: any path below `hooks`, so a name outside the flow-name grammar answers
/// the receiver's `401`, not the API's `404`.
pub const PATH: &str = "/{slug}/hooks/{*flow}";
/// The first segment after the slug.
pub const SEGMENT: &str = "hooks";
/// The collection whose `ConfigChanged` feeds the registry.
pub const FLOWS: &str = core_metadata::flows::FLOWS;
/// `flows.run.max-state-bytes`: the room a body shares with `$.trigger` and `$.run`.
const MAX_STATE_BYTES: &str = core_flow_runs::MAX_STATE_BYTES_KEY;
/// The answer to a `401`'s challenge (RFC 9110 §15.5.2).
const CHALLENGE: &str = "StandardWebhooks";
/// The media type of every answer but a `202`.
const PROBLEM: &str = "application/problem+json";
/// How often `secret_unavailable` logs one flow.
const WARN_EVERY: Duration = Duration::from_secs(60);

/// What a delivery came to, the counter's `outcome` (C13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// `202`: a run started.
    Accepted,
    /// `202`: a run of the flow already holds the id.
    Replayed,
    /// `401`.
    Unauthenticated,
    /// `400`.
    Invalid,
    /// `413`.
    TooLarge,
    /// `415`.
    UnsupportedType,
    /// `503`: the run-as user is inactive.
    RunAsInactive,
    /// `503`: the flow's queue is full.
    QueueFull,
    /// `503`: the tenant's verifications in flight are at the cap.
    Busy,
    /// `401`: the flow's credential cannot verify (not the signature).
    SecretUnavailable,
}

impl Outcome {
    /// Its label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Replayed => "replayed",
            Self::Unauthenticated => "unauthenticated",
            Self::Invalid => "invalid",
            Self::TooLarge => "too_large",
            Self::UnsupportedType => "unsupported_type",
            Self::RunAsInactive => "run_as_inactive",
            Self::QueueFull => "queue_full",
            Self::Busy => "busy",
            Self::SecretUnavailable => "secret_unavailable",
        }
    }
}

/// `kn_flow_webhook_deliveries_total{outcome}`.
#[derive(Clone, Debug)]
struct Deliveries(Counter<u64>);

impl Deliveries {
    fn global() -> Self {
        Self(
            opentelemetry::global::meter("kn-core")
                .u64_counter("kn.flow.webhook.deliveries")
                .with_description("Webhook deliveries by outcome (spec p3/14 C13).")
                .build(),
        )
    }

    fn count(&self, outcome: Outcome) {
        self.0.add(1, &[KeyValue::new("outcome", outcome.label())]);
    }
}

/// The reason phrase of `status` (RFC 9110 §15; `413` is "Content Too Large").
fn title(status: StatusCode) -> &'static str {
    match status {
        StatusCode::PAYLOAD_TOO_LARGE => "Content Too Large",
        other => other.canonical_reason().unwrap_or("Error"),
    }
}

/// A problem document (C11): the same status, headers and body for every answer of a status,
/// apart from a `400`'s `errors` and the `Retry-After` the caller sets.
pub fn problem(status: StatusCode, errors: Option<&[(String, &'static str)]>) -> Response {
    let mut document = json!({
        "type": "about:blank",
        "title": title(status),
        "status": status.as_u16(),
    });
    if let Some(errors) = errors {
        document["errors"] = Value::Array(
            errors
                .iter()
                .map(|(pointer, code)| json!({"pointer": pointer, "code": code}))
                .collect(),
        );
    }
    let mut response = (status, document.to_string()).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(PROBLEM));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if status == StatusCode::UNAUTHORIZED {
        headers.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static(CHALLENGE));
    }
    response
}

fn retry_after(mut response: Response, seconds: u64) -> Response {
    if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
        response.headers_mut().insert(header::RETRY_AFTER, value);
    }
    response
}

fn accepted() -> Response {
    let mut response = StatusCode::ACCEPTED.into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Whether `path` (the slug included) is the receiver's: the body-limit layer's `413` answers
/// as the receiver does there (C11).
pub fn is_hook_path(path: &str) -> bool {
    let mut segments = path.strip_prefix('/').unwrap_or(path).split('/');
    segments.next().is_some_and(|slug| !slug.is_empty()) && segments.next() == Some(SEGMENT)
}

/// The receiver's `413`, for the body-limit layer.
pub fn too_large() -> Response {
    Deliveries::global().count(Outcome::TooLarge);
    problem(StatusCode::PAYLOAD_TOO_LARGE, None)
}

/// An active webhook flow, as the receiver needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookFlow {
    /// The credential its `trigger.config.secret` names.
    pub secret: String,
}

/// One tenant's active webhook flows, by name.
pub type TenantHooks = BTreeMap<String, HookFlow>;

/// Every tenant's active webhook flows.
type Hooks = HashMap<TenantId, Arc<TenantHooks>>;

/// The registry of webhook flows (C8 c): filled and changed only in its `ConfigChanged` handler
/// on `flows` (rule 3), one tenant re-read per change and every tenant on a reload.
#[derive(Clone)]
pub struct WebhookRegistry {
    hooks: Arc<ConfigRegistry<Hooks>>,
    db: Db,
    tenants: TenantRegistry,
}

impl std::fmt::Debug for WebhookRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebhookRegistry").finish_non_exhaustive()
    }
}

/// The active webhook flows of the transaction's tenant.
async fn read_hooks(tx: &mut kn_db::TenantTx<'_>) -> Result<TenantHooks, sqlx::Error> {
    let rows: Vec<(String, Value)> =
        sqlx::query_as("SELECT name, trigger FROM flow WHERE tenant_id = $1 AND active AND trigger->>'type' = $2")
            .bind(tx.tenant().as_uuid())
            .bind(TRIGGER_TYPE)
            .fetch_all(tx.conn())
            .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(name, trigger)| {
            let secret = trigger.pointer("/config/secret")?.as_str()?.to_owned();
            Some((name, HookFlow { secret }))
        })
        .collect())
}

impl WebhookRegistry {
    /// Empty until the first delivery (the subscription's initial reload).
    pub fn new(db: Db, tenants: TenantRegistry) -> Self {
        Self {
            hooks: Arc::new(ConfigRegistry::new(HashMap::new())),
            db,
            tenants,
        }
    }

    /// `tenant`'s flow `name`, from memory.
    pub fn get(&self, tenant: TenantId, name: &str) -> Option<HookFlow> {
        self.hooks.get().get(&tenant)?.get(name).cloned()
    }

    async fn read(&self, scope: &TenantScope) -> Result<Arc<TenantHooks>, kn_service::BoxError> {
        let mut tx = self
            .db
            .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:webhooks"))
            .await?;
        let hooks = read_hooks(&mut tx).await?;
        tx.commit().await?;
        Ok(Arc::new(hooks))
    }

    /// The handler: a change on `flows` re-reads its tenant; a reload re-reads the tenant it
    /// names, or every tenant.
    pub async fn apply(&self, delivery: &ConfigDelivery) -> Result<(), kn_service::BoxError> {
        let reloaded = delivery.is_reloaded();
        let named = if reloaded {
            delivery.requested_reload().and_then(|reload| reload.tenant())
        } else {
            delivery.tenant()
        };
        self.hooks
            .apply(delivery, |current, _| async move {
                let mut next: Hooks = (*current).clone();
                match named {
                    Some(id) => match self.tenants.get(id) {
                        Some(tenant) => {
                            next.insert(id, self.read(&tenant.scope()).await?);
                        }
                        None => {
                            next.remove(&id);
                        }
                    },
                    None if reloaded => {
                        next.clear();
                        for tenant in self.tenants.snapshot().iter() {
                            next.insert(tenant.id, self.read(&tenant.scope()).await?);
                        }
                    }
                    // A platform change of `flows` names no tenant's flow.
                    None => {}
                }
                Ok::<_, kn_service::BoxError>(next)
            })
            .await?;
        Ok(())
    }

    /// Adds the handler to `dispatcher`.
    pub fn follow(&self, dispatcher: ConfigDispatcher) -> ConfigDispatcher {
        let registry = self.clone();
        dispatcher.on(FLOWS, move |delivery| {
            let registry = registry.clone();
            async move { registry.apply(&delivery).await }
        })
    }
}

/// `platform.public-base-url`, the origin of a flow's `webhookUrl` (C14).
const PUBLIC_BASE_URL: &str = "platform.public-base-url";

/// C14: the `flows` extension, whose computed `webhookUrl` the record routes render.
#[derive(Clone)]
pub struct UrlExtension {
    settings: Settings,
    tenants: TenantRegistry,
}

impl std::fmt::Debug for UrlExtension {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UrlExtension").finish_non_exhaustive()
    }
}

impl UrlExtension {
    /// Over the platform's settings and the tenants' slugs.
    pub fn new(settings: Settings, tenants: TenantRegistry) -> Self {
        Self { settings, tenants }
    }
}

impl core_api::extension::RecordExtension for UrlExtension {
    fn input_only(&self) -> &'static [&'static str] {
        &[]
    }

    fn computed<'a>(
        &'a self,
        tx: &'a mut kn_db::TenantTx<'_>,
        ids: &'a [uuid::Uuid],
    ) -> futures::future::BoxFuture<'a, Result<core_api::extension::Computed, core_api::error::ApiError>> {
        Box::pin(async move {
            let base = self
                .settings
                .platform()
                .get::<Option<String>>(PUBLIC_BASE_URL)
                .ok()
                .flatten()
                .unwrap_or_default();
            let slug = self.tenants.get(tx.tenant()).map(|tenant| tenant.slug.clone());
            let rows: Vec<(uuid::Uuid, String, Option<String>)> =
                sqlx::query_as("SELECT id, name, trigger->>'type' FROM flow WHERE tenant_id = $1 AND id = ANY($2)")
                    .bind(tx.tenant().as_uuid())
                    .bind(ids)
                    .fetch_all(tx.conn())
                    .await
                    .map_err(|e| core_api::error::ApiError::internal(&e))?;
            let mut computed: core_api::extension::Computed = ids
                .iter()
                .map(|id| {
                    (
                        *id,
                        serde_json::Map::from_iter([("webhookUrl".to_owned(), Value::Null)]),
                    )
                })
                .collect();
            for (id, name, kind) in rows {
                let url = slug
                    .as_deref()
                    .and_then(|slug| core_flows::webhooks::webhook_url(&base, slug, &name, kind.as_deref()));
                if let Some(attributes) = computed.get_mut(&id) {
                    attributes.insert("webhookUrl".to_owned(), url.map_or(Value::Null, Value::String));
                }
            }
            Ok(computed)
        })
    }
}

/// The receiver's state.
#[derive(Clone)]
pub struct WebhookState {
    inner: Arc<Inner>,
}

struct Inner {
    auth: Authenticator,
    settings: Settings,
    registry: WebhookRegistry,
    capability: Capability,
    start: WebhookStart,
    in_flight: Mutex<HashMap<TenantId, u64>>,
    warned: Mutex<HashMap<(TenantId, String), Instant>>,
    deliveries: Deliveries,
}

impl std::fmt::Debug for WebhookState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebhookState").finish_non_exhaustive()
    }
}

/// A slot of the tenant's verifications in flight, freed on drop.
struct Permit<'a> {
    inner: &'a Inner,
    tenant: TenantId,
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut counts = self.inner.in_flight.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = counts.get_mut(&self.tenant) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                counts.remove(&self.tenant);
            }
        }
    }
}

impl Inner {
    fn permit(&self, tenant: TenantId, cap: u64) -> Option<Permit<'_>> {
        let mut counts = self.in_flight.lock().unwrap_or_else(PoisonError::into_inner);
        let count = counts.entry(tenant).or_insert(0);
        if *count >= cap {
            return None;
        }
        *count += 1;
        Some(Permit { inner: self, tenant })
    }

    /// Whether `secret_unavailable` may log `flow` now: once a minute per flow.
    fn may_warn(&self, tenant: TenantId, flow: &str) -> bool {
        let now = Instant::now();
        let mut warned = self.warned.lock().unwrap_or_else(PoisonError::into_inner);
        warned.retain(|_, at| now.duration_since(*at) < WARN_EVERY);
        let key = (tenant, flow.to_owned());
        if warned.contains_key(&key) {
            return false;
        }
        warned.insert(key, now);
        true
    }
}

impl WebhookState {
    /// The receiver over its parts, wired once in `service()`.
    pub fn new(
        auth: Authenticator,
        settings: Settings,
        registry: WebhookRegistry,
        capability: Capability,
        start: WebhookStart,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                auth,
                settings,
                registry,
                capability,
                start,
                in_flight: Mutex::new(HashMap::new()),
                warned: Mutex::new(HashMap::new()),
                deliveries: Deliveries::global(),
            }),
        }
    }

    /// The registry, for the dispatcher.
    pub fn registry(&self) -> &WebhookRegistry {
        &self.inner.registry
    }
}

/// Adds the receiver.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    WebhookState: FromRef<S>,
{
    routes.post(PATH, receive)
}

fn values<'h>(headers: &'h HeaderMap, name: &str) -> Vec<&'h [u8]> {
    headers.get_all(name).iter().map(HeaderValue::as_bytes).collect()
}

fn header_values<'h>(headers: &'h HeaderMap, name: &HeaderName) -> Vec<&'h [u8]> {
    headers.get_all(name).iter().map(HeaderValue::as_bytes).collect()
}

fn declared_length(headers: &HeaderMap) -> Option<u64> {
    headers.get(header::CONTENT_LENGTH)?.to_str().ok()?.trim().parse().ok()
}

/// `POST /{slug}/hooks/{flow}`.
async fn receive(
    State(state): State<WebhookState>,
    head: RequestHead,
    path: Result<Path<(String, String)>, PathRejection>,
    body: Body,
) -> Response {
    let inner = &state.inner;
    // C11: a path that does not decode (`%FF`, say) names no flow: the receiver's `401`, never
    // the extractor's plain-text `400`.
    let (outcome, response) = match path {
        Ok(Path((_slug, flow))) => deliver(inner, &head, &flow, body).await,
        Err(_) => (Some(Outcome::Unauthenticated), problem(StatusCode::UNAUTHORIZED, None)),
    };
    if let Some(outcome) = outcome {
        inner.deliveries.count(outcome);
        tracing::debug!(outcome = outcome.label(), "webhook delivery");
    }
    response
}

fn view_or_platform(settings: &Settings, view: Result<View, kn_settings::SettingsError>) -> View {
    view.unwrap_or_else(|error| {
        tracing::warn!(%error, "tenant settings unreadable; the platform's webhook limits apply");
        settings.platform()
    })
}

/// The checks of the module docs, in order: the outcome to count (none for an internal error)
/// and the answer.
async fn deliver(inner: &Inner, head: &RequestHead, flow: &str, body: Body) -> (Option<Outcome>, Response) {
    let unauthenticated = || (Some(Outcome::Unauthenticated), problem(StatusCode::UNAUTHORIZED, None));
    // C6: the tenant is the assertion's `tid`; an assertion that does not verify is a `401`.
    let Ok((tenant, _assertion)) = inner.auth.asserted_tenant(head) else {
        return unauthenticated();
    };
    let view = view_or_platform(&inner.settings, inner.settings.tenant(tenant.id).await);
    // 1. C7: the request alone.
    let cap = body_cap(
        view.u64_or(MAX_BODY_BYTES, 131_072),
        view.u64_or(MAX_STATE_BYTES, 262_144),
    );
    let too_large = || (Some(Outcome::TooLarge), problem(StatusCode::PAYLOAD_TOO_LARGE, None));
    if declared_length(&head.headers).is_some_and(|declared| declared > cap) {
        return too_large();
    }
    let content_types = header_values(&head.headers, &header::CONTENT_TYPE);
    let encodings = header_values(&head.headers, &header::CONTENT_ENCODING);
    if !media_type(&content_types, &encodings) {
        return (
            Some(Outcome::UnsupportedType),
            problem(StatusCode::UNSUPPORTED_MEDIA_TYPE, None),
        );
    }
    // 2. C8 (a): the headers.
    let tolerance = view.u64_or(TOLERANCE_SECONDS, 300).clamp(30, 600);
    let received_at = jiff::Timestamp::now();
    let Ok(delivery) = signature::parse(
        &values(&head.headers, signature::ID),
        &values(&head.headers, signature::TIMESTAMP),
        &values(&head.headers, signature::SIGNATURE),
        received_at.as_second(),
        tolerance,
    ) else {
        return unauthenticated();
    };
    // 3. C8 (b): the tenant's verifications in flight on this replica, before the body is read
    // (a slow upload holds its slot) and before any lookup.
    let slots = view.u64_or(MAX_CONCURRENT_VERIFICATIONS, 16).clamp(1, 256);
    let Some(_permit) = inner.permit(tenant.id, slots) else {
        return (
            Some(Outcome::Busy),
            retry_after(problem(StatusCode::SERVICE_UNAVAILABLE, None), 1),
        );
    };
    // C7: a body without a `Content-Length` is read up to the cap, under the permit.
    let Ok(body): Result<Bytes, _> = axum::body::to_bytes(body, usize::try_from(cap).unwrap_or(usize::MAX)).await
    else {
        return too_large();
    };
    // 4. C8 (c): the flow, from memory.
    let Some(hook) = inner.registry.get(tenant.id, flow) else {
        return unauthenticated();
    };
    // 5. C8 (d), C5: the signature.
    let scope = tenant.scope();
    let credential = match inner
        .capability
        .verify(&scope, flow, &hook.secret, &delivery, &body)
        .await
    {
        Ok(Verdict::Verified(credential)) => credential,
        Ok(Verdict::Signature) => return unauthenticated(),
        Ok(Verdict::Unavailable(reason)) => {
            if inner.may_warn(tenant.id, flow) {
                tracing::warn!(flow, reason, "an active webhook flow's secret cannot verify deliveries");
            }
            return (
                Some(Outcome::SecretUnavailable),
                problem(StatusCode::UNAUTHORIZED, None),
            );
        }
        Err(error) => {
            tracing::error!(%error, "verifying a webhook delivery failed");
            return (None, problem(StatusCode::INTERNAL_SERVER_ERROR, None));
        }
    };
    // 6. C9, C10: the body and the run.
    let Ok(body) = input(&body) else {
        let errors = [(String::new(), "type")];
        return (Some(Outcome::Invalid), problem(StatusCode::BAD_REQUEST, Some(&errors)));
    };
    start(inner, &scope, flow, credential, &delivery, received_at, body, tolerance).await
}

#[allow(clippy::too_many_arguments)] // the delivery's parts, each checked by a step above
async fn start(
    inner: &Inner,
    scope: &TenantScope,
    flow: &str,
    credential: uuid::Uuid,
    delivery: &Delivery,
    received_at: jiff::Timestamp,
    body: Value,
    tolerance: u64,
) -> (Option<Outcome>, Response) {
    let Ok(sent_at) = jiff::Timestamp::from_second(delivery.seconds) else {
        return (Some(Outcome::Unauthenticated), problem(StatusCode::UNAUTHORIZED, None));
    };
    let started = inner
        .start
        .start(
            scope,
            core_flow_runs::webhook::Delivery {
                flow,
                credential,
                webhook_id: &delivery.id,
                sent_at,
                received_at,
                input: body,
            },
        )
        .await;
    // D5: half the tolerance, so a sender that re-sends its first timestamp still lands in it.
    let later = tolerance / 2;
    match started {
        Ok(Started::Accepted(_)) => {
            tracing::info!(flow, "webhook delivery started a run");
            (Some(Outcome::Accepted), accepted())
        }
        Ok(Started::Replayed) => (Some(Outcome::Replayed), accepted()),
        Ok(Started::NotAWebhookFlow) => (Some(Outcome::Unauthenticated), problem(StatusCode::UNAUTHORIZED, None)),
        Ok(Started::Invalid(errors)) => (Some(Outcome::Invalid), problem(StatusCode::BAD_REQUEST, Some(&errors))),
        Ok(Started::RunAsInactive) => {
            tracing::warn!(flow, "a webhook flow's run-as user is inactive");
            (
                Some(Outcome::RunAsInactive),
                retry_after(problem(StatusCode::SERVICE_UNAVAILABLE, None), later),
            )
        }
        Ok(Started::QueueFull) => (
            Some(Outcome::QueueFull),
            retry_after(problem(StatusCode::SERVICE_UNAVAILABLE, None), later),
        ),
        Err(error) => {
            tracing::error!(%error, flow, "starting a webhook run failed");
            (None, problem(StatusCode::INTERNAL_SERVER_ERROR, None))
        }
    }
}
