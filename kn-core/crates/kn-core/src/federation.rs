//! OIDC federation, core's side (kn-dev spec p5/06): the discovery of a tenant's providers, the
//! route that asks for one again, and a provider's computed `redirectUri`. A security path
//! (`.github/security-paths.yaml`). The rules of `oidc-providers` are core-metadata's
//! [`core_metadata::oidc_providers`]; the client secret's capability is
//! [`crate::vault::oidc_client`].
//!
//! - **The enqueue** (effect hook `oidc-discovery-enqueue`): a create of a provider, or an update
//!   that changes its `issuer`, enqueues one `core.oidc-discovery` job in the write's own
//!   transaction (C4, D2), so the write never waits for the network and a config apply or a
//!   package load holds no row lock across an outbound call.
//! - **The job** ([`job`]): the fetch through `kn-egress`, the checks of [`discovery`] in order,
//!   and the result written as the platform writer `OIDC_DISCOVERY` only while the row's `issuer`
//!   is the one fetched.
//! - **The route** `POST /{slug}/api/oidc-provider-discoveries`: `202` with
//!   `meta.discoveryStatus` `pending`, `404` for a provider the caller cannot see, `403` without
//!   its update, `429 OIDC_DISCOVERY_TOO_SOON` within `federation.discovery.min-interval-seconds`
//!   of the last request (kept in `oidc_provider_state`).
//! - **Provisioning** ([`provision`], kn-dev spec p5/07): `POST
//!   /internal/tenants/{tenantId}/federated-users`, kn-identity's just-in-time create and reapply of
//!   a federated sign-in's user, behind `KN_INTERNAL_TOKEN`.
//! - **The extension** [`RedirectUri`]: `<issuer base>/<slug>/federation/callback/<name>`, the
//!   redirect URI the admin registers at the provider; null when core has no issuer base.

pub mod discovery;
pub mod impersonation;
pub mod job;
pub mod provision;

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::error::ApiError;
use core_api::{Context, Gate, Operation};
use core_authz::RecordGate;
use core_metadata::WriteError;
use core_metadata::hooks::{EffectHook, HookContext, HooksBuilder};
use core_metadata::store::{Record, Tx};
use core_query::Fresh;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_jobs::{JobPolicy, JobQueue, NewJob};
use kn_jsonapi::Source;
use kn_outbox::PendingReceipt;
use opentelemetry::KeyValue;
use opentelemetry::metrics::Counter;
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The config type.
pub const OIDC_PROVIDERS: &str = core_metadata::oidc_providers::COLLECTION;
/// The action route's resource type.
pub const OIDC_PROVIDER_DISCOVERIES: &str = "oidc-provider-discoveries";
/// The action route.
pub const PATH: &str = "/{slug}/api/oidc-provider-discoveries";
/// The queue kind of one discovery.
pub const DISCOVERY_KIND: &str = "core.oidc-discovery";
/// The effect hook's name in the binding snapshot.
pub const ENQUEUE: &str = "oidc-discovery-enqueue";
/// One fetch's deadline, connection included.
pub const TIMEOUT_MS: &str = "federation.discovery.timeout-ms";
/// The largest document read.
pub const MAX_BYTES: &str = "federation.discovery.max-bytes";
/// The rediscovery cooldown.
pub const MIN_INTERVAL: &str = "federation.discovery.min-interval-seconds";
/// `429`: a rediscovery too soon after the last.
pub const TOO_SOON: &str = "OIDC_DISCOVERY_TOO_SOON";

/// The job's policy: two retries of a transient failure (C4), the queue's doubling backoff, and
/// a run budget over the fetch's largest timeout.
pub fn policy() -> JobPolicy {
    JobPolicy {
        max_attempts: 3,
        backoff: Duration::from_secs(5),
        timeout: Duration::from_secs(60),
    }
}

/// The job of one discovery of `provider` at `issuer` (the row's value as written).
pub fn new_job(provider: Uuid, issuer: &str) -> NewJob {
    NewJob::new(DISCOVERY_KIND, json!({ "providerId": provider, "issuer": issuer })).with_policy(policy())
}

/// `kn.identity.oidc_discoveries{outcome}`: `discovered`, a failure code, or `stale`; no tenant
/// label.
#[derive(Clone, Debug)]
pub struct Metrics(Counter<u64>);

impl Metrics {
    /// The process's counter.
    pub fn global() -> Self {
        Self(
            opentelemetry::global::meter("kn-core")
                .u64_counter("kn.identity.oidc_discoveries")
                .with_description("OIDC discoveries of tenant providers by outcome (kn-dev spec p5/06 C4).")
                .build(),
        )
    }

    /// Counts one written or dropped discovery.
    pub fn count(&self, outcome: &'static str) {
        self.0.add(1, &[KeyValue::new("outcome", outcome)]);
    }
}

/// Binds the enqueue on `oidc-providers`, on `queue`.
pub fn bind(builder: HooksBuilder, queue: JobQueue) -> HooksBuilder {
    builder.effect(OIDC_PROVIDERS, ENQUEUE, Arc::new(Enqueue { queue }))
}

fn text<'r>(record: &'r Record, name: &str) -> Option<&'r str> {
    record.get(name).and_then(Value::as_str)
}

/// Whether a stored write asks for a discovery: a create, or an `issuer` other than before.
pub fn wants_discovery(previous: Option<&Record>, stored: &Record) -> bool {
    previous.is_none_or(|previous| text(previous, "issuer") != text(stored, "issuer"))
}

struct Enqueue {
    queue: JobQueue,
}

impl EffectHook for Enqueue {
    fn after_write<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            if !wants_discovery(previous, stored) {
                return Ok(Vec::new());
            }
            let (Some(id), Some(issuer)) = (
                text(stored, "id").and_then(|id| Uuid::parse_str(id).ok()),
                text(stored, "issuer"),
            ) else {
                return Err(WriteError::Internal("an oidc-providers row without id or issuer".into()));
            };
            let Tx::Tenant(t) = tx else {
                // Providers are a tenant's own rows, written in its TenantTx; a platform write
                // (none today) leaves the provider pending until a rediscovery.
                tracing::warn!(provider = %id, "oidc discovery: a provider written outside a tenant transaction was not queued");
                return Ok(Vec::new());
            };
            // Kn-dev spec p9/06 R6: discovery is root-only work, the platform's own.
            let system = kn_jobs::NodeContext::system(t.tenant(), "core.oidc-discovery");
            self.queue
                .enqueue(t, &system, new_job(id, issuer))
                .await
                .map_err(|e| WriteError::Internal(format!("enqueue oidc discovery: {e}")))?;
            Ok(Vec::new())
        }
        .boxed()
    }
}

/// The routes' and the job's state.
#[derive(Clone)]
pub struct Federation {
    inner: Arc<Inner>,
}

#[derive(Clone)]
struct Inner {
    records: core_api::RecordsState<RecordGate>,
    queue: JobQueue,
    egress: Arc<kn_egress::Egress>,
    metrics: Metrics,
    provisioning: Option<provision::Provisioning>,
}

impl std::fmt::Debug for Federation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Federation").finish_non_exhaustive()
    }
}

impl Federation {
    /// Over the record routes' state (its gate, database, engine and pipeline), the job queue and
    /// core's outbound client.
    pub fn new(records: core_api::RecordsState<RecordGate>, queue: JobQueue, egress: Arc<kn_egress::Egress>) -> Self {
        Self {
            inner: Arc::new(Inner {
                records,
                queue,
                egress,
                metrics: Metrics::global(),
                provisioning: None,
            }),
        }
    }

    /// The same state serving kn-dev spec p5/07's federated-users route.
    #[must_use]
    pub fn with_provisioning(mut self, provisioning: provision::Provisioning) -> Self {
        Arc::make_mut(&mut self.inner).provisioning = Some(provisioning);
        self
    }

    /// The federated-users route's state, when wired.
    pub(crate) fn provisioning(&self) -> Option<&provision::Provisioning> {
        self.inner.provisioning.as_ref()
    }

    /// The handler of [`DISCOVERY_KIND`].
    pub fn handler(&self) -> Arc<dyn kn_jobs::Handler> {
        Arc::new(job::DiscoveryHandler::new(self.clone()))
    }
}

/// Adds the action route.
pub fn add<S>(routes: kn_service::Routes<S>) -> kn_service::Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Federation: axum::extract::FromRef<S>,
{
    routes
        .post_api(PATH, &kn_jsonapi::Policy::NONE, rediscover)
        .post(provision::PATH, provision::route)
        .post(impersonation::PATH, impersonation::route)
}

/// `POST /{slug}/api/oidc-provider-discoveries`.
async fn rediscover(
    axum::extract::State(state): axum::extract::State<Federation>,
    request_id: kn_service::RequestId,
    head: core_settings::api::RequestHead,
    bytes: Bytes,
) -> Response {
    let records = &state.inner.records;
    let ctx = core_api::records::context(request_id, &head, records.settings());
    match request(&state, &ctx, &head, &bytes).await {
        Ok(response) => response,
        Err(error) => ctx.error(error),
    }
}

/// The relationship id of an `oidc-provider-discoveries` document's `provider`, checked.
pub fn parse(bytes: &[u8]) -> Result<Uuid, ApiError> {
    parse_with_prefixes(bytes, &core_model::Prefixes::default())
}

fn parse_with_prefixes(bytes: &[u8], prefixes: &core_model::Prefixes) -> Result<Uuid, ApiError> {
    let malformed = |pointer: &str| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD",
            format!("Malformed {OIDC_PROVIDER_DISCOVERIES} document"),
        )
        .with_source(Source::Pointer(pointer.to_owned()))
    };
    let document: Value = serde_json::from_slice(bytes).map_err(|_| malformed("/data"))?;
    let data = document
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| malformed("/data"))?;
    if data.get("type").and_then(Value::as_str) != Some(OIDC_PROVIDER_DISCOVERIES) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "TYPE_MISMATCH",
            format!("The resource type must be {OIDC_PROVIDER_DISCOVERIES}"),
        )
        .with_source(Source::Pointer("/data/type".to_owned())));
    }
    if data
        .get("attributes")
        .is_some_and(|a| a.as_object().is_none_or(|a| !a.is_empty()))
    {
        return Err(malformed("/data/attributes"));
    }
    let linkage = document
        .pointer("/data/relationships/provider/data")
        .ok_or_else(|| malformed("/data/relationships/provider"))?;
    if linkage.get("type").and_then(Value::as_str) != Some(OIDC_PROVIDERS) {
        return Err(malformed("/data/relationships/provider/data/type"));
    }
    linkage
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| {
            prefixes
                .stored(OIDC_PROVIDERS, id)
                .ok()
                .or_else(|| Uuid::try_parse(id).ok())
        })
        .ok_or_else(|| malformed("/data/relationships/provider/data/id"))
}

/// Records the request for `provider` unless one is younger than `min_interval` seconds:
/// `Err(seconds left)` then. The row lock of the upsert orders two concurrent requests.
async fn take_cooldown(
    tx: &mut kn_db::TenantTx<'_>,
    provider: Uuid,
    min_interval: u64,
) -> Result<Result<(), u32>, sqlx::Error> {
    let seconds = i64::try_from(min_interval).unwrap_or(i64::MAX);
    let taken: Option<i32> = sqlx::query_scalar(
        "INSERT INTO oidc_provider_state (tenant_id, provider_id, discovery_requested_at) \
         VALUES ($1, $2, clock_timestamp()) \
         ON CONFLICT (tenant_id, provider_id) DO UPDATE SET discovery_requested_at = clock_timestamp() \
         WHERE oidc_provider_state.discovery_requested_at IS NULL \
            OR oidc_provider_state.discovery_requested_at <= clock_timestamp() - make_interval(secs => $3) \
         RETURNING 1",
    )
    .bind(tx.tenant().as_uuid())
    .bind(provider)
    .bind(seconds as f64)
    .fetch_optional(tx.conn())
    .await?;
    if taken.is_some() {
        return Ok(Ok(()));
    }
    let left: Option<f64> = sqlx::query_scalar(
        "SELECT EXTRACT(EPOCH FROM (discovery_requested_at + make_interval(secs => $3) - clock_timestamp()))::float8 \
         FROM oidc_provider_state WHERE tenant_id = $1 AND provider_id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(provider)
    .bind(seconds as f64)
    .fetch_optional(tx.conn())
    .await?
    .flatten();
    let left = left.unwrap_or(1.0).ceil().clamp(1.0, f64::from(u32::MAX));
    // Clamped into u32's range above.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(Err(left as u32))
}

/// The route: see the module docs. The caller must see the provider (else `404`) and be admitted
/// to update it (spec p2/24: outside the edit scope `404`, without the write permission `403`).
async fn request(
    state: &Federation,
    ctx: &Context,
    head: &core_settings::api::RequestHead,
    bytes: &Bytes,
) -> Result<Response, ApiError> {
    let records = &state.inner.records;
    let gate = records.gate();
    let identity = gate.identify(head).await?;
    if gate.subject(&identity).is_none() {
        return Err(ApiError::no_credential());
    }
    let provider = parse_with_prefixes(bytes, records.engine().pipeline().registry().prefixes())?;
    let scope = gate.scope(&identity);
    let mut tx = records
        .db()
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:federation"))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    gate.lock_caller(&identity, &mut tx).await?;
    let caller = gate.caller(&identity, &mut tx).await?;
    let engine = records
        .engine()
        .with_user_authorization(gate.authorization(&identity, &caller));
    let resolved = engine.resolve(&mut tx, OIDC_PROVIDERS, Fresh::Registry).await?;
    let collection = resolved.collection.clone();
    let agent = head
        .headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok());
    let ip = gate.client_ip(&identity);
    let client = (ip.is_some() || agent.is_some()).then(|| kn_audit::Client::new(ip, agent));
    let read = gate.access(&caller, &mut tx, &collection, Operation::Read).await?;
    let id = records.wire_id(OIDC_PROVIDERS, provider);
    engine.get(&mut tx, &collection, &id, &read).await?;
    let stored = core_api::records::admit_update(
        gate,
        &engine,
        &mut tx,
        &caller,
        &collection,
        &id,
        Some(ctx.request_id.as_str()),
        client.as_ref(),
    )
    .await?;
    let issuer = text(&stored, "issuer")
        .ok_or_else(|| ApiError::internal(&"an oidc-providers row without issuer"))?
        .to_owned();
    let min_interval = records.settings().platform().u64_or(MIN_INTERVAL, 10).min(3600);
    if let Err(seconds) = take_cooldown(&mut tx, provider, min_interval)
        .await
        .map_err(|e| ApiError::from(WriteError::Database(e)))?
    {
        return Err(WriteError::Limited {
            code: TOO_SOON,
            detail: "This provider was discovered moments ago; retry later".to_owned(),
            retry_after_secs: seconds,
        }
        .into());
    }
    let system = kn_jobs::NodeContext::system(tx.tenant(), "core.oidc-discovery");
    state
        .inner
        .queue
        .enqueue(&mut tx, &system, new_job(provider, &issuer))
        .await
        .map_err(|e| ApiError::internal(&e))?;
    tx.commit().await.map_err(|e| ApiError::internal(&e))?;
    state.inner.queue.wake();
    let mut response = ctx.document(
        StatusCode::ACCEPTED,
        &json!({ "data": Value::Null, "meta": { "discoveryStatus": "pending" } }),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

/// The computed `redirectUri` of `oidc-providers` (C1): kn-identity's callback for the provider,
/// `<issuer base>/<slug>/federation/callback/<name>`.
pub struct RedirectUri {
    issuer_base: Option<String>,
    tenants: core_tenancy::TenantRegistry,
}

impl std::fmt::Debug for RedirectUri {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedirectUri").finish_non_exhaustive()
    }
}

impl RedirectUri {
    /// Over the issuer base (`KELTA_AUTH_ISSUER_URI`, no trailing slash; `None` when unset) and
    /// the tenants' slugs.
    pub fn new(issuer_base: Option<String>, tenants: core_tenancy::TenantRegistry) -> Self {
        Self { issuer_base, tenants }
    }
}

/// The back-channel logout URI of provider `name` (kn-dev spec p10/14 R18):
/// `<issuer base>/<slug>/federation/backchannel-logout/<name>`.
pub fn backchannel_logout_uri(issuer_base: &str, slug: &str, name: &str) -> String {
    format!(
        "{}/{slug}/federation/backchannel-logout/{name}",
        issuer_base.trim_end_matches('/')
    )
}

/// The redirect URI of provider `name` of the tenant slugged `slug` under `issuer_base`.
pub fn redirect_uri(issuer_base: &str, slug: &str, name: &str) -> String {
    format!(
        "{}/{slug}/federation/callback/{name}",
        issuer_base.trim_end_matches('/')
    )
}

impl core_api::extension::RecordExtension for RedirectUri {
    fn input_only(&self) -> &'static [&'static str] {
        &[]
    }

    fn computed<'a>(
        &'a self,
        tx: &'a mut kn_db::TenantTx<'_>,
        ids: &'a [Uuid],
    ) -> BoxFuture<'a, Result<core_api::extension::Computed, ApiError>> {
        Box::pin(async move {
            let mut computed: core_api::extension::Computed = ids
                .iter()
                .map(|id| {
                    (
                        *id,
                        Map::from_iter([
                            ("redirectUri".to_owned(), Value::Null),
                            ("backchannelLogoutUri".to_owned(), Value::Null),
                        ]),
                    )
                })
                .collect();
            let slug = self.tenants.get(tx.tenant()).map(|tenant| tenant.slug.clone());
            let (Some(base), Some(slug)) = (self.issuer_base.as_deref(), slug) else {
                return Ok(computed);
            };
            let rows: Vec<(Uuid, String)> =
                sqlx::query_as("SELECT id, name FROM oidc_provider WHERE tenant_id = $1 AND id = ANY($2)")
                    .bind(tx.tenant().as_uuid())
                    .bind(ids)
                    .fetch_all(tx.conn())
                    .await
                    .map_err(|e| ApiError::internal(&e))?;
            for (id, name) in rows {
                if let Some(attributes) = computed.get_mut(&id) {
                    attributes.insert("redirectUri".to_owned(), json!(redirect_uri(base, &slug, &name)));
                    attributes.insert(
                        "backchannelLogoutUri".to_owned(),
                        json!(backchannel_logout_uri(base, &slug, &name)),
                    );
                }
            }
            Ok(computed)
        })
    }
}

#[cfg(test)]
mod tests;
