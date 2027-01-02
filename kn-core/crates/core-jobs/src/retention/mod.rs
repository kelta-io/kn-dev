//! Retention job types (spec p3/04): one job type per growing log, each reading its window and
//! dry-run from settings at the run's start, run once per tenant on the queue (C1, C5).
//!
//! A type is a [`Log`]: its settings, its tables and their two statements. [`Retention`] runs any
//! of them the same way (C4): per table, oldest first, in batches of `retention.batch-size`, at
//! most `retention.max-batches`; each batch is its own short `TenantTx` that selects ids through
//! the table's age index (`FOR UPDATE SKIP LOCKED`), deletes them and commits. A dry run selects
//! the same rows by keyset and deletes nothing, so `matched` is bounded and no statement counts a
//! table. A delete publishes no event and writes no version (C6): the run's output (C3) and the
//! metric `kn.retention.rows` (`type`, `outcome`) are its record.
//!
//! - [`job_runs`]: `core.job-runs.retention` (C8).
//! - [`flow_runs`]: `core.flow-runs.retention`, run trees and their steps (C9).
//! - [`history`]: `core.history.retention`, config and record versions (C11).
//! - [`audit`]: `core.audit.retention`, the tenant's audit log (C10).
//! - [`pats`]: `core.pats.retention`, ended personal access tokens (C12).
//! - [`quota`]: `core.quota-usage.retention`, ended quota periods (C13).
//! - [`invitations`]: `core.org-node-invitations.retention`, old org node invitations (kn-dev spec
//!   p9/07 R23).
//! - [`transitions`]: `core.lifecycles.retention`, the stage history (kn-dev spec p10/01 R27); a
//!   window of `0` keeps every row ([`Log::keeps`]).
//! - [`idempotency`]: `core.atomic.idempotency.retention`, expired atomic-request keys and their
//!   stored answers (kn-dev spec p10/02 R19); its window is in hours ([`Unit`]).

pub mod flow_runs;
pub mod history;
pub mod idempotency;
pub mod invitations;
pub mod job_runs;
pub mod pats;
pub mod quota;
pub mod transitions;

use std::sync::{Arc, OnceLock};

use futures::FutureExt as _;
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_db::{Db, DbError, TenantScope};
use kn_settings::{Settings, View};
use opentelemetry::KeyValue;
use opentelemetry::metrics::Counter;
use serde_json::json;
use uuid::Uuid;

use crate::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};

/// Rows per batch (shared by every retention type).
pub const BATCH_SIZE_KEY: &str = "retention.batch-size";
/// Batches per run and log table (shared by every retention type).
pub const MAX_BATCHES_KEY: &str = "retention.max-batches";

/// The cutoff: the database's now less the window, in microseconds.
const CUTOFF: &str = "SELECT (extract(epoch FROM now() - make_interval(days => $1)) * 1000000)::bigint";

/// [`CUTOFF`] for a window in hours.
const CUTOFF_HOURS: &str = "SELECT (extract(epoch FROM now() - make_interval(hours => $1)) * 1000000)::bigint";

/// Before every row: the epoch less a millennium, in microseconds.
const BEFORE_EVERY_ROW: i64 = -31_556_952_000_000_000;

/// The unit of a type's window ([`Keys::max_age`]): the audit-style logs count days, a type with a
/// shorter life (the atomic-request idempotency keys, spec p10/02 R19) counts hours.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unit {
    /// Days: every type but the idempotency keys.
    #[default]
    Days,
    /// Hours.
    Hours,
}

impl Unit {
    /// The statement that reads the cutoff: the database's now less the window.
    fn cutoff(self) -> &'static str {
        match self {
            Unit::Days => CUTOFF,
            Unit::Hours => CUTOFF_HOURS,
        }
    }
}

/// One log table a type sweeps.
#[derive(Clone, Copy, Debug)]
pub struct Table {
    /// The table, for logs.
    pub name: &'static str,
    /// `(age in microseconds, id)` of the rows to go, oldest first: `$1` the tenant, `$2` the
    /// cutoff (microseconds), `($3, $4)` the keyset to start after, `$5` the limit and, when the
    /// type has one, `$6` its [`Extra`]. Timestamps cross as whole microseconds, so the keyset is
    /// exact.
    pub select: &'static str,
    /// [`Self::select`], locking what a deleting run takes (`FOR UPDATE OF … SKIP LOCKED`).
    pub select_locked: &'static str,
    /// Deletes tenant `$1`'s rows `$2` (ids) and returns one row per log row deleted.
    pub delete: &'static str,
    /// The selects take the type's `$6`.
    pub extra: bool,
}

/// The type's `$6`, read at the run's start and bound to each [`Table`] that takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Extra {
    /// None: no table takes it.
    None,
    /// An integer.
    Int(i64),
    /// A text array.
    Texts(Vec<String>),
}

/// A [`Table`] whose rows `t` go by `$age` alone: those older than the cutoff, or, with `expired`,
/// those whose `$age` is over, whatever the window. `$and` adds conditions on `t`.
#[macro_export]
macro_rules! aged_table {
    ($name:literal, older $age:literal, $and:literal) => {
        $crate::aged_table!(
            @ $name,
            $age,
            concat!("t.", $age, " < timestamptz 'epoch' + $2::bigint * interval '1 microsecond'", $and)
        )
    };
    ($name:literal, expired $age:literal) => {
        // `$2`, which every select takes, is the window's cutoff: an expiry does not read it.
        $crate::aged_table!(@ $name, $age, concat!("t.", $age, " <= now() AND $2::bigint IS NOT NULL"))
    };
    (@ $name:literal, $age:literal, $gone:expr) => {
        $crate::retention::Table {
            name: $name,
            select: $crate::aged_table!(@select $name, $age, $gone, ""),
            select_locked: $crate::aged_table!(@select $name, $age, $gone, " FOR UPDATE OF t SKIP LOCKED"),
            delete: concat!("DELETE FROM ", $name, " WHERE tenant_id = $1 AND id = ANY($2) RETURNING id"),
            extra: false,
        }
    };
    (@select $name:literal, $age:literal, $gone:expr, $lock:literal) => {
        concat!(
            "SELECT (extract(epoch FROM t.", $age, ") * 1000000)::bigint, t.id FROM ", $name, " t \
             WHERE t.tenant_id = $1 AND ", $gone, " \
             AND (t.", $age, ", t.id) > (timestamptz 'epoch' + $3::bigint * interval '1 microsecond', $4) \
             ORDER BY t.", $age, ", t.id LIMIT $5", $lock
        )
    };
}

/// The rows legal holds keep from a sweep (kn-dev spec p10/08 R33): `$7` the record ids, `$8` the
/// collection ids of the tables that take them.
#[derive(Clone, Debug, Default)]
pub struct Held {
    /// Record ids.
    pub records: Vec<Uuid>,
    /// Collection ids.
    pub collections: Vec<Uuid>,
}

impl Table {
    /// Whether the selects take the holds' `$7` and `$8`.
    fn takes_held(&self) -> bool {
        self.select.contains("::uuid[]")
    }
}

/// A type's window and dry-run settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keys {
    /// The window, in days.
    pub max_age: &'static str,
    /// Its seeded default.
    pub max_age_default: u64,
    /// Its schema's minimum: a value below it is never used.
    pub max_age_min: u64,
    /// Dry-run; `None` for a type that always deletes.
    pub dry_run: Option<&'static str>,
}

/// What one run decided at its start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    /// The window, in the type's [`Unit`] (days unless the type counts hours).
    pub max_age_days: u64,
    /// Select only.
    pub dry_run: bool,
    /// Rows per batch.
    pub batch_size: u64,
    /// Batches per run and table.
    pub max_batches: u64,
}

/// What a run did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summary {
    /// The run's settings.
    pub bounds: Bounds,
    /// The run's start less the window.
    pub cutoff: Timestamp,
    /// Rows selected.
    pub matched: u64,
    /// Rows deleted.
    pub deleted: u64,
    /// The bound was reached in some table.
    pub remaining: bool,
}

impl Summary {
    /// The shared retention output (C3).
    pub fn output(&self) -> TypeOutput {
        TypeOutput {
            output: json!({
                "dryRun": self.bounds.dry_run,
                "cutoff": self.cutoff.to_string(),
                "matched": self.matched,
                "deleted": self.deleted,
                "remaining": self.remaining,
            }),
            dry_run: Some(self.bounds.dry_run),
        }
    }
}

/// A run's failure.
#[derive(Debug, thiserror::Error)]
pub enum SweepError {
    /// The database.
    #[error(transparent)]
    Db(#[from] DbError),
    /// A statement.
    #[error(transparent)]
    Sql(#[from] sqlx::Error),
    /// The type's own step after the sweep.
    #[error("{0}")]
    Finish(String),
}

impl From<SweepError> for TypeFailure {
    fn from(error: SweepError) -> Self {
        TypeFailure::Transient(format!("retention: {error}"))
    }
}

/// One retention type.
pub trait Log: Send + Sync + 'static {
    /// The type's key.
    fn key(&self) -> &'static str;
    /// Its settings.
    fn keys(&self) -> Keys;
    /// The unit of its window; days unless the type says otherwise.
    fn unit(&self) -> Unit {
        Unit::Days
    }
    /// Its tables, swept in order.
    fn tables(&self) -> &[Table];
    /// Whether the tenant's settings keep every row, so a run does nothing (a window of `0`).
    fn keeps(&self, _view: &View) -> bool {
        false
    }
    /// Its `$6`, read from the tenant's settings at the run's start.
    fn extra(&self, _view: &View) -> Extra {
        Extra::None
    }
    /// The rows a legal hold keeps (kn-dev spec p10/08 R33), read at the sweep's start: the
    /// statements that take them skip them. `None` for a type no hold reaches.
    fn held<'a>(
        &'a self,
        _db: &'a Db,
        _settings: &'a Settings,
        _tenant: &'a TenantScope,
    ) -> BoxFuture<'a, Result<Option<Held>, SweepError>> {
        async { Ok(None) }.boxed()
    }
    /// Its own step after the sweep (the audit sweep's entry).
    fn finish<'a>(
        &'a self,
        _db: &'a Db,
        _tenant: &'a TenantScope,
        _summary: &'a Summary,
    ) -> BoxFuture<'a, Result<(), SweepError>> {
        async { Ok(()) }.boxed()
    }
}

/// What one sweep hands each table's pass.
struct Pass<'a> {
    cutoff_us: i64,
    extra: &'a Extra,
    held: &'a Held,
}

/// The handler of a [`Log`].
pub struct Retention<L> {
    db: Db,
    settings: Settings,
    log: L,
}

impl<L: Log> Retention<L> {
    /// The handler of `log` over `db`, reading `settings`.
    pub fn new(db: Db, settings: Settings, log: L) -> Self {
        Self { db, settings, log }
    }

    /// The log.
    pub fn log(&self) -> &L {
        &self.log
    }

    /// Every statement a run issues besides the type's own step: the cutoff, then each table's
    /// selects and delete.
    pub fn statements(&self) -> Vec<&'static str> {
        let mut statements = vec![self.log.unit().cutoff()];
        for table in self.log.tables() {
            statements.extend([table.select, table.select_locked, table.delete]);
        }
        statements
    }

    /// The run's settings and `$6`, read once at its start (C1).
    pub async fn bounds(&self, tenant: &TenantScope) -> (Bounds, Extra) {
        let keys = self.log.keys();
        let platform = self.settings.platform();
        let view = self
            .settings
            .tenant(tenant.id())
            .await
            .unwrap_or_else(|_| platform.clone());
        let bounds = Bounds {
            max_age_days: view.u64_or(keys.max_age, keys.max_age_default).max(keys.max_age_min),
            dry_run: keys.dry_run.is_some_and(|key| view.get_or(key, true)),
            batch_size: platform.u64_or(BATCH_SIZE_KEY, 1000).max(1),
            max_batches: platform.u64_or(MAX_BATCHES_KEY, 20).max(1),
        };
        (bounds, self.log.extra(&view))
    }

    /// Whether `tenant`'s settings keep every row of the log (the type's [`Log::keeps`]).
    pub async fn kept(&self, tenant: &TenantScope) -> bool {
        let view = self
            .settings
            .tenant(tenant.id())
            .await
            .unwrap_or_else(|_| self.settings.platform().clone());
        self.log.keeps(&view)
    }

    /// One sweep of `tenant`'s log under `bounds`, then the type's own step.
    pub async fn sweep(&self, tenant: &TenantScope, bounds: Bounds, extra: &Extra) -> Result<Summary, SweepError> {
        let cutoff_us: i64 = {
            let mut tx = self
                .db
                .begin_tenant(tenant, kn_db::NodeBinding::root("core-jobs:retention"))
                .await?;
            let cutoff = sqlx::query_scalar(self.log.unit().cutoff())
                .bind(i32::try_from(bounds.max_age_days).unwrap_or(i32::MAX))
                .fetch_one(tx.conn())
                .await?;
            tx.commit().await?;
            cutoff
        };
        let mut summary = Summary {
            bounds,
            cutoff: Timestamp::from_microsecond(cutoff_us).unwrap_or(Timestamp::UNIX_EPOCH),
            matched: 0,
            deleted: 0,
            remaining: false,
        };
        let held = self
            .log
            .held(&self.db, &self.settings, tenant)
            .await?
            .unwrap_or_default();
        // Passes over one table share its budget of batches (the history type's age and cap).
        let mut used: Vec<(&'static str, u64)> = Vec::new();
        for table in self.log.tables() {
            let index = match used.iter().position(|(name, _)| *name == table.name) {
                Some(index) => index,
                None => {
                    used.push((table.name, 0));
                    used.len() - 1
                }
            };
            used[index].1 = self
                .table(
                    tenant,
                    table,
                    Pass {
                        cutoff_us,
                        extra,
                        held: &held,
                    },
                    used[index].1,
                    &mut summary,
                )
                .await?;
        }
        let labels = |outcome: &'static str| [KeyValue::new("type", self.log.key()), KeyValue::new("outcome", outcome)];
        metric().add(summary.matched, &labels("matched"));
        metric().add(summary.deleted, &labels("deleted"));
        tracing::info!(
            job_type = self.log.key(),
            tenant = %tenant.id(),
            dry_run = bounds.dry_run,
            matched = summary.matched,
            deleted = summary.deleted,
            remaining = summary.remaining,
            "retention run"
        );
        self.log.finish(&self.db, tenant, &summary).await?;
        Ok(summary)
    }

    /// One pass over `table`, after the `used` batches earlier passes over it took; the batches
    /// used after it.
    async fn table(
        &self,
        tenant: &TenantScope,
        table: &Table,
        pass: Pass<'_>,
        used: u64,
        summary: &mut Summary,
    ) -> Result<u64, SweepError> {
        let Pass { cutoff_us, extra, held } = pass;
        let bounds = summary.bounds;
        let limit = i64::try_from(bounds.batch_size).unwrap_or(1000);
        let mut cursor: (i64, Uuid) = (BEFORE_EVERY_ROW, Uuid::nil());
        if used >= bounds.max_batches {
            summary.remaining = true;
            return Ok(used);
        }
        for batch in used..bounds.max_batches {
            let mut tx = self
                .db
                .begin_tenant(tenant, kn_db::NodeBinding::root("core-jobs:retention"))
                .await?;
            let select = if bounds.dry_run {
                table.select
            } else {
                table.select_locked
            };
            let query = sqlx::query_as(select)
                .bind(tenant.id().as_uuid())
                .bind(cutoff_us)
                .bind(cursor.0)
                .bind(cursor.1)
                .bind(limit);
            let query = match extra {
                _ if !table.extra => query,
                Extra::None => query,
                Extra::Int(value) => query.bind(*value),
                Extra::Texts(values) => query.bind(values.clone()),
            };
            let query = if table.takes_held() {
                query.bind(held.records.clone()).bind(held.collections.clone())
            } else {
                query
            };
            let rows: Vec<(i64, Uuid)> = query.fetch_all(tx.conn()).await?;
            let count = u64::try_from(rows.len()).unwrap_or(0);
            summary.matched += count;
            if !bounds.dry_run && !rows.is_empty() {
                let ids: Vec<Uuid> = rows.iter().map(|(_, id)| *id).collect();
                let gone = sqlx::query(table.delete)
                    .bind(tenant.id().as_uuid())
                    .bind(&ids)
                    .fetch_all(tx.conn())
                    .await?;
                summary.deleted += u64::try_from(gone.len()).unwrap_or(0);
            }
            tx.commit().await?;
            if let Some(last) = rows.last() {
                cursor = *last;
            }
            if count < bounds.batch_size {
                return Ok(batch + 1);
            }
        }
        summary.remaining = true;
        Ok(bounds.max_batches)
    }
}

impl<L: Log> TypeHandler for Retention<L> {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        async move {
            let (bounds, extra) = self.bounds(run.tenant).await;
            if self.kept(run.tenant).await {
                let kept = Summary {
                    bounds,
                    cutoff: Timestamp::UNIX_EPOCH,
                    matched: 0,
                    deleted: 0,
                    remaining: false,
                };
                return Ok(kept.output());
            }
            Ok(self.sweep(run.tenant, bounds, &extra).await?.output())
        }
        .boxed()
    }
}

/// `kn.retention.rows` (`type`, `outcome`: `matched`, `deleted`); Prometheus names it
/// `kn_retention_rows_total`.
fn metric() -> &'static Counter<u64> {
    static ROWS: OnceLock<Counter<u64>> = OnceLock::new();
    ROWS.get_or_init(|| {
        opentelemetry::global::meter("kn-core")
            .u64_counter("kn.retention.rows")
            .build()
    })
}

/// Every core retention type as `(key, handler)`: the audit sweep writes its entry to
/// `audit_queue`; `monthly_quotas` are the quota keys whose period is a month (the quota catalog).
pub fn handlers(
    db: &Db,
    settings: &Settings,
    _audit_queue: kn_audit::AuditQueue,
    monthly_quotas: Vec<String>,
) -> Vec<(&'static str, Arc<dyn TypeHandler>)> {
    fn of<L: Log>(db: &Db, settings: &Settings, log: L) -> (&'static str, Arc<dyn TypeHandler>) {
        (log.key(), Arc::new(Retention::new(db.clone(), settings.clone(), log)))
    }
    vec![
        of(db, settings, job_runs::JobRuns),
        of(db, settings, flow_runs::FlowRuns),
        of(db, settings, history::History),
        // `core.audit.retention` is kn-core's own handler (spec p10/19 R29): whole sealed blocks.
        of(db, settings, pats::Pats),
        of(db, settings, quota::QuotaUsage::new(monthly_quotas)),
        of(db, settings, invitations::Invitations),
        of(db, settings, idempotency::Idempotency),
        of(db, settings, transitions::Transitions),
    ]
}
