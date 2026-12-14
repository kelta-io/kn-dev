//! Closed ID-only creation candidates plus authoritative Core causal proof. The existing
//! PlatformEvent has no producer claim; catalog ownership/header text cannot prove creation.

use crate::core_client::security::{CreationReceipt, Generation, Initiator, Origin};
use jiff::Timestamp;
use serde::Deserialize;
use uuid::Uuid;

/// A secret-free quarantine reason; no untrusted payload or parser error is retained.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid canonical identity invitation trigger")]
pub struct Invalid;
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Raw {
    schema_version: u8,
    operation_id: Uuid,
    tenant_id: Uuid,
    user_id: Uuid,
    subject_generation: String,
    origin: Origin,
    initiator: Initiator,
}

/// Shape-valid, tenant-bound broker input. This is not issuance authority; only the matching
/// authoritative immutable Core creation receipt can turn it into a verified Trigger.
#[derive(Debug)]
pub struct Candidate {
    operation: Uuid,
    tenant: Uuid,
    user: Uuid,
    generation: Generation,
    origin: Origin,
    initiator: Initiator,
}
impl Candidate {
    /// Parses the closed ID-only body and checks event/envelope/header/subject tenant binding.
    /// It intentionally infers no cryptographic producer identity from these fields.
    pub fn parse(
        bytes: &[u8],
        limit: usize,
        event_type: &str,
        envelope_tenant: Uuid,
        header_tenant: Uuid,
        subject: &str,
    ) -> Result<Self, Invalid> {
        if bytes.len() > limit || event_type != "identity.invitation-requested" {
            return Err(Invalid);
        }
        let raw: Raw = serde_json::from_slice(bytes).map_err(|_| Invalid)?;
        if raw.schema_version != 1
            || raw.operation_id.is_nil()
            || raw.tenant_id.is_nil()
            || raw.user_id.is_nil()
            || raw.tenant_id != envelope_tenant
            || raw.tenant_id != header_tenant
            || subject != format!("kn.identity.invitation-requested.{}", raw.tenant_id)
            || !raw.initiator.valid()
        {
            return Err(Invalid);
        }
        let generation = Generation::parse(&raw.subject_generation, raw.tenant_id, raw.user_id).map_err(|_| Invalid)?;
        Ok(Self {
            operation: raw.operation_id,
            tenant: raw.tenant_id,
            user: raw.user_id,
            generation,
            origin: raw.origin,
            initiator: raw.initiator,
        })
    }
    /// Lookup identity; possession confers no authority.
    pub fn operation(&self) -> Uuid {
        self.operation
    }
    /// Lookup target tenant, already checked against every event transport identity.
    pub fn tenant(&self) -> Uuid {
        self.tenant
    }
    /// Lookup target user; Core returns no receipt for a mismatched tuple.
    pub fn user(&self) -> Uuid {
        self.user
    }
    /// The claimed origin: which receipt core is asked for (a node invitation's is its own row).
    pub fn origin(&self) -> Origin {
        self.origin
    }
    /// Consumes the candidate and authenticated Core receipt only when every causal source
    /// identity/provenance member matches. Freshness is checked again at B after lock waits.
    pub fn verify(self, receipt: CreationReceipt) -> Result<Trigger, Invalid> {
        if !receipt.matches(
            self.tenant,
            self.user,
            self.operation,
            self.generation.as_str(),
            self.origin,
            &self.initiator,
        ) {
            return Err(Invalid);
        }
        Ok(Trigger {
            candidate: self,
            receipt,
        })
    }
}
/// Nonserializable automatic authority for one exact committed creation. No arbitrary JSON,
/// claimed producer/header or ordinary subject observation can construct this type.
#[derive(Debug)]
pub struct Trigger {
    candidate: Candidate,
    receipt: CreationReceipt,
}
impl Trigger {
    /// Narrows final transaction/commit to this exact source receipt's remaining lease and
    /// original request budget, using an anchor preceding the fresh DB-clock query.
    pub fn bind_deadline(
        &self,
        tx: &mut kn_db::TenantTx<'_>,
        now: Timestamp,
        clock_started: tokio::time::Instant,
    ) -> Result<(), Invalid> {
        self.receipt.bind_deadline(tx, now, clock_started).map_err(|_| Invalid)
    }

    /// Core source receipt is still fresh at final B.
    pub fn current(&self, now: Timestamp) -> bool {
        self.receipt.current(now)
    }
    /// Canonical operation/work identity, independent of broker event ID/redelivery.
    pub fn operation(&self) -> Uuid {
        self.candidate.operation
    }
    /// Immutable target tenant.
    pub fn tenant(&self) -> Uuid {
        self.candidate.tenant
    }
    /// Immutable target user.
    pub fn user(&self) -> Uuid {
        self.candidate.user
    }
    /// Exact source-commit subject identity.
    pub fn generation(&self) -> &Generation {
        &self.candidate.generation
    }
    /// Authoritative source creation origin.
    pub fn origin(&self) -> Origin {
        self.candidate.origin
    }
    /// The invited node's name, on a node invitation (kn-dev spec p9/07 R22).
    pub fn node_name(&self) -> Option<&str> {
        self.receipt.node_name()
    }
    /// The invited node a node invitation's mail is branded at, `None` for the root and on any
    /// other trigger (kn-dev spec p9/07 R22, p9/08 R17).
    pub fn invited_node(&self) -> Option<Uuid> {
        self.receipt.invited_node()
    }
    /// Whether a node invitation created its user (kn-dev spec p9/07 R22).
    pub fn created_user(&self) -> bool {
        self.receipt.created_user()
    }
    /// PAT provenance always terminates without credential issuance, before P.
    pub fn pat_origin(&self) -> bool {
        matches!(self.candidate.initiator, Initiator::Pat { .. })
    }
    /// Verified initiating principal, when interactive.
    pub fn actor(&self) -> Option<(Uuid, Uuid)> {
        self.candidate.initiator.actor()
    }
    /// Closed persisted provenance kind.
    pub fn credential_kind(&self) -> &'static str {
        self.candidate.initiator.kind()
    }
    /// Explicit noninteractive producer, never an absent actor interpreted as privilege.
    pub fn trusted_producer(&self) -> Option<&'static str> {
        self.candidate.initiator.producer()
    }
}
