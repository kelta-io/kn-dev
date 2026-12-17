//! `core.analytics.health` (kn-dev spec p10/17 R34-R38): one tenant job, every
//! `analytics.health.interval-seconds` per tenant (the schedule ticks each minute; a run inside
//! the interval does nothing):
//!
//! - **catalog self-check** (R38): a published schema the catalog check finds unsafe has its
//!   grants revoked at once and its declaration `blocked` (`analytics-schema.blocked`); a blocked
//!   declaration whose schemas are clean again is applied again;
//! - **drift** (R36): each published schema against the contract stored at its apply, stored in
//!   the declaration's `drift`; a missing view (or a changed definition) is re-rendered when
//!   `analytics.drift.auto-repair` is true;
//! - **freshness** (R35): the age of the newest change of the declaration's tables, from the base
//!   tables in the tenant's own transaction, flagged stale past `analytics.freshness.stale-seconds`;
//! - **replica lag** (R34): once per interval a pod reads `KN_ANALYTICS_REPLICA_URL`'s replay lag
//!   and publishes it, with `analytics.replica-lag` when it passes
//!   `analytics.replica.max-lag-seconds`.
//!
//! Gauges carry no tenant, view or column label (R37): each tenant's run stores its numbers and
//! the gauges publish the aggregate (the worst freshness, the count per drift kind).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use core_analytics::apply::{self, Item};
use core_analytics::health::{self, Drift};
use core_analytics::metrics;
use core_jobs::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
use core_outbox::Emitter;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_audit::{Actor as AuditActor, AuditEvent};
use kn_db::{Db, NodeBinding, TenantScope};
use kn_settings::Settings;
use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Gauge};
use serde_json::json;
use sqlx::Connection as _;
use sqlx::postgres::PgConnectOptions;
use uuid::Uuid;

/// The job type.
pub const HEALTH_TYPE: &str = "core.analytics.health";

/// The bound of one replica read (rule 8).
const REPLICA_TIMEOUT: Duration = Duration::from_secs(5);

/// One tenant's numbers, for the gauges.
#[derive(Clone, Debug, Default)]
struct TenantHealth {
    drift: BTreeMap<Drift, u64>,
    freshness: Option<f64>,
}

#[derive(Default)]
struct Shared {
    tenants: BTreeMap<Uuid, TenantHealth>,
    last_run: BTreeMap<Uuid, Instant>,
    replica_read: Option<Instant>,
    replica_alarm: bool,
    role_unsafe: Option<bool>,
}

/// The handler.
pub(crate) struct Health {
    db: Db,
    settings: Settings,
    emitter: Emitter,
    registry: Arc<core_model::SystemCollectionRegistry>,
    replica: Option<PgConnectOptions>,
    state: Mutex<Shared>,
    lag: Gauge<f64>,
    freshness: Gauge<f64>,
    drift: Gauge<u64>,
    role_checks: Counter<u64>,
}

/// `KN_ANALYTICS_REPLICA_URL`'s connect options (R34): `None` when unset.
pub fn replica_options(url: Option<&str>) -> Result<Option<PgConnectOptions>, String> {
    match url.map(str::trim).filter(|u| !u.is_empty()) {
        None => Ok(None),
        // The error text never carries the URL (it holds a password).
        Some(url) => url
            .parse::<PgConnectOptions>()
            .map(Some)
            .map_err(|_| "is not a PostgreSQL connection string".to_owned()),
    }
}

impl Health {
    pub(crate) fn new(
        db: Db,
        settings: Settings,
        emitter: Emitter,
        registry: Arc<core_model::SystemCollectionRegistry>,
        replica: Option<PgConnectOptions>,
    ) -> Arc<Self> {
        let meter = opentelemetry::global::meter("kn-core");
        Arc::new(Self {
            db,
            settings,
            emitter,
            registry,
            replica,
            state: Mutex::new(Shared::default()),
            lag: meter.f64_gauge(metrics::REPLICA_LAG_SECONDS).build(),
            freshness: meter.f64_gauge(metrics::FRESHNESS_SECONDS).build(),
            drift: meter.u64_gauge(metrics::DRIFT).build(),
            role_checks: meter.u64_counter(metrics::ROLE_CHECK).build(),
        })
    }

    fn shared(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether this tenant ran inside the interval; marks the run otherwise.
    fn due(&self, tenant: Uuid, interval: Duration) -> bool {
        let mut shared = self.shared();
        let now = Instant::now();
        match shared.last_run.get(&tenant) {
            Some(last) if now.duration_since(*last) < interval => false,
            _ => {
                shared.last_run.insert(tenant, now);
                true
            }
        }
    }

    fn publish(&self, tenant: Uuid, health: TenantHealth) {
        let (freshness, drift) = {
            let mut shared = self.shared();
            shared.tenants.insert(tenant, health);
            let freshness = shared
                .tenants
                .values()
                .filter_map(|t| t.freshness)
                .fold(None, |a: Option<f64>, f| Some(a.map_or(f, |a| a.max(f))));
            let mut drift: BTreeMap<Drift, u64> = Drift::ALL.into_iter().map(|d| (d, 0)).collect();
            for tenant in shared.tenants.values() {
                for (kind, n) in &tenant.drift {
                    *drift.entry(*kind).or_default() += n;
                }
            }
            (freshness, drift)
        };
        if let Some(freshness) = freshness {
            self.freshness.record(freshness, &[]);
        }
        for (kind, n) in drift {
            self.drift.record(n, &[KeyValue::new("kind", kind.as_str())]);
        }
    }

    /// The replica's replay lag in seconds, `None` when it is not a replica.
    async fn read_lag(options: &PgConnectOptions) -> Result<Option<f64>, String> {
        let read = async {
            let mut conn = sqlx::PgConnection::connect_with(options).await?;
            let row: (bool, Option<f64>) = sqlx::query_as(
                "SELECT pg_is_in_recovery(), CASE WHEN pg_last_wal_receive_lsn() = pg_last_wal_replay_lsn() \
                 THEN 0::float8 ELSE extract(epoch FROM now() - pg_last_xact_replay_timestamp())::float8 END",
            )
            .fetch_one(&mut conn)
            .await?;
            let _ = conn.close().await;
            Ok::<_, sqlx::Error>(row)
        };
        match tokio::time::timeout(REPLICA_TIMEOUT, read).await {
            Ok(Ok((true, lag))) => Ok(Some(lag.unwrap_or(0.0).max(0.0))),
            Ok(Ok((false, _))) => Ok(None),
            // The driver's error may quote the connection string: say only that it failed.
            Ok(Err(_)) => Err("the replica could not be read".to_owned()),
            Err(_) => Err("the replica read timed out".to_owned()),
        }
    }

    /// R22 at run time: the reader role's contract, once per interval. `kn_analytics_role_check`
    /// counts the outcome; a role that turns unsafe is audited once (`analytics-role.unsafe`).
    async fn role_check(&self) -> Result<(), TypeFailure> {
        let transient = |e: &dyn std::fmt::Display| TypeFailure::Transient(format!("analytics health: {e}"));
        let mut platform = self
            .db
            .begin_platform_read("analytics: role check")
            .await
            .map_err(|e| transient(&e))?;
        let (problems, _) = kn_db::analytics::platform_role_check(&mut platform, "")
            .await
            .map_err(|e| transient(&e))?;
        platform.rollback().await.map_err(|e| transient(&e))?;
        let (outcome, first) = match &problems {
            None => ("absent", None),
            Some(p) if p.is_empty() => ("ok", None),
            Some(p) => ("unsafe", p.first().cloned()),
        };
        self.role_checks.add(1, &[KeyValue::new("outcome", outcome)]);
        let turned = {
            let mut shared = self.shared();
            let unsafe_now = outcome == "unsafe";
            let turned = unsafe_now && shared.role_unsafe != Some(true);
            shared.role_unsafe = Some(unsafe_now);
            turned
        };
        if let (true, Some(problem)) = (turned, first) {
            tracing::error!(problem, "ANALYTICS_ROLE_UNSAFE");
            let queue = self
                .emitter
                .audit()
                .ok_or_else(|| TypeFailure::Failed("analytics health needs the audit queue".into()))?;
            let mut platform = self
                .db
                .begin_platform("analytics: role unsafe")
                .await
                .map_err(|e| transient(&e))?;
            let event = AuditEvent::builder("analytics-role.unsafe")
                .actor(AuditActor::system())
                .target(Some(kn_audit::Target::new(
                    "analytics",
                    Uuid::now_v7().to_string(),
                    Some(kn_db::analytics::ANALYTICS_READER_ROLE.to_owned()),
                )))
                .details(&json!({"role": kn_db::analytics::ANALYTICS_READER_ROLE, "problem": problem}))
                .build_platform()
                .map_err(|e| transient(&e))?;
            let receipt = kn_audit::enqueue_platform(queue, &mut platform, event)
                .await
                .map_err(|e| transient(&e))?;
            self.emitter
                .outbox()
                .commit_platform(platform, vec![receipt])
                .await
                .map_err(|e| transient(&e))?;
        }
        Ok(())
    }

    /// R34, once per interval across the tenants this pod runs.
    async fn replica(&self, interval: Duration, max_seconds: u64) -> Result<(), TypeFailure> {
        let due = {
            let mut shared = self.shared();
            let now = Instant::now();
            match shared.replica_read {
                Some(last) if now.duration_since(last) < interval => false,
                _ => {
                    shared.replica_read = Some(now);
                    true
                }
            }
        };
        if !due {
            return Ok(());
        }
        self.role_check().await?;
        let Some(options) = &self.replica else { return Ok(()) };
        let lag = match Self::read_lag(options).await {
            Ok(Some(lag)) => lag,
            Ok(None) => {
                tracing::warn!("KN_ANALYTICS_REPLICA_URL names a server that is not a replica");
                return Ok(());
            }
            Err(why) => {
                tracing::warn!(why, "analytics replica lag is unknown");
                return Ok(());
            }
        };
        self.lag.record(lag, &[]);
        let over = lag > max_seconds as f64;
        let publish = {
            let mut shared = self.shared();
            let fresh = over && !shared.replica_alarm;
            shared.replica_alarm = over;
            fresh
        };
        if publish {
            let transient = |e: &dyn std::fmt::Display| TypeFailure::Transient(format!("analytics health: {e}"));
            let queue = self
                .emitter
                .audit()
                .ok_or_else(|| TypeFailure::Failed("analytics health needs the audit queue".into()))?;
            let mut platform = self
                .db
                .begin_platform("analytics: replica lag")
                .await
                .map_err(|e| transient(&e))?;
            let event = AuditEvent::builder("analytics.replica-lag")
                .actor(AuditActor::system())
                .target(Some(kn_audit::Target::new(
                    "analytics",
                    Uuid::now_v7().to_string(),
                    Some("analytics.replica-lag".to_owned()),
                )))
                .details(&json!({"lagSeconds": lag as i64, "maxSeconds": max_seconds as i64}))
                .build_platform()
                .map_err(|e| transient(&e))?;
            let receipt = kn_audit::enqueue_platform(queue, &mut platform, event)
                .await
                .map_err(|e| transient(&e))?;
            self.emitter
                .outbox()
                .commit_platform(platform, vec![receipt])
                .await
                .map_err(|e| transient(&e))?;
        }
        Ok(())
    }

    async fn run_tenant(&self, tenant: &TenantScope) -> Result<TypeOutput, TypeFailure> {
        let transient = |e: &dyn std::fmt::Display| TypeFailure::Transient(format!("analytics health: {e}"));
        let platform = self.settings.platform();
        let interval = Duration::from_secs(platform.u64_or("analytics.health.interval-seconds", 60));
        let limits = apply::limits(&self.settings, tenant.id())
            .await
            .map_err(|e| transient(&e))?;
        let idle = TypeOutput {
            output: json!({"checked": 0, "blocked": 0, "reapplied": 0, "repaired": 0, "stale": 0, "drifted": 0}),
            dry_run: Some(true),
        };
        if !limits.enabled || !self.due(tenant.id().as_uuid(), interval) {
            return Ok(idle);
        }
        self.replica(interval, platform.u64_or("analytics.replica.max-lag-seconds", 300))
            .await?;
        let queue = self
            .emitter
            .audit()
            .ok_or_else(|| TypeFailure::Failed("analytics health needs the audit queue".into()))?;
        let repair = platform.get_or("analytics.drift.auto-repair", true);
        let stale_after = self
            .settings
            .tenant(tenant.id())
            .await
            .map_err(|e| transient(&e))?
            .u64_or("analytics.freshness.stale-seconds", 86_400) as f64;
        let lock = crate::settings::ddl_lock_timeout(&self.settings).get();
        let label = NodeBinding::root("kn-core:analytics/health");
        let mut tx = self.db.begin_tenant(tenant, label).await.map_err(|e| transient(&e))?;
        let grants = apply::grants(&mut tx).await.map_err(|e| transient(&e))?;
        let items = apply::checked_items(&mut tx).await.map_err(|e| transient(&e))?;
        if items.is_empty() {
            tx.rollback().await.map_err(|e| transient(&e))?;
            self.publish(tenant.id().as_uuid(), TenantHealth::default());
            return Ok(idle);
        }
        let (mut blocked, mut reapplied, mut repaired, mut stale) = (0_u64, 0_u64, 0_u64, 0_u64);
        let mut pending = Vec::new();

        // R38: the catalog.
        let problems = health::catalog_problems(&self.db, &mut tx, &items, &grants)
            .await
            .map_err(|e| transient(&e))?;
        for item in &items {
            let schemas: Vec<String> = apply::schemas_of(&tx, &item.name, item.version, &grants)
                .map_err(|e| transient(&e))?
                .into_iter()
                .map(|(s, _)| s.as_str().to_owned())
                .collect();
            let unsafe_here: Vec<&str> = problems
                .iter()
                .filter(|(schema, _)| schemas.contains(schema))
                .map(|(_, p)| p.as_str())
                .collect();
            if item.status == "blocked" {
                if unsafe_here.is_empty() {
                    let mut item = item.clone();
                    item.status = apply::resting_status(&item).to_owned();
                    apply::apply(&mut tx, &self.registry, lock, &limits, &item, None)
                        .await
                        .map_err(|e| transient(&e))?;
                    reapplied += 1;
                }
            } else if !unsafe_here.is_empty() {
                tracing::error!(
                    declaration = %item.name,
                    version = item.version,
                    problem = unsafe_here[0],
                    "ANALYTICS_CATALOG_UNSAFE"
                );
                apply::block(&mut tx, lock, item, &grants)
                    .await
                    .map_err(|e| transient(&e))?;
                let id: Option<Uuid> =
                    sqlx::query_scalar("SELECT id FROM analytics_schema WHERE name = $1 AND version = $2")
                        .bind(&item.name)
                        .bind(i32::try_from(item.version).unwrap_or(i32::MAX))
                        .fetch_optional(tx.conn())
                        .await
                        .map_err(|e| transient(&e))?;
                let event = AuditEvent::builder("analytics-schema.blocked")
                    .actor(AuditActor::system())
                    .target(Some(kn_audit::Target::new(
                        "analytics-schema",
                        id.unwrap_or_default().to_string(),
                        Some(item.name.clone()),
                    )))
                    .details(&json!({
                        "name": item.name, "version": item.version, "columns": [], "reason": "ANALYTICS_CATALOG_UNSAFE",
                    }))
                    .build()
                    .map_err(|e| transient(&e))?;
                pending.push(
                    kn_audit::enqueue(queue, &mut tx, event)
                        .await
                        .map_err(|e| transient(&e))?,
                );
                blocked += 1;
            }
        }

        // R36, R35: drift and freshness of what is published now.
        let mut numbers = TenantHealth::default();
        let published: Vec<Item> = apply::published_items(&mut tx).await.map_err(|e| transient(&e))?;
        for item in &published {
            let stored = apply::stored_drift(&mut tx, item).await.map_err(|e| transient(&e))?;
            let mut found = health::detect(&mut tx, item, &grants)
                .await
                .map_err(|e| transient(&e))?;
            if found.repairable() && repair {
                apply::apply(&mut tx, &self.registry, lock, &limits, item, None)
                    .await
                    .map_err(|e| transient(&e))?;
                repaired += 1;
                found = health::detect(&mut tx, item, &grants)
                    .await
                    .map_err(|e| transient(&e))?;
            }
            if found == Drift::None && stored.as_deref() == Some(Drift::BlockedColumn.as_str()) {
                found = Drift::BlockedColumn;
            }
            if stored.as_deref() != Some(found.as_str()) {
                apply::set_drift(&mut tx, item, found.as_str())
                    .await
                    .map_err(|e| transient(&e))?;
            }
            *numbers.drift.entry(found).or_default() += 1;
            if item.status != "applying"
                && let Some(newest) = health::newest_change(&mut tx, &self.registry, &limits, item)
                    .await
                    .map_err(|e| transient(&e))?
            {
                apply::set_last_change(&mut tx, item, Some(newest))
                    .await
                    .map_err(|e| transient(&e))?;
                let age = (jiff::Timestamp::now().as_nanosecond() as f64 / 1e9 - newest).max(0.0);
                numbers.freshness = Some(numbers.freshness.map_or(age, |n| n.max(age)));
                if age > stale_after {
                    stale += 1;
                }
            }
        }
        let drifted: u64 = numbers
            .drift
            .iter()
            .filter(|(kind, _)| **kind != Drift::None)
            .map(|(_, n)| n)
            .sum();
        self.emitter
            .outbox()
            .commit(tx, pending)
            .await
            .map_err(|e| transient(&e))?;
        self.publish(tenant.id().as_uuid(), numbers);
        Ok(TypeOutput {
            output: json!({
                "checked": published.len(), "blocked": blocked, "reapplied": reapplied,
                "repaired": repaired, "stale": stale, "drifted": drifted,
            }),
            dry_run: Some(false),
        })
    }
}

impl TypeHandler for Health {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        async move { self.run_tenant(run.tenant).await }.boxed()
    }
}
