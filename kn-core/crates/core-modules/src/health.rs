//! An install's health (kn-dev spec p4/04 C28–C32): one breaker state per install, in the
//! database, so every replica reads the same state with the install at its next call.
//!
//! No row means closed. A counted failure ([`Count::Failure`], C29) increments the row; at
//! `modules.breaker.failure-threshold` the breaker opens and one queue job ([`PROBE_KIND`])
//! probes `GET {baseUrl}/health` at `retry_at`. While it is open, admission refuses every call,
//! so live traffic never probes and there is no half-open race. A healthy probe deletes the row;
//! a failed one doubles the wait up to `modules.breaker.max-open-seconds` and enqueues the next.
//! A success on a healthy install writes nothing.
//!
//! The probe is a queue kind, not a `job-types` row: a job type would be schedulable by a tenant
//! and would write a job run for every probe.

use std::time::{Duration, Instant};

use core_metadata::actor::{Actor, PlatformWriter};
use core_tenancy::registry::TenantRegistry;
use futures::future::BoxFuture;
use http::Method;
use kn_audit::details::{TenantModuleDegraded, TenantModuleRecovered};
use kn_db::{TenantScope, TenantTx};
use kn_egress::EgressError;
use kn_jobs::{GiveUp, Handler, Job, JobQueue, NewJob, Outcome};
use kn_outbox::PendingReceipt;
use kn_settings::View;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::api::ModulesState;
use crate::call::{self, CallClient, CallError, CallKind, ModuleRequest};
use crate::installs::store::{self, Install};

/// The queue kind of a health probe: payload `{install, probe}`.
pub const PROBE_KIND: &str = "modules.health-probe";

/// The health path below a module's base URL.
pub const PATH: &str = "/health";

/// The most bytes of a health answer the platform reads.
pub const MAX_ANSWER_BYTES: usize = 4096;

/// `modules.calls.connect-timeout-ms`.
pub const CONNECT_TIMEOUT_MS: &str = "modules.calls.connect-timeout-ms";
/// `modules.health.timeout-ms`.
pub const HEALTH_TIMEOUT_MS: &str = "modules.health.timeout-ms";
/// `modules.health.checks-per-minute`.
pub const CHECKS_PER_MINUTE: &str = "modules.health.checks-per-minute";
/// `modules.breaker.failure-threshold`.
pub const FAILURE_THRESHOLD: &str = "modules.breaker.failure-threshold";
/// `modules.breaker.open-seconds`.
pub const OPEN_SECONDS: &str = "modules.breaker.open-seconds";
/// `modules.breaker.max-open-seconds`.
pub const MAX_OPEN_SECONDS: &str = "modules.breaker.max-open-seconds";

/// A probe's code for a status other than `200`.
pub const MODULE_STATUS: &str = "MODULE_STATUS";
/// A probe's code for a `200` whose body is not `{"status": "ok"}`.
pub const MODULE_ANSWER_INVALID: &str = "MODULE_ANSWER_INVALID";

/// The breaker's policy (C33), each value within its range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Breaker {
    /// The consecutive counted failures that open it.
    pub threshold: u32,
    /// The first wait before a probe.
    pub open: Duration,
    /// The longest wait between probes, at least `open`.
    pub max_open: Duration,
    /// A call's connection deadline.
    pub connect: Duration,
    /// A health check's deadline.
    pub timeout: Duration,
    /// Health checks on demand per install and minute.
    pub checks_per_minute: u64,
}

impl Breaker {
    /// The policy from the platform's settings.
    pub fn read(platform: &View) -> Self {
        let open = platform.u64_or(OPEN_SECONDS, 30).clamp(5, 3600);
        let max_open = platform.u64_or(MAX_OPEN_SECONDS, 300).clamp(30, 86_400).max(open);
        Self {
            threshold: u32::try_from(platform.u64_or(FAILURE_THRESHOLD, 5).clamp(1, 100)).unwrap_or(5),
            open: Duration::from_secs(open),
            max_open: Duration::from_secs(max_open),
            connect: Duration::from_millis(platform.u64_or(CONNECT_TIMEOUT_MS, 2000).clamp(500, 10_000)),
            timeout: Duration::from_millis(platform.u64_or(HEALTH_TIMEOUT_MS, 2000).clamp(500, 10_000)),
            checks_per_minute: platform.u64_or(CHECKS_PER_MINUTE, 12).clamp(1, 600),
        }
    }
}

/// One `tenant_module_health` row.
#[derive(Clone, Debug, PartialEq, sqlx::FromRow)]
pub struct Health {
    /// `closed` or `open`.
    pub state: String,
    /// The counted failures in a row.
    pub consecutive_failures: i32,
    /// When it opened, in microseconds since the epoch.
    pub opened_at: Option<i64>,
    /// The next probe, in microseconds since the epoch.
    pub retry_at: Option<i64>,
    /// The current wait between probes.
    pub open_seconds: Option<i32>,
    /// The id the next probe's job carries: a job with another id is stale.
    pub probe_id: Option<Uuid>,
    /// `{code, at}`.
    pub last_failure: Option<Value>,
}

impl Health {
    /// Whether the breaker is open: admission refuses every call.
    pub fn is_open(&self) -> bool {
        self.state == "open"
    }

    /// The next probe, for a refusal.
    pub fn retry_at(&self) -> Option<jiff::Timestamp> {
        self.retry_at.and_then(micros)
    }
}

fn micros(value: i64) -> Option<jiff::Timestamp> {
    jiff::Timestamp::from_microsecond(value).ok()
}

/// The `health` attribute of an install (C31): `degraded` is an open breaker.
pub fn attribute(health: Option<&Health>) -> Value {
    match health {
        None => json!({
            "state": "ok", "consecutiveFailures": 0, "lastFailure": Value::Null, "since": Value::Null,
            "retryAt": Value::Null,
        }),
        Some(row) => json!({
            "state": if row.is_open() { "degraded" } else { "ok" },
            "consecutiveFailures": row.consecutive_failures,
            "lastFailure": row.last_failure.clone().unwrap_or(Value::Null),
            "since": row.opened_at.and_then(micros).map(|at| at.to_string()),
            "retryAt": row.retry_at.and_then(micros).map(|at| at.to_string()),
        }),
    }
}

const READ: &str = "SELECT state, consecutive_failures, (EXTRACT(EPOCH FROM opened_at) * 1000000)::bigint AS opened_at, \
     (EXTRACT(EPOCH FROM retry_at) * 1000000)::bigint AS retry_at, open_seconds, probe_id, last_failure \
     FROM tenant_module_health WHERE tenant_id = $1 AND tenant_module_id = $2";
const READ_MANY: &str = "SELECT tenant_module_id, state, consecutive_failures, (EXTRACT(EPOCH FROM opened_at) * 1000000)::bigint AS opened_at, \
     (EXTRACT(EPOCH FROM retry_at) * 1000000)::bigint AS retry_at, open_seconds, probe_id, last_failure \
     FROM tenant_module_health WHERE tenant_id = $1 AND tenant_module_id = ANY($2)";
const FAILURE: &str = "INSERT INTO tenant_module_health (tenant_id, tenant_module_id, consecutive_failures, last_failure) \
     VALUES ($1, $2, 1, jsonb_build_object('code', $3::text, 'at', to_char(now() AT TIME ZONE 'UTC', \
     'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'))) \
     ON CONFLICT (tenant_id, tenant_module_id) DO UPDATE SET \
     consecutive_failures = tenant_module_health.consecutive_failures + 1, \
     last_failure = EXCLUDED.last_failure, updated_at = now() \
     RETURNING state, consecutive_failures";
const OPEN: &str = "UPDATE tenant_module_health SET state = 'open', opened_at = now(), \
     retry_at = now() + make_interval(secs => $3), open_seconds = $3, probe_id = $4, updated_at = now() \
     WHERE tenant_id = $1 AND tenant_module_id = $2 AND state = 'closed'";
const SUCCESS: &str =
    "DELETE FROM tenant_module_health WHERE tenant_id = $1 AND tenant_module_id = $2 AND state = 'closed'";
const CLOSE: &str = "DELETE FROM tenant_module_health WHERE tenant_id = $1 AND tenant_module_id = $2 \
     AND ($3::uuid IS NULL OR probe_id = $3) RETURNING state";
const BACKOFF: &str = "UPDATE tenant_module_health SET open_seconds = LEAST(open_seconds * 2, $5), \
     retry_at = now() + make_interval(secs => LEAST(open_seconds * 2, $5)), probe_id = $4, \
     consecutive_failures = consecutive_failures + 1, \
     last_failure = jsonb_build_object('code', $6::text, 'at', to_char(now() AT TIME ZONE 'UTC', \
     'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')), updated_at = now() \
     WHERE tenant_id = $1 AND tenant_module_id = $2 AND state = 'open' AND probe_id = $3 \
     RETURNING open_seconds";
const CLEAR: &str = "DELETE FROM tenant_module_health WHERE tenant_id = $1 AND tenant_module_id = $2";

/// The install's health row; `None` is a closed breaker with no failure.
///
/// # Errors
/// The query's.
pub async fn read(tx: &mut TenantTx<'_>, install: Uuid) -> Result<Option<Health>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query_as(READ)
        .bind(tenant)
        .bind(install)
        .fetch_optional(tx.conn())
        .await
}

/// The health rows of `installs`, by install id.
///
/// # Errors
/// The query's.
pub async fn read_many(
    tx: &mut TenantTx<'_>,
    installs: &[Uuid],
) -> Result<std::collections::BTreeMap<Uuid, Health>, sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct Row {
        tenant_module_id: Uuid,
        #[sqlx(flatten)]
        health: Health,
    }
    let tenant = tx.tenant().as_uuid();
    let rows: Vec<Row> = sqlx::query_as(READ_MANY)
        .bind(tenant)
        .bind(installs)
        .fetch_all(tx.conn())
        .await?;
    Ok(rows.into_iter().map(|row| (row.tenant_module_id, row.health)).collect())
}

/// Deletes the install's health row (disable, uninstall, an upgrade's apply: a new version starts
/// closed, C30). A probe job still queued finds no row and does nothing.
///
/// # Errors
/// The query's.
pub async fn clear(tx: &mut TenantTx<'_>, install: Uuid) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(CLEAR)
        .bind(tenant)
        .bind(install)
        .execute(tx.conn())
        .await
        .map(|_| ())
}

/// What a recorded outcome did to the breaker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Nothing an admin would see.
    None,
    /// It opened: probe `probe` after `delay`, at `failures` consecutive failures.
    Opened {
        /// The first probe's id.
        probe: Uuid,
        /// Its wait.
        delay: Duration,
        /// The failures that opened it.
        failures: u32,
    },
    /// It closed.
    Recovered,
    /// It stays open: probe `probe` after `delay`.
    Backoff {
        /// The next probe's id.
        probe: Uuid,
        /// Its wait.
        delay: Duration,
    },
}

/// Records one counted failure (C28): one `INSERT … ON CONFLICT`; at the threshold a closed
/// breaker opens.
///
/// # Errors
/// The query's.
pub async fn failure(
    tx: &mut TenantTx<'_>,
    install: Uuid,
    code: &str,
    policy: &Breaker,
) -> Result<Change, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let (state, failures): (String, i32) = sqlx::query_as(FAILURE)
        .bind(tenant)
        .bind(install)
        .bind(code)
        .fetch_one(tx.conn())
        .await?;
    let failures = u32::try_from(failures).unwrap_or(u32::MAX);
    if state != "closed" || failures < policy.threshold {
        return Ok(Change::None);
    }
    let probe = Uuid::now_v7();
    let seconds = i32::try_from(policy.open.as_secs()).unwrap_or(i32::MAX);
    let opened = sqlx::query(OPEN)
        .bind(tenant)
        .bind(install)
        .bind(seconds)
        .bind(probe)
        .execute(tx.conn())
        .await?
        .rows_affected();
    Ok(if opened == 1 {
        Change::Opened {
            probe,
            delay: policy.open,
            failures,
        }
    } else {
        Change::None
    })
}

/// Resets a closed breaker's failures. Call it only when the row the call read showed failures:
/// a success on a healthy install writes nothing (C28).
///
/// # Errors
/// The query's.
pub async fn success(tx: &mut TenantTx<'_>, install: Uuid) -> Result<(), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query(SUCCESS)
        .bind(tenant)
        .bind(install)
        .execute(tx.conn())
        .await
        .map(|_| ())
}

/// A healthy probe: deletes the row. With `probe`, only that probe's row (a stale job closes
/// nothing).
///
/// # Errors
/// The query's.
pub async fn close(tx: &mut TenantTx<'_>, install: Uuid, probe: Option<Uuid>) -> Result<Change, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let state: Option<(String,)> = sqlx::query_as(CLOSE)
        .bind(tenant)
        .bind(install)
        .bind(probe)
        .fetch_optional(tx.conn())
        .await?;
    Ok(match state {
        Some((state,)) if state == "open" => Change::Recovered,
        _ => Change::None,
    })
}

/// A failed probe of an open breaker (C30): doubles the wait up to the maximum and names the next
/// probe. `None` when `probe` is stale.
///
/// # Errors
/// The query's.
pub async fn backoff(
    tx: &mut TenantTx<'_>,
    install: Uuid,
    probe: Uuid,
    code: &str,
    policy: &Breaker,
) -> Result<Change, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let next = Uuid::now_v7();
    let max = i32::try_from(policy.max_open.as_secs()).unwrap_or(i32::MAX);
    let waited: Option<(i32,)> = sqlx::query_as(BACKOFF)
        .bind(tenant)
        .bind(install)
        .bind(probe)
        .bind(next)
        .bind(max)
        .bind(code)
        .fetch_optional(tx.conn())
        .await?;
    Ok(match waited {
        Some((seconds,)) => Change::Backoff {
            probe: next,
            delay: Duration::from_secs(u64::try_from(seconds).unwrap_or(0)),
        },
        None => Change::None,
    })
}

/// What a call's outcome is to the breaker (C29).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Count {
    /// The module answered: a closed breaker's failures reset.
    Success,
    /// The call got no usable answer: a connection or TLS failure, the deadline, or a `5xx`.
    Failure(&'static str),
    /// Neither: a `4xx`, a blocked destination (the operator's policy), a call that was never
    /// sent.
    Neutral,
}

/// How a call's outcome counts (C29). A `4xx` and a blocked destination never count: one flow
/// sending bad input must not open the breaker for the whole tenant.
pub fn count(sent: &Result<kn_egress::Response, CallError>) -> Count {
    match sent {
        Ok(answer) if answer.status.is_server_error() => Count::Failure(MODULE_STATUS),
        Ok(answer) if answer.status.is_client_error() => Count::Neutral,
        Ok(_) => Count::Success,
        Err(CallError::Egress(error @ (EgressError::Unreachable | EgressError::Timeout | EgressError::Tls))) => {
            Count::Failure(error.code())
        }
        Err(_) => Count::Neutral,
    }
}

/// One health check's result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Probe {
    /// `200` with `{"status": "ok"}`.
    pub healthy: bool,
    /// The status the module answered, if it answered.
    pub status: Option<u16>,
    /// The failure's code; `None` when healthy.
    pub code: Option<&'static str>,
    /// How long the call took.
    pub duration: Duration,
}

/// Judges a health answer (C30): healthy is `200` with `status` exactly `ok`; `"degraded"` is not.
pub fn judge(sent: &Result<kn_egress::Response, CallError>, duration: Duration) -> Probe {
    let (healthy, status, code) = match sent {
        Ok(answer) if answer.status.as_u16() == 200 => {
            let ok = serde_json::from_slice::<Value>(&answer.body)
                .ok()
                .is_some_and(|body| body.get("status").and_then(Value::as_str) == Some("ok"));
            (ok, Some(200), (!ok).then_some(MODULE_ANSWER_INVALID))
        }
        Ok(answer) => (false, Some(answer.status.as_u16()), Some(MODULE_STATUS)),
        Err(error) => (false, None, Some(error.code())),
    };
    Probe {
        healthy,
        status,
        code,
        duration,
    }
}

/// The install a health write is about.
#[derive(Clone, Copy, Debug)]
pub struct Subject<'a> {
    /// The install.
    pub id: Uuid,
    /// Its module.
    pub module_id: &'a str,
    /// Its version.
    pub version: &'a str,
}

impl<'a> Subject<'a> {
    /// The subject of `install`.
    pub fn of(install: &'a Install) -> Self {
        Self {
            id: install.id,
            module_id: &install.module_id,
            version: &install.version,
        }
    }
}

/// Why a health write failed inside core.
#[derive(Debug, thiserror::Error)]
pub enum HealthError {
    /// The database.
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    /// Anything else.
    #[error("{0}")]
    Other(String),
}

fn other(error: impl std::fmt::Display) -> HealthError {
    HealthError::Other(error.to_string())
}

/// Records call outcomes and probes installs: the breaker's one writer.
#[derive(Clone)]
pub struct Monitor {
    state: ModulesState,
}

impl std::fmt::Debug for Monitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Monitor").finish_non_exhaustive()
    }
}

impl Monitor {
    /// The monitor on `state`: its install parts give the queue, its invocation parts the call
    /// client and the tenants. Without a call client every probe fails
    /// `MODULE_SIGNING_UNAVAILABLE`.
    pub fn new(state: ModulesState) -> Self {
        Self { state }
    }

    fn calls(&self) -> Option<&CallClient> {
        self.state.invocation.as_deref().and_then(|parts| parts.calls.as_ref())
    }

    fn tenants(&self) -> Option<&TenantRegistry> {
        self.state.invocation.as_deref().map(|parts| &parts.tenants)
    }

    /// The breaker's policy now.
    pub fn policy(&self) -> Breaker {
        Breaker::read(&self.state.settings().platform())
    }

    fn queue(&self) -> Result<&JobQueue, HealthError> {
        self.state
            .installs
            .as_deref()
            .map(|parts| &parts.queue)
            .ok_or_else(|| other("the module health monitor needs the install parts"))
    }

    async fn audit<T: serde::Serialize>(
        &self,
        tx: &mut TenantTx<'_>,
        subject: Subject<'_>,
        name: &str,
        details: &T,
    ) -> Result<PendingReceipt, HealthError> {
        let queue = self
            .state
            .emitter
            .audit()
            .ok_or_else(|| other("the module health monitor needs the audit queue"))?;
        let actor = Actor::Platform(PlatformWriter::MODULE_HOST);
        let event = core_metadata::audit::builder(name, &actor, None, None)
            .target(Some(kn_audit::Target::new(
                "tenant-module",
                subject.id.to_string(),
                Some(format!("{}@{}", subject.module_id, subject.version)),
            )))
            .details(details)
            .build()
            .map_err(other)?;
        core_metadata::audit::record(queue, &mut core_metadata::store::Tx::Tenant(tx), event)
            .await
            .map_err(other)
    }

    /// What `change` adds to the transaction: the probe job and the audit event (C30, C31).
    async fn follow(
        &self,
        tx: &mut TenantTx<'_>,
        subject: Subject<'_>,
        change: Change,
        code: &str,
    ) -> Result<Vec<PendingReceipt>, HealthError> {
        let mut pending = Vec::new();
        match change {
            Change::None => {}
            Change::Opened { probe, delay, failures } => {
                self.enqueue(tx, subject.id, probe, delay).await?;
                crate::metrics::breaker("opened");
                let details = TenantModuleDegraded {
                    module_id: subject.module_id.to_owned(),
                    version: subject.version.to_owned(),
                    code: code.to_owned(),
                    consecutive_failures: u64::from(failures),
                };
                pending.push(self.audit(tx, subject, "tenant-module.degraded", &details).await?);
            }
            Change::Backoff { probe, delay } => self.enqueue(tx, subject.id, probe, delay).await?,
            Change::Recovered => {
                crate::metrics::breaker("closed");
                let details = TenantModuleRecovered {
                    module_id: subject.module_id.to_owned(),
                    version: subject.version.to_owned(),
                };
                pending.push(self.audit(tx, subject, "tenant-module.recovered", &details).await?);
            }
        }
        Ok(pending)
    }

    async fn enqueue(
        &self,
        tx: &mut TenantTx<'_>,
        install: Uuid,
        probe: Uuid,
        delay: Duration,
    ) -> Result<(), HealthError> {
        let job = NewJob::new(PROBE_KIND, json!({"install": install, "probe": probe})).after(delay);
        // Kn-dev spec p9/06 R6: a probe is the platform's own work, at the root.
        let system = kn_jobs::NodeContext::system(tx.tenant(), "core.modules.health");
        self.queue()?.enqueue(tx, &system, job).await.map_err(other)?;
        Ok(())
    }

    async fn commit(&self, tx: TenantTx<'_>, pending: Vec<PendingReceipt>, wake: bool) -> Result<(), HealthError> {
        self.state.emitter.outbox().commit(tx, pending).await.map_err(other)?;
        if wake {
            self.queue()?.wake();
        }
        Ok(())
    }

    /// Records an admitted call's outcome (C28, C29). `had_failures` is whether the health row
    /// the call read showed failures: a success on a healthy install writes nothing.
    ///
    /// # Errors
    /// The write's failure; the caller logs it and carries on, because the call's own outcome
    /// stands.
    pub async fn record(
        &self,
        scope: &TenantScope,
        subject: Subject<'_>,
        had_failures: bool,
        count: Count,
    ) -> Result<(), HealthError> {
        match count {
            Count::Neutral => Ok(()),
            Count::Success if !had_failures => Ok(()),
            Count::Success => {
                let mut tx = self
                    .state
                    .db()
                    .begin_tenant(scope, kn_db::NodeBinding::root("core-modules:health"))
                    .await
                    .map_err(other)?;
                success(&mut tx, subject.id).await?;
                tx.commit().await.map_err(other)
            }
            Count::Failure(code) => {
                let mut tx = self
                    .state
                    .db()
                    .begin_tenant(scope, kn_db::NodeBinding::root("core-modules:health"))
                    .await
                    .map_err(other)?;
                // The install may be gone or disabled since the call: its row then has no parent.
                if store::get(&mut tx, subject.id, false).await?.is_none() {
                    return Ok(());
                }
                let change = failure(&mut tx, subject.id, code, &self.policy()).await?;
                let pending = self.follow(&mut tx, subject, change, code).await?;
                self.commit(tx, pending, matches!(change, Change::Opened { .. })).await
            }
        }
    }

    /// One `GET {baseUrl}/health` (C30), with no transaction open: signed, no token, no body.
    pub async fn probe(&self, scope: &TenantScope, install: &Install) -> Probe {
        let started = Instant::now();
        let policy = self.policy();
        let slug = self
            .tenants()
            .and_then(|tenants| tenants.get(scope.id()))
            .map(|tenant| tenant.slug.clone());
        let sent = match (self.calls(), install.base_url.as_deref(), slug) {
            (Some(calls), Some(base_url), Some(slug)) => {
                let target = call::Install {
                    id: install.id,
                    principal: install.principal_id,
                    tenant_id: scope.id().as_uuid(),
                    tenant_slug: &slug,
                    base_url,
                };
                let request = ModuleRequest {
                    kind: CallKind::Health,
                    method: Method::GET,
                    path: PATH,
                    query: None,
                    body: None,
                    idempotency_key: None,
                    caller: None,
                    traceparent: None,
                };
                let limits = kn_egress::Limits {
                    connect: policy.connect.min(policy.timeout),
                    total: policy.timeout,
                    max_body: MAX_ANSWER_BYTES,
                };
                tokio::time::timeout(
                    policy.timeout + Duration::from_secs(1),
                    calls.send(&target, request, limits),
                )
                .await
                .unwrap_or(Err(CallError::Egress(EgressError::Timeout)))
            }
            (None, _, _) => Err(CallError::Signing),
            _ => Err(CallError::Invalid),
        };
        let probe = judge(&sent, started.elapsed());
        crate::metrics::call("health", if probe.healthy { "ok" } else { "failed" }, probe.duration);
        probe
    }

    /// Settles a probe (C30, C32) and answers the install's health after it. A scheduled probe
    /// names its `probe` id and touches only that breaker; a check on demand (`None`) counts as
    /// any probe: healthy closes or resets, a failure counts against the breaker.
    ///
    /// # Errors
    /// The write's failure.
    pub async fn settle(
        &self,
        tx: &mut TenantTx<'_>,
        subject: Subject<'_>,
        probe: Option<Uuid>,
        result: &Probe,
    ) -> Result<(Vec<PendingReceipt>, bool), HealthError> {
        let code = result.code.unwrap_or_default();
        let policy = self.policy();
        let change = match (result.healthy, probe) {
            (true, probe) => close(tx, subject.id, probe).await?,
            (false, Some(probe)) => backoff(tx, subject.id, probe, code, &policy).await?,
            (false, None) => match read(tx, subject.id).await? {
                // An open breaker's own probe keeps its schedule: a check on demand only records.
                Some(row) if row.is_open() => Change::None,
                _ => failure(tx, subject.id, code, &policy).await?,
            },
        };
        let wake = matches!(change, Change::Opened { .. } | Change::Backoff { .. });
        Ok((self.follow(tx, subject, change, code).await?, wake))
    }

    async fn attempt(&self, job: &Job, install: Uuid, probe: Uuid) -> Result<Outcome, HealthError> {
        let mut tx = self
            .state
            .db()
            .begin_tenant(&job.tenant, kn_db::NodeBinding::root("core-modules:health"))
            .await
            .map_err(other)?;
        let row = read(&mut tx, install).await?;
        let found = store::get(&mut tx, install, false).await?;
        tx.commit().await.map_err(other)?;
        let (Some(row), Some(found)) = (row, found) else {
            return Ok(Outcome::Done);
        };
        if row.probe_id != Some(probe) {
            return Ok(Outcome::Done);
        }
        let result = self.probe(&job.tenant, &found).await;
        let mut tx = self
            .state
            .db()
            .begin_tenant(&job.tenant, kn_db::NodeBinding::root("core-modules:health"))
            .await
            .map_err(other)?;
        let (pending, wake) = self.settle(&mut tx, Subject::of(&found), Some(probe), &result).await?;
        job.complete(&mut tx).await.map_err(other)?;
        self.commit(tx, pending, wake).await?;
        Ok(Outcome::Done)
    }
}

fn payload(job: &Job) -> Option<(Uuid, Uuid)> {
    let id = |name: &str| {
        job.payload
            .get(name)
            .and_then(Value::as_str)
            .and_then(|id| Uuid::try_parse(id).ok())
    };
    Some((id("install")?, id("probe")?))
}

/// The job handler of [`PROBE_KIND`].
#[derive(Clone, Debug)]
pub struct ProbeHandler(pub Monitor);

impl Handler for ProbeHandler {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            let Some((install, probe)) = payload(job) else {
                return Outcome::Done;
            };
            match self.0.attempt(job, install, probe).await {
                Ok(outcome) => outcome,
                Err(error) => {
                    tracing::warn!(job = %job.id, error = %error, "a module health probe failed inside core");
                    Outcome::Retry(error.to_string())
                }
            }
        })
    }

    /// The queue gave up on a probe (a timeout, a lost lease): the breaker would stay open with no
    /// probe, so the give-up schedules the next one as a failed probe does.
    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        tx: &'a mut TenantTx<'db>,
        _why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        Box::pin(async move {
            let Some((install, probe)) = payload(job) else {
                return Ok(());
            };
            let policy = self.0.policy();
            match backoff(tx, install, probe, "PROBE_ABANDONED", &policy).await {
                Ok(Change::Backoff { probe, delay }) => {
                    if let Err(error) = self.0.enqueue(tx, install, probe, delay).await {
                        tracing::error!(job = %job.id, error = %error, "the next module health probe was not enqueued");
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::error!(job = %job.id, error = %error, "a module health probe could not back off");
                }
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use http::{HeaderMap, StatusCode};

    use super::*;

    fn answer(status: u16, body: &str) -> Result<kn_egress::Response, CallError> {
        Ok(kn_egress::Response {
            status: StatusCode::from_u16(status).unwrap(),
            headers: HeaderMap::new(),
            body: body.as_bytes().to_vec().into(),
        })
    }

    /// Spec p4/04 C29.
    #[test]
    fn what_counts() {
        assert_eq!(count(&answer(200, "{}")), Count::Success);
        assert_eq!(count(&answer(202, "")), Count::Success);
        for status in [400, 401, 404, 409, 422, 429] {
            assert_eq!(count(&answer(status, "")), Count::Neutral, "{status}");
        }
        for status in [500, 502, 503, 504] {
            assert_eq!(count(&answer(status, "")), Count::Failure(MODULE_STATUS), "{status}");
        }
        assert_eq!(
            count(&Err(CallError::Egress(EgressError::Unreachable))),
            Count::Failure("UNREACHABLE")
        );
        assert_eq!(
            count(&Err(CallError::Egress(EgressError::Timeout))),
            Count::Failure("TIMEOUT")
        );
        assert_eq!(
            count(&Err(CallError::Egress(EgressError::Tls))),
            Count::Failure("TLS_FAILED")
        );
        // The call was never sent, or the operator's policy refused it: not the module's health.
        for error in [CallError::Signing, CallError::Token, CallError::Invalid] {
            assert_eq!(count(&Err(error)), Count::Neutral, "{error:?}");
        }
        assert_eq!(count(&Err(CallError::Egress(EgressError::TooLarge))), Count::Neutral);
    }

    /// Spec p4/04 C30: the reference took any `status` string as healthy.
    #[test]
    fn only_status_ok_is_healthy() {
        let zero = Duration::ZERO;
        assert!(judge(&answer(200, r#"{"status": "ok", "version": "1.2.0"}"#), zero).healthy);
        for body in [r#"{"status": "degraded"}"#, r#"{"status": "OK"}"#, "{}", "ok", ""] {
            let probe = judge(&answer(200, body), zero);
            assert_eq!(
                (probe.healthy, probe.status, probe.code),
                (false, Some(200), Some(MODULE_ANSWER_INVALID)),
                "{body}"
            );
        }
        let probe = judge(&answer(503, r#"{"status": "ok"}"#), zero);
        assert_eq!(
            (probe.healthy, probe.status, probe.code),
            (false, Some(503), Some(MODULE_STATUS))
        );
        let probe = judge(&Err(CallError::Egress(EgressError::Timeout)), zero);
        assert_eq!(
            (probe.healthy, probe.status, probe.code),
            (false, None, Some("TIMEOUT"))
        );
        assert_eq!(
            judge(&Err(CallError::Signing), zero).code,
            Some("MODULE_SIGNING_UNAVAILABLE")
        );
    }

    #[test]
    fn the_attribute_shows_an_open_breaker_as_degraded() {
        assert_eq!(
            attribute(None),
            json!({"state": "ok", "consecutiveFailures": 0, "lastFailure": null, "since": null, "retryAt": null})
        );
        let closed = Health {
            state: "closed".to_owned(),
            consecutive_failures: 2,
            opened_at: None,
            retry_at: None,
            open_seconds: None,
            probe_id: None,
            last_failure: Some(json!({"code": "TIMEOUT", "at": "2026-11-12T17:00:00.000000Z"})),
        };
        let shown = attribute(Some(&closed));
        assert_eq!(shown["state"], json!("ok"));
        assert_eq!(shown["consecutiveFailures"], json!(2));
        assert_eq!(shown["lastFailure"]["code"], json!("TIMEOUT"));
        assert!(!closed.is_open());
    }
}
