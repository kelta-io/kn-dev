//! The domains' jobs: the type `core.domain-checks` (R12–R14), one run per tenant in that
//! tenant's `TenantTx`s (rule 4; it also walks kn-dev spec p9/09's email domains, R9), and the queue kind `core.custom-host-released` (R12: a
//! takeover's loser lapses in its own tenant).

use std::collections::BTreeMap;
use std::sync::Arc;

use core_jobs::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
use core_outbox::Emitter;
use core_tenancy::domains::claim::{self, Holding};
use core_tenancy::domains::proof::{self, Due, LapseReason, Status};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use jiff::Timestamp;
use kn_audit::details::{OrgNodeDomainExpired, OrgNodeDomainLapsed, OrgNodeDomainVerified};
use kn_db::{Db, TenantScope, TenantTx};
use kn_jobs::{GiveUp, Handler, Job, JobQueue, NewJob, Outcome};
use serde_json::json;
use uuid::Uuid;

use super::check::{self, CheckError, audit_event};
use super::{Domains, move_holding, release, store};

/// The job type (R13), seeded in `records/job-types.json` and scheduled in
/// `records/scheduled-jobs.json`.
pub const CHECKS_TYPE: &str = "core.domain-checks";
/// The queue kind a takeover enqueues for the loser's tenant (R12).
pub const RELEASED_KIND: &str = "core.custom-host-released";
/// The rows one run reads per page.
const PAGE: i64 = 200;
/// The pages one run walks.
const PAGES: usize = 50;

/// Queues the loser's lapse in its own tenant (R12). A tenant the registry does not know is left
/// to R13's reconcile.
pub(crate) async fn enqueue_released(domains: &Domains, db: &Db, old: &Holding) -> Result<(), CheckError> {
    let Some(scope) = domains.scope_of(old.tenant_id) else {
        tracing::warn!(domain = %old.domain_id, "domains: the taken-over tenant is not in the registry");
        return Ok(());
    };
    let mut tx = db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-core:domains/released"))
        .await?;
    // Kn-dev spec p9/06 R1: platform upkeep, a system context at the root.
    let system = kn_jobs::NodeContext::system(tx.tenant(), "core.domains.released");
    JobQueue::core()
        .enqueue(
            &mut tx,
            &system,
            NewJob::new(RELEASED_KIND, json!({ "domainId": old.domain_id })),
        )
        .await?;
    tx.commit().await?;
    Ok(())
}

/// The scheduled job's handler.
pub struct DomainChecks {
    domains: Domains,
    emitter: Emitter,
}

impl DomainChecks {
    /// The handler over the domains' state and the emitter (which carries the audit queue).
    pub fn new(domains: Domains, emitter: Emitter) -> Arc<Self> {
        Arc::new(Self { domains, emitter })
    }

    /// One tenant's run: `{checked, expired, reconciled}`.
    pub async fn sweep(&self, scope: &TenantScope) -> Result<(u64, u64, u64), CheckError> {
        let (mut checked, mut expired, mut reconciled) = (0_u64, 0_u64, 0_u64);
        // R37: a suspended tenant's jobs check, order and renew nothing.
        if !self.domains.routable(scope.id()) {
            return Ok((0, 0, 0));
        }
        let db = self.domains.db().ok_or("the domain checks need the database")?;
        let clocks = self.domains.clocks();
        let mut tx = db.begin_platform(claim::REGISTRY).await?;
        let holdings: BTreeMap<Uuid, Holding> = claim::holdings_of(&mut tx, scope.id())
            .await?
            .into_iter()
            .map(|h| (h.domain_id, h))
            .collect();
        tx.commit().await?;
        let mut after = None;
        for _ in 0..PAGES {
            let mut tx = db
                .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:domains/jobs"))
                .await?;
            let rows = store::page(&mut tx, after, PAGE).await?;
            tx.commit().await?;
            let Some(last) = rows.last() else { break };
            after = Some(last.id);
            let full = i64::try_from(rows.len()).unwrap_or(0) >= PAGE;
            for row in rows {
                let held = holdings.get(&row.id);
                if self.reconcile(scope, &row, held).await? {
                    reconciled += 1;
                    continue;
                }
                match proof::due(&row.clock(), Timestamp::now(), &clocks) {
                    Due::Wait => {}
                    Due::Expire => {
                        self.expire(scope, &row).await?;
                        expired += 1;
                    }
                    Due::Check => {
                        if check::run(&self.domains, &self.emitter, scope, row.id, None)
                            .await?
                            .is_some()
                        {
                            checked += 1;
                        }
                    }
                }
            }
            if !full {
                break;
            }
        }
        // Kn-dev spec p9/09 R9: the same run checks the tenant's email domains.
        let (email_checked, email_expired) =
            crate::email_domains::jobs::sweep(&self.domains, &self.emitter, scope).await?;
        checked += email_checked;
        expired += email_expired;
        Ok((checked, expired, reconciled))
    }

    /// R12: a row's `status` follows `custom_host`; a holding whose node differs follows the row
    /// (a crash between R5's two transactions). `true` when it changed something.
    async fn reconcile(
        &self,
        scope: &TenantScope,
        row: &store::Row,
        held: Option<&Holding>,
    ) -> Result<bool, CheckError> {
        let db = self.domains.db().ok_or("the domain checks need the database")?;
        match (row.status(), held) {
            (Status::Active, None) => {
                lapse(db, &self.emitter, scope, row.id, LapseReason::TakenOver).await?;
                Ok(true)
            }
            (Status::Pending | Status::Lapsed, Some(holding)) => {
                let mut tx = db
                    .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:domains/jobs"))
                    .await?;
                let mut pending = Vec::new();
                if store::activate(&mut tx, row.id).await? {
                    self.domains.order_certificate(&mut tx, row.id).await?;
                    let details = OrgNodeDomainVerified {
                        host: row.host.clone(),
                        generation: holding.generation,
                    };
                    pending.push(
                        audit_event(
                            &self.emitter,
                            &mut tx,
                            "org-node-domain.verified",
                            row.id,
                            &row.host,
                            &details,
                        )
                        .await?,
                    );
                }
                self.emitter.outbox().commit(tx, pending).await?;
                Ok(true)
            }
            (_, Some(holding)) if holding.org_node_id != row.org_node_id => {
                move_holding(db, &self.emitter, scope.id(), row.id, row.org_node_id).await?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// R13, R14: an old `PENDING` or `LAPSED` row goes, its host released first.
    async fn expire(&self, scope: &TenantScope, row: &store::Row) -> Result<(), CheckError> {
        let db = self.domains.db().ok_or("the domain checks need the database")?;
        release(db, &self.emitter, scope.id(), row.id).await?;
        let mut tx = db
            .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:domains/jobs"))
            .await?;
        let mut pending = Vec::new();
        if store::delete(&mut tx, row.id).await? {
            let details = OrgNodeDomainExpired {
                host: row.host.clone(),
                status: row.status.clone(),
            };
            pending.push(
                audit_event(
                    &self.emitter,
                    &mut tx,
                    "org-node-domain.expired",
                    row.id,
                    &row.host,
                    &details,
                )
                .await?,
            );
        }
        self.emitter.outbox().commit(tx, pending).await?;
        Ok(())
    }
}

/// `id` becomes `LAPSED` with `reason` in its tenant's `TenantTx`, audited once; the host is
/// released first when the row still holds it.
pub(crate) async fn lapse(
    db: &Db,
    emitter: &Emitter,
    scope: &TenantScope,
    id: Uuid,
    reason: LapseReason,
) -> Result<bool, CheckError> {
    release(db, emitter, scope.id(), id).await?;
    let mut tx = db
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:domains/jobs"))
        .await?;
    let lapsed = lapse_in(emitter, &mut tx, id, reason).await?;
    match lapsed {
        Some(pending) => {
            emitter.outbox().commit(tx, vec![pending]).await?;
            Ok(true)
        }
        None => {
            tx.commit().await?;
            Ok(false)
        }
    }
}

/// The lapse's row write and audit in `tx`; `None` when the row was gone or already lapsed.
async fn lapse_in(
    emitter: &Emitter,
    tx: &mut TenantTx<'_>,
    id: Uuid,
    reason: LapseReason,
) -> Result<Option<kn_outbox::PendingReceipt>, CheckError> {
    let Some(row) = store::get(tx, id, true).await? else {
        return Ok(None);
    };
    if !store::lapse(tx, id, reason).await? {
        return Ok(None);
    }
    let details = OrgNodeDomainLapsed {
        host: row.host.clone(),
        reason: reason.as_str().to_owned(),
    };
    Ok(Some(
        audit_event(emitter, tx, "org-node-domain.lapsed", id, &row.host, &details).await?,
    ))
}

impl TypeHandler for DomainChecks {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        async move {
            let (checked, expired, reconciled) = self
                .sweep(run.tenant)
                .await
                .map_err(|e| TypeFailure::Transient(format!("domain checks: {e}")))?;
            Ok(TypeOutput {
                output: json!({ "checked": checked, "expired": expired, "reconciled": reconciled }),
                dry_run: None,
            })
        }
        .boxed()
    }
}

/// The queue handler of [`RELEASED_KIND`]: the loser's row lapses (`taken-over`) unless it holds
/// its host again, audited to the loser's log only (R36).
pub struct Released {
    domains: Domains,
    emitter: Emitter,
}

impl std::fmt::Debug for Released {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Released").finish_non_exhaustive()
    }
}

impl Released {
    /// The handler over the domains' state and the emitter.
    pub fn new(domains: Domains, emitter: Emitter) -> Arc<Self> {
        Arc::new(Self { domains, emitter })
    }

    async fn attempt(&self, job: &Job) -> Result<(), CheckError> {
        let db = self.domains.db().ok_or("the released job needs the database")?;
        let domain = job
            .payload
            .get("domainId")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok());
        let holds = match domain {
            Some(domain) => {
                let mut ptx = db.begin_platform(claim::REGISTRY).await?;
                let held = claim::held_by(&mut ptx, job.tenant.id(), domain).await?;
                ptx.commit().await?;
                held.is_some()
            }
            None => true,
        };
        let mut tx = db
            .begin_tenant(&job.tenant, kn_db::NodeBinding::root("kn-core:domains/released"))
            .await?;
        let pending = match (domain, holds) {
            (Some(domain), false) => lapse_in(&self.emitter, &mut tx, domain, LapseReason::TakenOver).await?,
            _ => None,
        };
        job.complete(&mut tx).await?;
        self.emitter.outbox().commit(tx, pending.into_iter().collect()).await?;
        Ok(())
    }
}

impl Handler for Released {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            match self.attempt(job).await {
                Ok(()) => Outcome::Done,
                Err(error) => {
                    tracing::warn!(job = %job.id, error = %error, "custom-host released: an attempt failed");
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
        // R13's reconcile lapses the row at the tenant's next run.
        Box::pin(async move {
            tracing::warn!(job = %job.id, why = ?why, "custom-host released: the queue gave up");
            Ok(())
        })
    }
}
