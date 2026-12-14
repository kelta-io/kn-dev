//! One check of an email domain's proof (R9, R10), shared by the check route and the scheduled
//! job. Every step is in the tenant's own `TenantTx`; no transaction is open while DNS answers:
//!
//! 1. the row is read (the route has already throttled it);
//! 2. the TXT records at its record name are read through every resolver, bounded by p9/10 R10's
//!    deadline;
//! 3. the row, its check and its audit event are written: `VERIFIED` makes the row `ACTIVE`
//!    (R10: no holder, no claim), a missing proof runs p9/10 R14's grace, and a domain that became
//!    reserved lapses (`reserved`) or, still `PENDING`, never activates.

use core_outbox::Emitter;
use core_tenancy::domains::proof::{self, LapseReason, Outcome, Seen, Status, Step};
use jiff::Timestamp;
use kn_audit::details::{OrgNodeEmailDomainLapsed, OrgNodeEmailDomainVerified};
use kn_audit::{Actor as AuditActor, AuditEvent, Target};
use kn_db::{TenantScope, TenantTx};
use kn_outbox::PendingReceipt;
use serde::Serialize;
use uuid::Uuid;

pub use crate::domains::check::{CheckError, Checked};

use super::{TARGET, store};
use crate::domains::Domains;

fn need<T>(value: Option<T>, what: &str) -> Result<T, CheckError> {
    value.ok_or_else(|| format!("the email domain check needs {what}").into())
}

/// One security audit event of an email domain (R32), as the system.
pub(crate) async fn audit_event<D: Serialize>(
    emitter: &Emitter,
    tx: &mut TenantTx<'_>,
    event_type: &str,
    id: Uuid,
    domain: &str,
    details: &D,
) -> Result<PendingReceipt, CheckError> {
    let queue = need(emitter.audit(), "the audit queue")?;
    let event = AuditEvent::builder(event_type)
        .actor(AuditActor::system())
        .target(Some(Target::new(TARGET, id.to_string(), Some(domain.to_owned()))))
        .details(details)
        .build()?;
    Ok(kn_audit::enqueue(queue, tx, event)
        .await
        .map_err(core_metadata::audit::refused)?)
}

/// What a check decides: the outcome to record and the step to take (R9, R10).
pub(crate) fn decide(
    row: &store::Row,
    seen: &Seen,
    reserved: bool,
    now: Timestamp,
    domains: &Domains,
) -> (Outcome, Step) {
    let outcome = match seen {
        Seen::Error => Outcome::DnsError,
        seen if seen.has(&proof::record_value(&row.token)) => Outcome::Verified,
        _ => Outcome::RecordMissing,
    };
    let step = match (row.status(), reserved) {
        // p9/10 R2 again: a reserved domain is never active.
        (Status::Active, true) => Step::Lapse(LapseReason::Reserved),
        (_, true) => Step::Keep {
            proof_missing_since: None,
        },
        _ => proof::after_check(&row.clock(), outcome, now, &domains.clocks()),
    };
    (outcome, step)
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
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:email-domains/check"))
        .await?;
    let Some(row) = store::get(&mut tx, id, false).await? else {
        tx.rollback().await?;
        return Ok(None);
    };
    tx.commit().await?;
    // 2.
    let seen = match domains.lookup() {
        Ok(lookup) => proof::read(&lookup, &row.record_name).await,
        Err(problem) => {
            tracing::warn!(problem, "email domains: no usable resolver");
            Seen::Error
        }
    };
    let now = Timestamp::now();
    let reserved = domains.reserved().refuses(&row.domain);
    let (outcome, step) = decide(&row, &seen, reserved, now, domains);
    // 3.
    let mut tx = db
        .begin_tenant(scope, kn_db::NodeBinding::root("kn-core:email-domains/check"))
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
    let mut pending: Vec<PendingReceipt> = Vec::new();
    match step {
        Step::Activate => {
            if store::activate(&mut tx, id).await? {
                let details = OrgNodeEmailDomainVerified {
                    domain: row.domain.clone(),
                };
                pending.push(
                    audit_event(
                        emitter,
                        &mut tx,
                        "org-node-email-domain.verified",
                        id,
                        &row.domain,
                        &details,
                    )
                    .await?,
                );
            }
        }
        Step::Lapse(reason) => {
            if store::lapse(&mut tx, id, reason).await? {
                let details = OrgNodeEmailDomainLapsed {
                    domain: row.domain.clone(),
                    reason: reason.as_str().to_owned(),
                };
                pending.push(
                    audit_event(
                        emitter,
                        &mut tx,
                        "org-node-email-domain.lapsed",
                        id,
                        &row.domain,
                        &details,
                    )
                    .await?,
                );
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
