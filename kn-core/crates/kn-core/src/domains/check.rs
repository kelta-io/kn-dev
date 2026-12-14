//! One check of a domain's proof (R10–R14), shared by the check route and the scheduled job.
//!
//! No transaction is open while DNS answers:
//!
//! 1. the row is read (the route has already throttled it, R11);
//! 2. the TXT records are read through every resolver, bounded by R10's deadline; when another
//!    domain holds the host under another record name, that name is read too;
//! 3. a match runs the claim (R12) in its own `PlatformTx` (`domain claim`), with its
//!    `ConfigChanged`; a takeover queues `core.custom-host-released` in the loser's `TenantTx`;
//! 4. a lapse releases the host first (`custom-host release`, R14);
//! 5. the row, its check and its audit event are written in the tenant's `TenantTx`.

use core_events::ConfigChange;
use core_metadata::audit;
use core_outbox::Emitter;
use core_tenancy::domains::claim::{self, Claimant, Claimed, Holding};
use core_tenancy::domains::proof::{self, LapseReason, Outcome, Seen, Status, Step};
use jiff::Timestamp;
use kn_audit::details::{OrgNodeDomainLapsed, OrgNodeDomainVerified};
use kn_audit::{Actor as AuditActor, AuditEvent, Target};
use kn_db::{Db, TenantId, TenantScope, TenantTx};
use kn_outbox::PendingReceipt;
use serde::Serialize;
use uuid::Uuid;

use super::{Domains, TARGET, changed, release, store};

/// What one check did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    /// The `org-node-domain-checks` row.
    pub id: Uuid,
    /// The result (R10).
    pub outcome: Outcome,
    /// When it ran.
    pub checked_at: Timestamp,
    /// The record name read.
    pub record_name: String,
}

/// A check that could not finish.
pub type CheckError = Box<dyn std::error::Error + Send + Sync>;

fn need<T>(value: Option<T>, what: &str) -> Result<T, CheckError> {
    value.ok_or_else(|| format!("the domain check needs {what}").into())
}

/// One security audit event of a domain (R36), as the system.
pub(crate) async fn audit_event<D: Serialize>(
    emitter: &Emitter,
    tx: &mut TenantTx<'_>,
    event_type: &str,
    id: Uuid,
    host: &str,
    details: &D,
) -> Result<PendingReceipt, CheckError> {
    let queue = need(emitter.audit(), "the audit queue")?;
    let event = AuditEvent::builder(event_type)
        .actor(AuditActor::system())
        .target(Some(Target::new(TARGET, id.to_string(), Some(host.to_owned()))))
        .details(details)
        .build()?;
    Ok(kn_audit::enqueue(queue, tx, event).await.map_err(audit::refused)?)
}

/// The resolver answers a check reads: its own name, and the holder's when that differs.
struct Answers {
    own: Seen,
    holder: Option<(String, Seen)>,
}

impl Answers {
    /// Whether `holding`'s proof is present in what was read. A holder whose name was not read
    /// (it changed under the claim's lock) counts as present: the claim never moves a host on
    /// what it did not see.
    fn holder_present(&self, holding: &Holding, own_name: &str) -> bool {
        if holding.record_name == own_name {
            return self.own.has(&holding.record_value) || matches!(self.own, Seen::Error);
        }
        match &self.holder {
            Some((name, seen)) if *name == holding.record_name => {
                seen.has(&holding.record_value) || matches!(seen, Seen::Error)
            }
            _ => true,
        }
    }
}

/// Runs one check of `id` in `scope` (`by` the user who asked, `None` for the job). `None` when
/// the row is gone.
pub async fn run(
    domains: &Domains,
    emitter: &Emitter,
    scope: &TenantScope,
    id: Uuid,
    by: Option<Uuid>,
) -> Result<Option<Checked>, CheckError> {
    let db = need(domains.db(), "the database")?;
    // 1.
    let mut tx = db
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:domains/check"))
        .await?;
    let Some(row) = store::get(&mut tx, id, false).await? else {
        tx.rollback().await?;
        return Ok(None);
    };
    tx.commit().await?;
    let tenant = scope.id();
    let value = proof::record_value(&row.token);
    // 2.
    let answers = read(domains, db, &row).await?;
    let matched = answers.own.has(&value);
    let now = Timestamp::now();
    let clocks = domains.clocks();
    let reserved = domains.reserved().refuses(&row.host);
    let mut pending: Vec<PendingReceipt> = Vec::new();
    // 3.
    let outcome = match (&answers.own, matched) {
        (Seen::Error, _) => Outcome::DnsError,
        (_, false) => Outcome::RecordMissing,
        // R2 again: a reserved host is never claimed; the platform holds it.
        (_, true) if reserved => Outcome::InUse,
        (_, true) => claim_host(domains, db, emitter, tenant, &row, &answers, now).await?,
    };
    let step = match (row.status(), reserved) {
        (Status::Active, true) => Step::Lapse(LapseReason::Reserved),
        _ => proof::after_check(&row.clock(), outcome, now, &clocks),
    };
    // 4.
    if let Step::Lapse(_) = step {
        release(db, emitter, tenant, id).await?;
    }
    // 5.
    let mut tx = db
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:domains/check"))
        .await?;
    if store::get(&mut tx, id, true).await?.is_none() {
        tx.rollback().await?;
        return Ok(None);
    }
    let proof_missing_since = match step {
        Step::Keep { proof_missing_since } => proof_missing_since,
        Step::Activate | Step::Lapse(_) => None,
    };
    store::checked(&mut tx, id, outcome, now, proof_missing_since).await?;
    match step {
        Step::Activate => {
            if store::activate(&mut tx, id).await? {
                domains.order_certificate(&mut tx, id).await?;
                let generation = generation_of(db, tenant, id).await?.unwrap_or(0);
                let details = OrgNodeDomainVerified {
                    host: row.host.clone(),
                    generation,
                };
                pending.push(audit_event(emitter, &mut tx, "org-node-domain.verified", id, &row.host, &details).await?);
            }
        }
        Step::Lapse(reason) => {
            if store::lapse(&mut tx, id, reason).await? {
                let details = OrgNodeDomainLapsed {
                    host: row.host.clone(),
                    reason: reason.as_str().to_owned(),
                };
                pending.push(audit_event(emitter, &mut tx, "org-node-domain.lapsed", id, &row.host, &details).await?);
            }
        }
        Step::Keep { .. } => {}
    }
    let check = Uuid::now_v7();
    let checked = store::CheckRow {
        id: check,
        domain: id,
        outcome,
        at: now,
        record_name: &row.record_name,
        by,
    };
    store::record_check(&mut tx, &checked, domains.history()).await?;
    emitter.outbox().commit(tx, pending).await?;
    Ok(Some(Checked {
        id: check,
        outcome,
        checked_at: now,
        record_name: row.record_name.clone(),
    }))
}

/// Step 2: the row's own record name, and the current holder's when it holds another name.
async fn read(domains: &Domains, db: &Db, row: &store::Row) -> Result<Answers, CheckError> {
    let lookup = match domains.lookup() {
        Ok(lookup) => lookup,
        Err(problem) => {
            tracing::warn!(problem, "domains: no usable resolver");
            return Ok(Answers {
                own: Seen::Error,
                holder: None,
            });
        }
    };
    let own = proof::read(&lookup, &row.record_name).await;
    let mut tx = db.begin_platform(claim::REGISTRY).await?;
    let holder = claim::holder(&mut tx, &row.host).await?;
    tx.commit().await?;
    let holder = match holder {
        Some(h) if h.domain_id != row.id && h.record_name != row.record_name => {
            let seen = proof::read(&lookup, &h.record_name).await;
            Some((h.record_name, seen))
        }
        _ => None,
    };
    Ok(Answers { own, holder })
}

/// Step 3: the claim (R12) and its events.
async fn claim_host(
    domains: &Domains,
    db: &Db,
    emitter: &Emitter,
    tenant: TenantId,
    row: &store::Row,
    answers: &Answers,
    now: Timestamp,
) -> Result<Outcome, CheckError> {
    let claimant = Claimant {
        host: row.host.clone(),
        tenant,
        domain: row.id,
        node: row.org_node_id,
        record_name: row.record_name.clone(),
        record_value: proof::record_value(&row.token),
    };
    let mut tx = db.begin_platform(claim::CLAIM).await?;
    let claimed = claim::claim(
        &mut tx,
        &claimant,
        |holding| answers.holder_present(holding, &row.record_name),
        domains.confirm(),
        now,
    )
    .await?;
    let mut pending = Vec::new();
    let outcome = match &claimed {
        Claimed::Verified { holding, replaced } => {
            let change = if replaced.is_some() || holding.domain_id == row.id {
                ConfigChange::Updated
            } else {
                ConfigChange::Created
            };
            pending.push(changed(emitter, &mut tx, row.id, change).await?);
            if let Some(old) = replaced {
                pending.push(changed(emitter, &mut tx, old.domain_id, ConfigChange::Deleted).await?);
            }
            Outcome::Verified
        }
        Claimed::InUse => Outcome::InUse,
        Claimed::TakeoverPending => Outcome::TakeoverPending,
    };
    emitter.outbox().commit_platform(tx, pending).await?;
    if let Claimed::Verified {
        replaced: Some(old), ..
    } = claimed
    {
        // R12: the loser lapses in its own tenant's transaction, through its job; the scheduled
        // job's reconcile is the backstop if this enqueue never happens.
        super::jobs::enqueue_released(domains, db, &old).await?;
    }
    Ok(outcome)
}

/// The generation `id` holds now, for the audit.
async fn generation_of(db: &Db, tenant: TenantId, id: Uuid) -> Result<Option<i64>, CheckError> {
    let mut tx = db.begin_platform(claim::REGISTRY).await?;
    let holding = claim::held_by(&mut tx, tenant, id).await?;
    tx.commit().await?;
    Ok(holding.map(|h| h.generation))
}
