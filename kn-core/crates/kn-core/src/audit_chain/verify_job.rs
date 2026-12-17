//! `core.audit.verify` (kn-dev spec p10/19 R34): the queue job behind `POST /api/audit-verifications`.
//! It walks the requested class (or every class of the tenant) through [`super::verify`], moves the
//! row from `PENDING` to `OK` or `FAILED` with the counts and the first failure, and writes
//! `audit-verification.completed`. A failure is a verdict, a metric and an audit entry, never a
//! failed request (R33). **Security path.**

use core_api::RecordsState;
use core_authz::RecordGate;
use futures::future::BoxFuture;
use kn_audit::details::AuditVerificationCompleted;
use kn_audit::{AuditEvent, Target as AuditTarget};
use kn_db::TenantTx;
use kn_jobs::{GiveUp, Handler, Job, Outcome};
use serde_json::{Value, json};
use uuid::Uuid;

use super::verify::{Request, verify_tenant};

/// The queue kind.
pub const KIND: &str = "core.audit.verify";
const COMPLETED: &str = "audit-verification.completed";

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// A row's status, class and block range.
type Pending = (String, Option<String>, Option<i64>, Option<i64>, Option<i32>, String);

/// The verify job.
#[derive(Clone)]
pub struct Verification {
    records: RecordsState<RecordGate>,
}

impl std::fmt::Debug for Verification {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Verification").finish_non_exhaustive()
    }
}

fn id_of(job: &Job) -> Option<Uuid> {
    job.payload
        .get("id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
}

impl Verification {
    /// The handler over `records`.
    pub fn new(records: RecordsState<RecordGate>) -> Self {
        Self { records }
    }

    async fn run_one(&self, job: &Job, id: Uuid) -> Result<(), BoxError> {
        let db = self.records.db();
        let mut tx = db.begin_tenant(&job.tenant, job.binding()).await?;
        let tenant = tx.tenant().as_uuid();
        let row: Option<Pending> = sqlx::query_as(
            "SELECT status, class, from_block, to_block, sample_rows, scope FROM audit_verification \
             WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
        )
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
        let Some((status, class, from, to, sample, scope)) = row else {
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(());
        };
        if status != "PENDING" {
            job.complete(&mut tx).await?;
            tx.commit().await?;
            return Ok(());
        }
        let classes: Vec<String> = match class {
            Some(class) => vec![class],
            None if scope == "platform" => {
                // R40: the platform chain's classes, read in a labelled platform read.
                let mut platform = db.begin_platform_read("audit-verify-platform").await?;
                let mut found: Vec<String> = sqlx::query_scalar("SELECT DISTINCT class FROM platform_audit_block")
                    .fetch_all(platform.conn())
                    .await?;
                platform.rollback().await?;
                found.sort();
                found
            }
            None => {
                let mut found: Vec<String> =
                    sqlx::query_scalar("SELECT DISTINCT class FROM audit_block WHERE tenant_id = $1")
                        .bind(tenant)
                        .fetch_all(tx.conn())
                        .await?;
                found.sort();
                found
            }
        };
        // The walk reads in its own transactions; this one only holds the row's lock.
        let (mut blocks, mut rows, mut failure) = (0_u64, 0_u64, None);
        let mut budget = sample.and_then(|n| u64::try_from(n).ok());
        for class in classes {
            let request = Request {
                class,
                from_block: from.and_then(|n| u64::try_from(n).ok()),
                to_block: to.and_then(|n| u64::try_from(n).ok()),
                sample_rows: budget,
            };
            let verdict = if scope == "platform" {
                super::platform::verify(db, &request).await?
            } else {
                verify_tenant(db, &job.tenant, &request).await?
            };
            blocks += verdict.checked_blocks;
            // The sample is one budget over every class of the run.
            budget = budget.map(|left| left.saturating_sub(verdict.checked_rows));
            rows += verdict.checked_rows;
            if let Some(first) = verdict.first_failure {
                super::metrics::chain_failure(first.kind.as_str());
                failure = Some(first);
                break;
            }
        }
        let ok = failure.is_none();
        let kind = failure.as_ref().map(|f| f.kind.as_str().to_owned());
        sqlx::query(
            "UPDATE audit_verification SET status = $3, checked_blocks = $4, checked_rows = $5, first_failure = $6, \
             completed_at = now() WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant)
        .bind(id)
        .bind(if ok { "OK" } else { "FAILED" })
        .bind(i64::try_from(blocks).unwrap_or(i64::MAX))
        .bind(i64::try_from(rows).unwrap_or(i64::MAX))
        .bind(failure.as_ref().map(|f| json!(f)))
        .execute(tx.conn())
        .await?;
        let audit = self
            .records
            .engine()
            .pipeline()
            .emitter()
            .audit()
            .ok_or("a verification needs the audit queue")?;
        let event = AuditEvent::builder(COMPLETED)
            .actor(kn_audit::Actor::system())
            .target(Some(AuditTarget::new("audit-verifications", id.to_string(), None)))
            .details(&AuditVerificationCompleted {
                verification_id: id,
                status: if ok { "OK" } else { "FAILED" }.to_owned(),
                checked_blocks: blocks,
                checked_rows: rows,
                failure_kind: kind,
            })
            .build()?;
        let pending = vec![kn_audit::enqueue(audit, &mut tx, event).await?];
        job.complete(&mut tx).await?;
        self.records
            .engine()
            .pipeline()
            .emitter()
            .outbox()
            .commit(tx, pending)
            .await?;
        Ok(())
    }
}

impl Handler for Verification {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            let Some(id) = id_of(job) else {
                return match self.records.db().begin_tenant(&job.tenant, job.binding()).await {
                    Ok(mut tx) => match job.complete(&mut tx).await {
                        Ok(()) => tx
                            .commit()
                            .await
                            .map_or(Outcome::Retry("INTERNAL_ERROR".into()), |()| Outcome::Done),
                        Err(_) => Outcome::Retry("INTERNAL_ERROR".into()),
                    },
                    Err(_) => Outcome::Retry("INTERNAL_ERROR".into()),
                };
            };
            match self.run_one(job, id).await {
                Ok(()) => Outcome::Done,
                Err(error) => {
                    tracing::warn!(job = %job.id, error = %error, "audit verification: a run failed");
                    Outcome::Retry("INTERNAL_ERROR".to_owned())
                }
            }
        })
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        tx: &'a mut TenantTx<'db>,
        _why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        Box::pin(async move {
            if let Some(id) = id_of(job) {
                let _ = sqlx::query(
                    "UPDATE audit_verification SET status = 'FAILED', first_failure = $3, completed_at = now() \
                     WHERE tenant_id = $1 AND id = $2 AND status = 'PENDING'",
                )
                .bind(tx.tenant().as_uuid())
                .bind(id)
                .bind(json!({"kind": "error"}))
                .execute(tx.conn())
                .await;
            }
            Ok(())
        })
    }
}
