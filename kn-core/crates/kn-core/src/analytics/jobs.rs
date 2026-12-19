//! `core.analytics.maintain` (kn-dev spec p10/17 R16, R24, R30): one tenant job, in bounded
//! root-bound transactions of its own:
//!
//! - **retire**: a `deprecated` declaration whose `sunsetAt` is reached is retired: its schemas
//!   dropped, `analytics-schema.retired` audited (R30);
//! - **expire**: a grant of this tenant past its `expiresAt` is revoked and marked `EXPIRED`, with
//!   `analytics-grant.expired` audited (R24);
//! - **prune**: tombstones older than `analytics.tombstone.retention-days` are deleted in batches
//!   (R16), once the scheduled job's `armed` parameter is true; until then only counted (dry run).

use std::sync::Arc;

use core_analytics::apply::{self, GrantRow};
use core_jobs::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
use core_outbox::Emitter;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_audit::{Actor as AuditActor, AuditEvent};
use kn_db::{Db, NodeBinding, TenantScope};
use kn_settings::Settings;
use serde_json::{Value, json};
use uuid::Uuid;

/// The job type.
pub const MAINTAIN_TYPE: &str = "core.analytics.maintain";
/// One prune batch.
const BATCH: i64 = 5_000;
/// At most this many batches a run.
const MAX_BATCHES: usize = 100;

/// The handler.
pub(crate) struct Maintain {
    db: Db,
    settings: Settings,
    emitter: Emitter,
    registry: Arc<core_model::SystemCollectionRegistry>,
}

impl Maintain {
    pub(crate) fn new(
        db: Db,
        settings: Settings,
        emitter: Emitter,
        registry: Arc<core_model::SystemCollectionRegistry>,
    ) -> Arc<Self> {
        Arc::new(Self {
            db,
            settings,
            emitter,
            registry,
        })
    }

    async fn run_tenant(&self, tenant: &TenantScope, armed: bool) -> Result<TypeOutput, TypeFailure> {
        let transient = |e: &dyn std::fmt::Display| TypeFailure::Transient(format!("analytics maintain: {e}"));
        let queue = self
            .emitter
            .audit()
            .ok_or_else(|| TypeFailure::Failed("analytics maintain needs the audit queue".into()))?;
        let lock = crate::settings::ddl_lock_timeout(&self.settings).get();
        let limits = apply::limits(&self.settings, tenant.id())
            .await
            .map_err(|e| transient(&e))?;
        let label = NodeBinding::root("kn-core:analytics/jobs");
        let (mut retired, mut expired) = (0_u64, 0_u64);

        // Retire at the sunset.
        let mut tx = self.db.begin_tenant(tenant, label).await.map_err(|e| transient(&e))?;
        let due: Vec<(Uuid, String, i32)> = sqlx::query_as(
            "SELECT id, name, version FROM analytics_schema WHERE status = 'deprecated' AND sunset_at <= current_date \
             ORDER BY name, version",
        )
        .fetch_all(tx.conn())
        .await
        .map_err(|e| transient(&e))?;
        let mut pending = Vec::new();
        for (id, name, version) in due {
            let items = apply::published_items(&mut tx).await.map_err(|e| transient(&e))?;
            let Some(item) = items
                .into_iter()
                .find(|i| i.name == name && i32::try_from(i.version) == Ok(version))
            else {
                continue;
            };
            apply::retire(&mut tx, lock, &item).await.map_err(|e| transient(&e))?;
            sqlx::query("UPDATE analytics_schema SET status = 'retired', updated_at = clock_timestamp() WHERE id = $1")
                .bind(id)
                .execute(tx.conn())
                .await
                .map_err(|e| transient(&e))?;
            let event = AuditEvent::builder("analytics-schema.retired")
                .actor(AuditActor::system())
                .target(Some(kn_audit::Target::new(
                    "analytics-schema",
                    id.to_string(),
                    Some(name.clone()),
                )))
                .details(&json!({"name": name, "version": version}))
                .build()
                .map_err(|e| transient(&e))?;
            pending.push(
                kn_audit::enqueue(queue, &mut tx, event)
                    .await
                    .map_err(|e| transient(&e))?,
            );
            retired += 1;
        }
        self.emitter
            .outbox()
            .commit(tx, pending)
            .await
            .map_err(|e| transient(&e))?;

        // Expire grants.
        let mut platform = self
            .db
            .begin_platform("analytics: grant expiry")
            .await
            .map_err(|e| transient(&e))?;
        // Revoke the managed privileges before marking the row expired. A failed tenant DDL
        // transaction leaves the grant eligible for the next maintenance run. Customer-managed
        // grants expire as records without any platform GRANT or REVOKE.
        type LapsedGrant = (Uuid, String, Vec<String>, Option<Uuid>, String);
        let lapsed: Vec<LapsedGrant> = sqlx::query_as(
            "SELECT id, role, declarations, org_node, state FROM analytics_grant \
             WHERE tenant = $1 AND state <> 'EXPIRED' AND expires_at <= now() ORDER BY id FOR UPDATE",
        )
        .bind(tenant.id().as_uuid())
        .fetch_all(platform.conn())
        .await
        .map_err(|e| transient(&e))?;
        let mut platform_pending = Vec::new();
        for (id, role, declarations, org_node, state) in lapsed {
            if state == "GRANTED" {
                let mut tx = self.db.begin_tenant(tenant, label).await.map_err(|e| transient(&e))?;
                let grant = GrantRow {
                    role: role.clone(),
                    declarations,
                    org_node,
                };
                apply::ungrant(&mut tx, lock, &grant).await.map_err(|e| transient(&e))?;
                tx.commit().await.map_err(|e| transient(&e))?;
            }
            sqlx::query("UPDATE analytics_grant SET state = 'EXPIRED', updated_at = clock_timestamp() WHERE id = $1")
                .bind(id)
                .execute(platform.conn())
                .await
                .map_err(|e| transient(&e))?;
            let event = AuditEvent::builder("analytics-grant.expired")
                .actor(AuditActor::system())
                .target(Some(kn_audit::Target::new(
                    "analytics-grant",
                    id.to_string(),
                    Some(role.clone()),
                )))
                .details(&json!({"role": role, "tenantId": tenant.id().to_string()}))
                .build_platform()
                .map_err(|e| transient(&e))?;
            platform_pending.push(
                kn_audit::enqueue_platform(queue, &mut platform, event)
                    .await
                    .map_err(|e| transient(&e))?,
            );
            expired += 1;
        }
        self.emitter
            .outbox()
            .commit_platform(platform, platform_pending)
            .await
            .map_err(|e| transient(&e))?;
        let _ = &self.registry;

        // Prune tombstones: counted only, until the scheduled job's `armed` parameter is true
        // (spec p3/04's dry run).
        let mut pruned = 0_u64;
        if armed {
            for _ in 0..MAX_BATCHES {
                let mut tx = self.db.begin_tenant(tenant, label).await.map_err(|e| transient(&e))?;
                let gone = sqlx::query(
                    "DELETE FROM record_tombstone WHERE ctid IN (SELECT ctid FROM record_tombstone \
                     WHERE deleted_at < now() - make_interval(days => $1::int) LIMIT $2)",
                )
                .bind(i32::try_from(limits.retention_days).unwrap_or(i32::MAX))
                .bind(BATCH)
                .execute(tx.conn())
                .await
                .map_err(|e| transient(&e))?
                .rows_affected();
                tx.commit().await.map_err(|e| transient(&e))?;
                pruned += gone;
                if gone < BATCH as u64 {
                    break;
                }
            }
        }
        let matched = if armed {
            pruned
        } else {
            let mut tx = self.db.begin_tenant(tenant, label).await.map_err(|e| transient(&e))?;
            let found: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM record_tombstone WHERE deleted_at < now() - make_interval(days => $1::int)",
            )
            .bind(i32::try_from(limits.retention_days).unwrap_or(i32::MAX))
            .fetch_one(tx.conn())
            .await
            .map_err(|e| transient(&e))?;
            tx.rollback().await.map_err(|e| transient(&e))?;
            u64::try_from(found).unwrap_or(0)
        };
        Ok(TypeOutput {
            output: json!({
                "retired": retired, "expiredGrants": expired, "prunedTombstones": pruned,
                "dryRun": !armed, "matchedTombstones": matched,
            }),
            dry_run: Some(!armed),
        })
    }
}

impl TypeHandler for Maintain {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        async move {
            let armed = run.parameters.get("armed").and_then(Value::as_bool).unwrap_or(false);
            self.run_tenant(run.tenant, armed).await
        }
        .boxed()
    }
}

/// The output's schema, for the job type record.
#[allow(dead_code)]
fn _output() -> Value {
    json!({})
}
