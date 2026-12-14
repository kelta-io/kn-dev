//! The queue kind `core.oidc-discovery` (kn-dev spec p5/06 C4): one attempt is one fetch of the
//! provider's discovery document and, unless it is retried, one write of the result.
//!
//! 1. The fetch, with no transaction open: `GET <issuer>/.well-known/openid-configuration`
//!    through `kn-egress` with the `net.egress.*` policy, `Accept: application/json`, no redirect,
//!    `federation.discovery.timeout-ms`, `federation.discovery.max-bytes`; then the checks of
//!    [`super::discovery`] in order.
//! 2. A transient failure (`UNREACHABLE`, `TIMEOUT`, a `5xx`) before the last attempt is retried
//!    with the queue's backoff and writes nothing.
//! 3. Otherwise, in one `TenantTx`: the row, locked; a row that is gone or whose `issuer` is no
//!    longer the one fetched is a stale result, dropped (`outcome="stale"`). Else the result is
//!    written through the pipeline as the platform writer `OIDC_DISCOVERY`: on success the endpoints,
//!    the chosen method, the algorithms, `issParameterSupported`, `discoveredAt`, `discovered`
//!    and a null error; on a failure only `error` and the code, so the last good endpoints of the
//!    same issuer stay and a ready provider stays ready (C4). The job completes in the same
//!    transaction.

use std::time::Duration;

use axum::http::{HeaderName, HeaderValue};
use core_metadata::actor::PlatformWriter;
use core_metadata::pipeline::Request;
use core_metadata::store::{Record, Tx};
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_egress::Limits;
use kn_jobs::{GiveUp, Handler, Job, Outcome};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::discovery::{self, Discovered, Failure};
use super::{Federation, MAX_BYTES, OIDC_PROVIDERS, TIMEOUT_MS};

type BoxError = kn_service::BoxError;

/// The payload: the provider and the issuer as the write that queued the job stored it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Payload {
    /// The provider's id.
    pub provider: Uuid,
    /// Its `issuer` when the job was queued.
    pub issuer: String,
}

impl Payload {
    /// The job's payload, or `None` for another shape.
    pub fn of(job: &Job) -> Option<Self> {
        let provider = job
            .payload
            .get("providerId")
            .and_then(Value::as_str)
            .and_then(|id| Uuid::parse_str(id).ok())?;
        let issuer = job.payload.get("issuer").and_then(Value::as_str)?.to_owned();
        Some(Self { provider, issuer })
    }
}

/// The fetch and checks of one discovery: the result to write, or the failure.
pub async fn discover(
    egress: &kn_egress::Egress,
    policy: Option<&kn_egress::Policy>,
    issuer: &str,
    timeout: Duration,
    max_bytes: usize,
) -> Result<Discovered, Failure> {
    let Some(policy) = policy else {
        return Err(Failure::of("DESTINATION_BLOCKED"));
    };
    let Some(url) = discovery::document_url(issuer) else {
        return Err(Failure::of("UNEXPECTED_ANSWER"));
    };
    let request = kn_egress::Request::get(url).header(
        HeaderName::from_static("accept"),
        HeaderValue::from_static("application/json"),
    );
    let limits = Limits {
        connect: timeout,
        total: timeout,
        max_body: max_bytes,
    };
    let answer = egress
        .send(policy, request, limits)
        .await
        .map_err(|error| Failure::fetch(error.code()))?;
    let document = discovery::answer(answer.status, &answer.body)?;
    discovery::judge(issuer, &document)
}

/// What the result writes: see the module docs.
pub fn attributes(result: &Result<Discovered, Failure>, now: jiff::Timestamp) -> Record {
    match result {
        Ok(discovered) => {
            let mut attributes = discovered.attributes();
            attributes.insert("discoveredAt".to_owned(), json!(now.to_string()));
            attributes
        }
        Err(failure) => Map::from_iter([
            ("discoveryStatus".to_owned(), json!("error")),
            ("discoveryError".to_owned(), json!(failure.code)),
        ]),
    }
}

/// The metric's outcome of a written result.
pub fn outcome(result: &Result<Discovered, Failure>) -> &'static str {
    match result {
        Ok(_) => "discovered",
        Err(failure) => failure.code,
    }
}

/// Whether the provider row still has `issuer`, locked for the write; `None` when it is gone.
async fn current_issuer(tx: &mut TenantTx<'_>, provider: Uuid) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT issuer FROM oidc_provider WHERE tenant_id = $1 AND id = $2 FOR UPDATE")
        .bind(tx.tenant().as_uuid())
        .bind(provider)
        .fetch_optional(tx.conn())
        .await
}

/// The handler of `core.oidc-discovery`.
pub struct DiscoveryHandler {
    federation: Federation,
}

impl std::fmt::Debug for DiscoveryHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscoveryHandler").finish_non_exhaustive()
    }
}

impl DiscoveryHandler {
    /// The handler over `federation`'s egress client, database and pipeline.
    pub fn new(federation: Federation) -> Self {
        Self { federation }
    }

    /// Writes `result` for `payload` in one transaction of the job's tenant, unless it is stale,
    /// and completes the job there.
    pub async fn settle(
        &self,
        job: &Job,
        payload: &Payload,
        result: &Result<Discovered, Failure>,
    ) -> Result<(), BoxError> {
        let inner = &self.federation.inner;
        let records = &inner.records;
        let mut tx = records
            .db()
            .begin_tenant(&job.tenant, kn_db::NodeBinding::root("kn-core:federation/job"))
            .await?;
        let current = current_issuer(&mut tx, payload.provider).await?;
        if current.as_deref() != Some(payload.issuer.as_str()) {
            // The row is gone, or its issuer changed after the job was queued: that change
            // queued its own discovery.
            inner.metrics.count("stale");
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(());
        }
        let pipeline = records.engine().pipeline();
        let collection = pipeline
            .registry()
            .get(OIDC_PROVIDERS)
            .ok_or("oidc-providers is not in the registry")?
            .clone();
        let request = Request::platform(PlatformWriter::OIDC_DISCOVERY, None, None);
        let written = pipeline
            .update(
                &mut Tx::Tenant(&mut tx),
                &request,
                &collection,
                payload.provider,
                attributes(result, jiff::Timestamp::now()),
            )
            .await?;
        job.complete(&mut tx).await?;
        pipeline.emitter().outbox().commit(tx, written.pending).await?;
        inner.metrics.count(outcome(result));
        Ok(())
    }

    async fn attempt(&self, job: &Job) -> Result<Outcome, BoxError> {
        let inner = &self.federation.inner;
        let Some(payload) = Payload::of(job) else {
            tracing::warn!(job = %job.id, "oidc discovery: a job without a provider or issuer is dropped");
            let mut tx = inner
                .records
                .db()
                .begin_tenant(&job.tenant, kn_db::NodeBinding::root("kn-core:federation/job"))
                .await?;
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(Outcome::Done);
        };
        let view = inner.records.settings().platform();
        let timeout = Duration::from_millis(view.u64_or(TIMEOUT_MS, 5000).clamp(1000, 30_000));
        let max_bytes = usize::try_from(view.u64_or(MAX_BYTES, 262_144).clamp(4096, 1_048_576)).unwrap_or(262_144);
        let policy = crate::vault::credential_test::policy(&view);
        let result = discover(&inner.egress, policy.as_ref(), &payload.issuer, timeout, max_bytes).await;
        if let Err(failure) = &result
            && failure.retry
            && !job.is_last_attempt()
        {
            return Ok(Outcome::Retry(failure.code.to_owned()));
        }
        self.settle(job, &payload, &result).await?;
        Ok(Outcome::Done)
    }
}

impl Handler for DiscoveryHandler {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            match self.attempt(job).await {
                Ok(outcome) => outcome,
                Err(error) => {
                    tracing::warn!(job = %job.id, error = %error, "oidc discovery: an attempt failed inside core");
                    Outcome::Retry("INTERNAL_ERROR".to_owned())
                }
            }
        })
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        _tx: &'a mut TenantTx<'db>,
        why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        // The last attempt writes its own result; only an attempt cut short by the queue (its
        // run budget, or a lost lease) ends here. The row keeps what it had; a rediscovery asks
        // again.
        Box::pin(async move {
            tracing::warn!(job = %job.id, why = ?why, "oidc discovery: the queue gave up on a discovery");
            Ok(())
        })
    }
}
