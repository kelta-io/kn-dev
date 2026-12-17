//! kn-identity's side of the audit log (spec p2/11): its audit queue, what an action stages on it,
//! the pending pass and the NATS subjects it publishes.
//!
//! An action enqueues in its own transaction through [`Staged`], so it never commits without its
//! audit event. The event goes on `identity_audit_queue`, never on `identity.outbox`: a full
//! `KN_AUDIT` then delays audit alone and revocation markers keep flowing. The pending record stays
//! in `identity.audit_pending` until core answers STORED ([`pending`]).

pub mod admission;
pub mod attempt;
pub mod capacity;
pub mod coalesce;
pub mod events;
pub mod links;
pub mod outcome;
pub mod pending;

#[cfg(test)]
pub(crate) mod it;
#[cfg(test)]
mod tests;

use kn_audit::{AuditEvent, AuditQueue, LaneDecided, SecurityLine};
use kn_db::TenantTx;
use kn_outbox::{Outbox, OutboxError, PendingReceipt};

/// The producer named on every event of this service.
pub const PRODUCER: &str = "kn-identity";

/// The subjects kn-identity may publish audit events on (spec p2/11 → Producers; spec p1/05 Q12):
/// exactly its catalog entries' prefixes, never `kn.audit.>`. Installs that scope NATS permissions
/// per service grant these.
pub const PUBLISH_SUBJECTS: [&str; 23] = [
    "kn.audit.*.sign-in.>",
    "kn.audit.*.account.>",
    "kn.audit.*.session.>",
    "kn.audit.*.token.>",
    "kn.audit.*.password.>",
    "kn.audit.*.claim-link.>",
    "kn.audit.*.credential.>",
    "kn.audit.*.service-token.>",
    "kn.audit.*.delegated-token.>",
    // Kn-dev spec p5/01 C28.
    "kn.audit.*.acting-principal-token.>",
    "kn.audit.*.connected-app.>",
    "kn.audit.*.federated-identity.>",
    // Kn-dev spec p10/14 R24.
    "kn.audit.*.federation.>",
    "kn.audit.*.password-reset.>",
    "kn.audit.*.email.>",
    "kn.audit.*.portal-signup.>",
    "kn.audit.*.bot-challenge.>",
    // Kn-dev spec p5/05 C15.
    "kn.audit.*.mfa.>",
    // Kn-dev spec p5/09 C13.
    "kn.audit.*.consent.>",
    // Kn-dev spec p8/03 R24 (`user.signed-out-everywhere` shares the `user` prefix with core's
    // user events).
    "kn.audit.*.device-session.>",
    "kn.audit.*.device-authorization.>",
    "kn.audit.*.user.>",
    // Kn-dev spec p10/14 R58 (`impersonation.started`, `ended`, `refused`, `notice-failed`).
    "kn.audit.*.impersonation.>",
];

/// A new capacity view with nothing known: every tenant is open until the pending pass reads it.
pub fn capacity_view() -> std::sync::Arc<kn_audit::CapacityView> {
    let meter = opentelemetry::global::meter("kn-identity");
    std::sync::Arc::new(kn_audit::CapacityView::new(
        kn_audit::CapacitySettings::default(),
        kn_audit::Metrics::new(&meter),
    ))
}

/// The audit events a transaction wrote: their receipts for the commit, and their `security` lines
/// for after it.
#[derive(Debug, Default)]
pub struct Staged {
    pending: Vec<PendingReceipt>,
    lines: Vec<SecurityLine>,
}

impl Staged {
    /// Nothing staged yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// [`kn_audit::enqueue`]: the lane check, the member count, the queue row and the pending record
    /// in `tx`. An error must roll the action back.
    ///
    /// # Errors
    ///
    /// A closed lane, the member limit, or a storage failure.
    pub async fn enqueue(
        &mut self,
        queue: &AuditQueue,
        tx: &mut TenantTx<'_>,
        event: AuditEvent,
    ) -> kn_audit::Result<()> {
        let line = event.security_line();
        self.pending.push(kn_audit::enqueue(queue, tx, event).await?);
        self.lines.push(line);
        Ok(())
    }

    /// [`kn_audit::enqueue_decided`]: an attempt's outcome write and the window closer, whose lane
    /// was decided already.
    ///
    /// # Errors
    ///
    /// A storage failure.
    pub async fn enqueue_decided(
        &mut self,
        queue: &AuditQueue,
        tx: &mut TenantTx<'_>,
        event: AuditEvent,
        decided: LaneDecided,
    ) -> kn_audit::Result<()> {
        let line = event.security_line();
        self.pending
            .push(kn_audit::enqueue_decided(queue, tx, event, decided).await?);
        self.lines.push(line);
        Ok(())
    }

    /// Whether nothing was staged.
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Adds what `other` staged in the same transaction.
    pub fn extend(&mut self, other: Staged) {
        self.pending.extend(other.pending);
        self.lines.extend(other.lines);
    }

    /// Commits `tx`, wakes the audit relay, then writes the `security` lines.
    ///
    /// # Errors
    ///
    /// The commit failed: nothing happened.
    pub async fn commit(self, queue: &AuditQueue, tx: TenantTx<'_>) -> Result<(), OutboxError> {
        queue.outbox().commit(tx, self.pending).await?;
        write_lines(&self.lines);
        Ok(())
    }

    /// Commits `tx`, which also wrote `ordinary` on `outbox`, waking both relays, then writes the
    /// `security` lines.
    ///
    /// # Errors
    ///
    /// The commit failed: nothing happened.
    pub async fn commit_with(
        self,
        queue: &AuditQueue,
        outbox: &Outbox,
        ordinary: Vec<PendingReceipt>,
        tx: TenantTx<'_>,
    ) -> Result<(), OutboxError> {
        Outbox::commit_all(tx, vec![(outbox, ordinary), (queue.outbox(), self.pending)]).await?;
        write_lines(&self.lines);
        Ok(())
    }
}

fn write_lines(lines: &[SecurityLine]) {
    for line in lines {
        line.write();
    }
}
