//! Tenant-scoped durable work/intent storage. Helpers require the actual per-user lock;
//! authorization, metadata fencing and current target observations are the operation layer's
//! prerequisites. No helper calls Core/Notify, acquires another connection or commits for it.

use jiff::Timestamp;
use kn_config::Secret;
use kn_db::TenantTx;
use serde_json::Value;
use sqlx::Row as _;
use uuid::Uuid;

use super::crypto::{Envelope, Identity, Purpose};
use super::trigger::Trigger;
use crate::core_client::security::{AutomaticPolicy, Generation};
use crate::store::sql::UserLock;

/// Sanitized durable-store failure. SQL diagnostics may include sealed row content, so the
/// original database error is deliberately never retained or serialized here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Storage/transaction failed; rollback is required.
    #[error("identity delivery storage unavailable")]
    Database,
    /// The same canonical creation has conflicting immutable identities/provenance.
    #[error("conflicting canonical identity work")]
    Integrity,
    /// Stored state has an invalid closed value, binding or range.
    #[error("invalid durable identity delivery state")]
    Invalid,
}
impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::Database
    }
}

/// The complete durable automatic-decision vocabulary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Waiting for authoritative policy/target facts.
    Pending,
    /// Ordinary setting was admitted false.
    SuppressedAutoDisabled,
    /// Current target/provenance cannot receive a credential.
    SuppressedIneligible,
    /// Source creation has been superseded/changed.
    Superseded,
    /// One atomic link/intent/outbox decision committed.
    IntentCommitted,
}
impl Decision {
    /// Canonical persisted/public name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::SuppressedAutoDisabled => "SUPPRESSED_AUTO_DISABLED",
            Self::SuppressedIneligible => "SUPPRESSED_INELIGIBLE",
            Self::Superseded => "SUPERSEDED",
            Self::IntentCommitted => "INTENT_COMMITTED",
        }
    }
    fn parse(value: &str) -> Result<Self, Error> {
        match value {
            "PENDING" => Ok(Self::Pending),
            "SUPPRESSED_AUTO_DISABLED" => Ok(Self::SuppressedAutoDisabled),
            "SUPPRESSED_INELIGIBLE" => Ok(Self::SuppressedIneligible),
            "SUPERSEDED" => Ok(Self::Superseded),
            "INTENT_COMMITTED" => Ok(Self::IntentCommitted),
            _ => Err(Error::Invalid),
        }
    }
}
/// A closed causal decision reason, never raw dependency errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// Ordinary policy P was false.
    AutoDisabled,
    /// PAT origin is never issuance authority.
    PatOrigin,
    /// Target cannot receive this purpose.
    TargetIneligible,
    /// Source generation changed.
    GenerationChanged,
    /// Credential or newer explicit link already exists.
    AlreadyClaimed,
    /// Stronger target protection requires stronger origin.
    ProtectedTarget,
    /// The source/capability expired.
    Expired,
}
impl Reason {
    fn parse(value: &str) -> Result<Self, Error> {
        match value {
            "AUTO_DISABLED" => Ok(Self::AutoDisabled),
            "PAT_ORIGIN" => Ok(Self::PatOrigin),
            "TARGET_INELIGIBLE" => Ok(Self::TargetIneligible),
            "GENERATION_CHANGED" => Ok(Self::GenerationChanged),
            "ALREADY_CLAIMED" => Ok(Self::AlreadyClaimed),
            "PROTECTED_TARGET" => Ok(Self::ProtectedTarget),
            "EXPIRED" => Ok(Self::Expired),
            _ => Err(Error::Invalid),
        }
    }
    /// Canonical public reason.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AutoDisabled => "AUTO_DISABLED",
            Self::PatOrigin => "PAT_ORIGIN",
            Self::TargetIneligible => "TARGET_INELIGIBLE",
            Self::GenerationChanged => "GENERATION_CHANGED",
            Self::AlreadyClaimed => "ALREADY_CLAIMED",
            Self::ProtectedTarget => "PROTECTED_TARGET",
            Self::Expired => "EXPIRED",
        }
    }
}

/// A secret-free work projection; delivery is read separately from its linked intent.
#[derive(Debug)]
pub struct Work {
    /// Canonical work UUID.
    pub id: Uuid,
    /// Target tenant UUID.
    pub tenant: Uuid,
    /// Target user UUID.
    pub user: Uuid,
    /// Original committed creation tuple.
    pub expected: Generation,
    /// Actual decided tuple; absent for pending/deleted superseded target.
    pub decided: Option<Generation>,
    /// Monotone JSON-safe revision.
    pub revision: i64,
    /// Actual durable decision.
    pub decision: Decision,
    /// Closed reason when terminal suppression/supersession.
    pub reason: Option<Reason>,
    /// Immutable actual admitted policy evidence, not authority.
    pub policy: Option<Value>,
    /// Exactly one intent when committed.
    pub intent: Option<Uuid>,
    /// Conservative immutable protection floor.
    pub protected: bool,
    /// Persisted origin.
    pub origin: String,
    /// Persisted credential provenance.
    pub credential_kind: String,
    /// Persisted initiating tenant/user.
    pub actor: Option<(Uuid, Uuid)>,
    /// Explicit noninteractive producer.
    pub producer: Option<String>,
}

fn invalid() -> sqlx::Error {
    sqlx::Error::Protocol("invalid identity delivery state".into())
}
fn lock_user(tx: &TenantTx<'_>, lock: &UserLock, user: Uuid) -> Result<(), Error> {
    lock.check(tx)?;
    if lock.user() != user {
        return Err(Error::Invalid);
    }
    Ok(())
}
const WORK: &str = "SELECT id,tenant_id,user_id,expected_generation,decided_generation,revision,decision,reason,policy_observation,intent_id,protected_at_creation,origin,credential_kind,actor_tenant_id,actor_user_id,producer FROM identity.delivery_work WHERE tenant_id=$1 AND id=$2";

/// Reads one work row only in its pre-authorized exact target tenant. GET callers never call
/// `recognize`; absence remains404 and cannot create work.
pub async fn work(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Work>, Error> {
    let row = sqlx::query(WORK)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    row.map(|row| {
        let tenant = row.try_get("tenant_id")?;
        let user = row.try_get("user_id")?;
        let expected =
            Generation::parse(row.try_get::<&str, _>("expected_generation")?, tenant, user).map_err(|_| invalid())?;
        let decided = row
            .try_get::<Option<&str>, _>("decided_generation")?
            .map(|v| Generation::parse(v, tenant, user).map_err(|_| invalid()))
            .transpose()?;
        let revision: i64 = row.try_get("revision")?;
        if !(1..=9007199254740991).contains(&revision) {
            return Err(invalid());
        }
        let decision = Decision::parse(row.try_get("decision")?).map_err(|_| invalid())?;
        let actor_tenant: Option<Uuid> = row.try_get("actor_tenant_id")?;
        let actor_user: Option<Uuid> = row.try_get("actor_user_id")?;
        let actor = match (actor_tenant, actor_user) {
            (Some(t), Some(u)) => Some((t, u)),
            (None, None) => None,
            _ => return Err(invalid()),
        };
        Ok(Work {
            id: row.try_get("id")?,
            tenant,
            user,
            expected,
            decided,
            revision,
            decision,
            reason: row
                .try_get::<Option<&str>, _>("reason")?
                .map(|value| Reason::parse(value).map_err(|_| invalid()))
                .transpose()?,
            policy: row.try_get("policy_observation")?,
            intent: row.try_get("intent_id")?,
            protected: row.try_get("protected_at_creation")?,
            origin: row.try_get("origin")?,
            credential_kind: row.try_get("credential_kind")?,
            actor,
            producer: row.try_get("producer")?,
        })
    })
    .transpose()
    .map_err(Into::into)
}

/// Durably recognizes the exact source identity before P. Same-operation duplicate delivery
/// returns its previous result; a conflicting canonical tuple is an integrity fault.
pub async fn recognize(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    trigger: &Trigger,
    protected: bool,
) -> Result<Work, Error> {
    lock_user(tx, lock, trigger.user())?;
    let clock_started = tokio::time::Instant::now();
    let now = crate::store::sql::fresh_now(tx).await?;
    if tx.tenant().as_uuid() != trigger.tenant() || !trigger.current(now) {
        return Err(Error::Invalid);
    }
    trigger
        .bind_deadline(tx, now, clock_started)
        .map_err(|_| Error::Invalid)?;
    let actor = trigger.actor();
    sqlx::query("INSERT INTO identity.delivery_work (id,tenant_id,user_id,expected_generation,origin,credential_kind,actor_tenant_id,actor_user_id,producer,protected_at_creation,updated_at) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,clock_timestamp()) ON CONFLICT DO NOTHING")
        .bind(trigger.operation()).bind(trigger.tenant()).bind(trigger.user()).bind(trigger.generation().as_str())
        .bind(trigger.origin().as_str())
        .bind(trigger.credential_kind()).bind(actor.map(|v|v.0)).bind(actor.map(|v|v.1)).bind(trigger.trusted_producer()).bind(protected).execute(tx.conn()).await?;
    let work = work(tx, trigger.operation()).await?.ok_or(Error::Integrity)?;
    let origin = trigger.origin().as_str();
    if work.user != trigger.user()
        || work.expected != *trigger.generation()
        || work.origin != origin
        || work.credential_kind != trigger.credential_kind()
        || work.actor != actor
        || work.producer.as_deref() != trigger.trusted_producer()
    {
        return Err(Error::Integrity);
    }
    Ok(work)
}

/// The immutable terminal result committed by one current, fenced decision.
pub struct FinalDecision<'a> {
    /// Closed terminal decision (PENDING is rejected).
    pub decision: Decision,
    /// Closed suppression/supersession reason.
    pub reason: Option<Reason>,
    /// Actual current B tuple, absent only for a missing/deleted superseded target.
    pub generation: Option<&'a Generation>,
    /// Actual policy P evidence, never caller-supplied booleans.
    pub policy: Option<&'a AutomaticPolicy>,
    /// Exactly one newly committed intent, when applicable.
    pub intent: Option<Uuid>,
}

/// Atomically commits the canonical terminal decision with any link/intent/outbox writes in
/// this same transaction. A replay cannot overwrite an earlier terminal decision.
pub async fn decide(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    trigger: &Trigger,
    result: FinalDecision<'_>,
) -> Result<(), Error> {
    let FinalDecision {
        decision,
        reason,
        generation,
        policy,
        intent,
    } = result;
    lock_user(tx, lock, trigger.user())?;
    let operation = trigger.operation();
    let clock_started = tokio::time::Instant::now();
    let now = crate::store::sql::fresh_now(tx).await?;
    if tx.tenant().as_uuid() != trigger.tenant() || !trigger.current(now) {
        return Err(Error::Invalid);
    }
    trigger
        .bind_deadline(tx, now, clock_started)
        .map_err(|_| Error::Invalid)?;
    let node_invitation = trigger.origin() == crate::core_client::security::Origin::NodeInvitation;
    if decision == Decision::Pending
        || (decision == Decision::IntentCommitted) != intent.is_some()
        || (generation.is_none() && decision != Decision::Superseded)
        || (decision == Decision::SuppressedAutoDisabled && !policy.is_some_and(|policy| !policy.value()))
        // Kn-dev spec p9/07 R22: a node invitation is the request to send and reads no P; an
        // automatic creation commits an intent only under a true P.
        || (node_invitation && policy.is_some())
        || (decision == Decision::IntentCommitted
            && ((!node_invitation && !policy.is_some_and(AutomaticPolicy::value))
                || generation != Some(trigger.generation())))
    {
        return Err(Error::Invalid);
    }
    if let Some(policy) = policy {
        if !policy.current(trigger.tenant(), trigger.origin(), now) {
            return Err(Error::Invalid);
        }
        policy
            .bind_deadline(tx, now, clock_started)
            .map_err(|_| Error::Invalid)?;
    }
    let policy = policy.map(AutomaticPolicy::receipt);
    if let Some(generation) = generation
        && generation.target() != (tx.tenant().as_uuid(), lock.user())
    {
        return Err(Error::Invalid);
    }
    let done=sqlx::query("UPDATE identity.delivery_work SET decision=$4,reason=$5,decided_generation=$6,policy_observation=$7,intent_id=$8,revision=revision+1,updated_at=clock_timestamp() WHERE tenant_id=$1 AND user_id=$2 AND id=$3 AND decision='PENDING' AND ($8::uuid IS NULL OR EXISTS (SELECT 1 FROM identity.delivery_intent i WHERE i.tenant_id=$1 AND i.user_id=$2 AND i.id=$8 AND i.work_id=$3 AND i.subject_generation=$6 AND i.purpose IN ('FIRST_PASSWORD','PORTAL_INVITE','ACCESS_GRANTED')))")
        .bind(tx.tenant().as_uuid()).bind(lock.user()).bind(operation).bind(decision.as_str()).bind(reason.map(Reason::as_str)).bind(generation.map(Generation::as_str)).bind(policy).bind(intent).execute(tx.conn()).await?;
    if done.rows_affected() != 1 {
        return Err(Error::Integrity);
    }
    Ok(())
}

/// Gets/initializes the credential epoch before the credential/link row mutation, under its
/// user lock. Missing history for an existing credential/captured capability is unavailable,
/// never silently reset. Pre-upgrade unfenced/revoked links carry no epoch and are not proof.
pub async fn credential_epoch(tx: &mut TenantTx<'_>, lock: &UserLock) -> Result<i64, Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let epoch: Option<i64> = sqlx::query_scalar(
        "SELECT epoch FROM identity.credential_security WHERE tenant_id=$1 AND user_id=$2 FOR UPDATE",
    )
    .bind(tenant)
    .bind(lock.user())
    .fetch_optional(tx.conn())
    .await?;
    if let Some(epoch) = epoch {
        return if epoch > 0 { Ok(epoch) } else { Err(Error::Invalid) };
    }
    if crate::store::sql::has_credential(tx, lock.user()).await? {
        return Err(Error::Invalid);
    }
    // A captured credential epoch proves this was initialized before. Losing its row must
    // never recreate epoch1 and resurrect an old unclaimed link after an epoch ABA.
    let captured:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM identity.claim_link WHERE tenant_id=$1 AND user_id=$2 AND credential_epoch IS NOT NULL) OR EXISTS(SELECT 1 FROM identity.delivery_intent WHERE tenant_id=$1 AND user_id=$2)")
        .bind(tenant).bind(lock.user()).fetch_one(tx.conn()).await?;
    if captured {
        return Err(Error::Invalid);
    }
    sqlx::query("INSERT INTO identity.credential_security (id,tenant_id,user_id,epoch,updated_at) VALUES ($1,$2,$3,1,clock_timestamp())").bind(Uuid::now_v7()).bind(tenant).bind(lock.user()).execute(tx.conn()).await?;
    Ok(1)
}
/// Advances once for an actual credential establishment/replacement/admin reset. SQL overflow
/// aborts rather than wrapping or resetting; attempt counters and rehash never call it.
pub async fn advance_credential(tx: &mut TenantTx<'_>, lock: &UserLock) -> Result<i64, Error> {
    credential_epoch(tx, lock).await?;
    let epoch=sqlx::query_scalar("UPDATE identity.credential_security SET epoch=CASE WHEN last_mutation_tx=txid_current() THEN epoch ELSE epoch+1 END,last_mutation_tx=txid_current(),updated_at=clock_timestamp() WHERE tenant_id=$1 AND user_id=$2 RETURNING epoch").bind(tx.tenant().as_uuid()).bind(lock.user()).fetch_one(tx.conn()).await?;
    // Every real password/forced-change epoch transition cancels older pending capabilities
    // AND linkless notices atomically, retaining known/ambiguous acceptance evidence.
    sqlx::query("UPDATE identity.delivery_intent SET state='CANCELED',sealed_request=NULL,updated_at=clock_timestamp() WHERE tenant_id=$1 AND user_id=$2 AND credential_epoch<>$3 AND state IN ('PENDING','RETRYING')")
        .bind(tx.tenant().as_uuid()).bind(lock.user()).bind(epoch).execute(tx.conn()).await?;
    Ok(epoch)
}

/// One immutable sealed intent to insert alongside its link/decision/outbox.
pub struct NewIntent<'a> {
    /// Immutable authenticated identity.
    pub identity: Identity,
    /// Canonical work, absent for explicit commands/linkless notices.
    pub work: Option<Uuid>,
    /// Current complete subject tuple.
    pub generation: &'a Generation,
    /// Current separately locked credential epoch.
    pub credential_epoch: i64,
    /// Immutable conservative protection floor.
    pub protected: bool,
    /// Original authenticated Notify request.
    pub envelope: &'a Envelope,
    /// Captured link expiry for credential purposes; no automatic expiry for linkless notices.
    pub expires_at: Option<Timestamp>,
    /// The recipient's default node at queueing, `None` for the root (kn-dev spec p9/08 R17):
    /// the same node the sealed request's `orgNode` names, frozen with the row.
    pub org_node: Option<Uuid>,
}
/// Inserts immutable bytes once; this function never sends a remote request or commits.
pub async fn insert_intent(tx: &mut TenantTx<'_>, lock: &UserLock, new: NewIntent<'_>) -> Result<(), Error> {
    let identity = new.identity;
    lock_user(tx, lock, identity.user())?;
    if identity.tenant() != tx.tenant().as_uuid()
        || new.generation.target() != (identity.tenant(), identity.user())
        || new.credential_epoch <= 0
        || identity.purpose().has_link() != new.expires_at.is_some()
        || new.org_node.is_some_and(|node| node == identity.tenant())
    {
        return Err(Error::Invalid);
    }
    sqlx::query("INSERT INTO identity.delivery_intent (id,tenant_id,user_id,work_id,link_id,purpose,template_key,source,subject_generation,credential_epoch,protected_at_creation,sealed_request,next_attempt_at,expires_at,updated_at,org_node_id) VALUES ($1,$2,$3,$4,$5,$6,$7,'kn-identity',$8,$9,$10,$11,clock_timestamp(),$12::text::timestamptz,clock_timestamp(),$13)")
        .bind(identity.intent()).bind(identity.tenant()).bind(identity.user()).bind(new.work).bind(identity.link()).bind(identity.purpose().as_str()).bind(identity.purpose().template()).bind(new.generation.as_str()).bind(new.credential_epoch).bind(new.protected).bind(new.envelope.bytes()).bind(new.expires_at.map(|value|value.to_string())).bind(new.org_node).execute(tx.conn()).await?;
    Ok(())
}

/// The closed delivery lifecycle, independent of the canonical decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Not yet dispatched.
    Pending,
    /// Retryable/ambiguous dependency outcome.
    Retrying,
    /// Confirmed Notify logical acceptance.
    Accepted,
    /// Capability canceled; ambiguous prior acceptance may remain.
    Canceled,
    /// Original capability expired.
    Expired,
}
impl State {
    /// Canonical persisted/public value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Retrying => "RETRYING",
            Self::Accepted => "ACCEPTED",
            Self::Canceled => "CANCELED",
            Self::Expired => "EXPIRED",
        }
    }
    fn parse(value: &str) -> Result<Self, Error> {
        match value {
            "PENDING" => Ok(Self::Pending),
            "RETRYING" => Ok(Self::Retrying),
            "ACCEPTED" => Ok(Self::Accepted),
            "CANCELED" => Ok(Self::Canceled),
            "EXPIRED" => Ok(Self::Expired),
            _ => Err(Error::Invalid),
        }
    }
}
/// A server-only intent row. Debug recursively redacts its authenticated envelope.
#[derive(Debug)]
pub struct Intent {
    /// Immutable authenticated identity.
    pub identity: Identity,
    /// Canonical work identity if any.
    pub work: Option<Uuid>,
    /// Complete subject tuple captured at issuance.
    pub generation: Generation,
    /// Separate credential epoch.
    pub credential_epoch: i64,
    /// Conservative creation protection floor.
    pub protected: bool,
    /// Server-only immutable bytes; absent only after acceptance/cancellation.
    pub envelope: Option<Envelope>,
    /// Durable delivery lifecycle.
    pub state: State,
    /// Confirmed logical Notify identity, immutable once known.
    pub message: Option<Uuid>,
    /// A prior dispatch might have committed remotely.
    pub acceptance_unknown: bool,
    /// Captured link expiry; linkless notices have no automatic expiry.
    pub expires_at: Option<Timestamp>,
}
/// Reads an intent after taking metadata/user locks; no caller can select another tenant.
pub async fn intent(tx: &mut TenantTx<'_>, lock: &UserLock, id: Uuid, limit: usize) -> Result<Option<Intent>, Error> {
    lock.check(tx)?;
    let row=sqlx::query("SELECT id,user_id,work_id,link_id,purpose,subject_generation,credential_epoch,protected_at_creation,sealed_request,state,message_id,acceptance_unknown,(extract(epoch FROM expires_at)*1000000)::bigint AS expires_micros FROM identity.delivery_intent WHERE tenant_id=$1 AND user_id=$2 AND id=$3 FOR UPDATE")
        .bind(tx.tenant().as_uuid()).bind(lock.user()).bind(id).fetch_optional(tx.conn()).await?;
    row.map(|row| {
        let user = row.try_get("user_id")?;
        let tenant = tx.tenant().as_uuid();
        let purpose = Purpose::parse(row.try_get("purpose")?).map_err(|_| invalid())?;
        let identity =
            Identity::new(tenant, row.try_get("id")?, user, row.try_get("link_id")?, purpose).map_err(|_| invalid())?;
        let generation = Generation::parse(row.try_get("subject_generation")?, tenant, user).map_err(|_| invalid())?;
        let envelope = row
            .try_get::<Option<Vec<u8>>, _>("sealed_request")?
            .map(|v| Envelope::stored(Secret::new(v), limit).map_err(|_| invalid()))
            .transpose()?;
        let expires_at = row
            .try_get::<Option<i64>, _>("expires_micros")?
            .map(Timestamp::from_microsecond)
            .transpose()
            .map_err(|_| invalid())?;
        if purpose.has_link() != expires_at.is_some() {
            return Err(invalid());
        }
        Ok::<Intent, sqlx::Error>(Intent {
            identity,
            work: row.try_get("work_id")?,
            generation,
            credential_epoch: row.try_get("credential_epoch")?,
            protected: row.try_get("protected_at_creation")?,
            envelope,
            state: State::parse(row.try_get("state")?).map_err(|_| invalid())?,
            message: row.try_get("message_id")?,
            acceptance_unknown: row.try_get("acceptance_unknown")?,
            expires_at,
        })
    })
    .transpose()
    .map_err(Into::into)
}
/// Marks possible dispatch before leaving SQL. A paused/crashed worker may overlap another
/// bounded retry; both must send identical bytes/key and Notify deduplicates logical acceptance.
pub async fn dispatching(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    id: Uuid,
    lease: std::time::Duration,
) -> Result<bool, Error> {
    lock.check(tx)?;
    let lease = i64::try_from(lease.as_millis()).map_err(|_| Error::Invalid)?;
    let done=sqlx::query("UPDATE identity.delivery_intent SET acceptance_unknown=true,attempts=attempts+1,next_attempt_at=clock_timestamp()+$4::bigint*interval '1 millisecond',updated_at=clock_timestamp() WHERE tenant_id=$1 AND user_id=$2 AND id=$3 AND state IN ('PENDING','RETRYING') AND next_attempt_at<=clock_timestamp() AND (expires_at IS NULL OR expires_at>clock_timestamp())")
        .bind(tx.tenant().as_uuid()).bind(lock.user()).bind(id).bind(lease).execute(tx.conn()).await?;
    Ok(done.rows_affected() == 1)
}
/// Records confirmed acceptance before erasing bytes. A cancellation race retains the known
/// message identity without reopening the canceled capability or claiming no mail existed.
pub async fn accepted(tx: &mut TenantTx<'_>, lock: &UserLock, id: Uuid, message: Uuid) -> Result<(), Error> {
    lock.check(tx)?;
    if message.is_nil() {
        return Err(Error::Invalid);
    }
    let done=sqlx::query("UPDATE identity.delivery_intent SET message_id=$4,accepted_at=coalesce(accepted_at,clock_timestamp()),state=CASE WHEN state IN ('PENDING','RETRYING') THEN 'ACCEPTED' ELSE state END,acceptance_unknown=false,fault=NULL,updated_at=clock_timestamp() WHERE tenant_id=$1 AND user_id=$2 AND id=$3 AND (message_id IS NULL OR message_id=$4)")
        .bind(tx.tenant().as_uuid()).bind(lock.user()).bind(id).bind(message).execute(tx.conn()).await?;
    if done.rows_affected() != 1 {
        return Err(Error::Integrity);
    }
    Ok(())
}
/// Erases confirmed/terminal ciphertext in a separate transaction after acceptance persistence.
pub async fn erase_confirmed(tx: &mut TenantTx<'_>, lock: &UserLock, id: Uuid) -> Result<(), Error> {
    lock.check(tx)?;
    sqlx::query("UPDATE identity.delivery_intent SET sealed_request=NULL,updated_at=clock_timestamp() WHERE tenant_id=$1 AND user_id=$2 AND id=$3 AND state IN ('ACCEPTED','CANCELED','EXPIRED')").bind(tx.tenant().as_uuid()).bind(lock.user()).bind(id).execute(tx.conn()).await?;
    Ok(())
}
/// Cancels/expires without erasing evidence of possible prior remote acceptance.
pub async fn cancel(tx: &mut TenantTx<'_>, lock: &UserLock, id: Uuid, expired: bool) -> Result<(), Error> {
    lock.check(tx)?;
    sqlx::query("UPDATE identity.delivery_intent SET state=$4,sealed_request=NULL,updated_at=clock_timestamp() WHERE tenant_id=$1 AND user_id=$2 AND id=$3 AND state IN ('PENDING','RETRYING')")
        .bind(tx.tenant().as_uuid()).bind(lock.user()).bind(id).bind(if expired{"EXPIRED"}else{"CANCELED"}).execute(tx.conn()).await?;
    Ok(())
}
/// Schedules a non-destructive retry with a closed fault class; no exception text is persisted.
pub async fn retry(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    id: Uuid,
    decryption: bool,
    delay: std::time::Duration,
) -> Result<(), Error> {
    lock.check(tx)?;
    let delay = i64::try_from(delay.as_millis()).map_err(|_| Error::Invalid)?;
    sqlx::query("UPDATE identity.delivery_intent SET state='RETRYING',fault=$4,next_attempt_at=clock_timestamp()+$5::bigint*interval '1 millisecond',updated_at=clock_timestamp() WHERE tenant_id=$1 AND user_id=$2 AND id=$3 AND state IN ('PENDING','RETRYING')")
        .bind(tx.tenant().as_uuid()).bind(lock.user()).bind(id).bind(if decryption{"DECRYPTION_FAILED"}else{"NOTIFY_UNAVAILABLE"}).bind(delay).execute(tx.conn()).await?;
    Ok(())
}

/// One purpose-bound link whose target/generation/credential epoch were fenced by B.
/// The token hash alone enters SQL; clear token material is owned by the sealed request.
pub struct NewLink<'a> {
    /// Stable link UUID authenticated in the intent AAD.
    pub id: Uuid,
    /// Existing caller/login/expiry metadata, including the SHA-256 token hash.
    pub row: crate::store::sql::NewLink<'a>,
    /// A link purpose: FIRST_PASSWORD, ADMIN_RESET, PASSWORD_RESET, EMAIL_VERIFICATION or a sign-in
    /// purpose (kn-dev spec p5/10).
    pub purpose: Purpose,
    /// Complete current target tuple.
    pub generation: &'a Generation,
    /// Separately fenced credential epoch.
    pub credential_epoch: i64,
    /// A reset link's or a magic link's pending sign-in request (kn-dev spec p5/03 C5, p5/10 C7):
    /// its KV key digest and `sha256(binding)` of its browser cookie, both lower-case hex.
    pub resume: Option<(&'a str, &'a str)>,
    /// A link-code's headless request (kn-dev spec p5/11): only `MAGIC_LINK` and `PORTAL_SIGNUP`
    /// carry one, and `PORTAL_SIGNUP` always does.
    pub headless: Option<Headless<'a>>,
    /// Redeeming the link activates its `PENDING_ACTIVATION` user (kn-dev spec p9/07 R22, decided
    /// 2026-12-13): only a `FIRST_PASSWORD` or `PORTAL_INVITE` link a node invitation minted for
    /// the user it created.
    pub activates: bool,
}

/// The headless request a link-code is redeemed against (kn-dev spec p5/11 → Terms).
#[derive(Clone, Copy, Debug)]
pub struct Headless<'a> {
    /// The portal app.
    pub client_id: &'a str,
    /// One of its registered redirect URIs, exactly.
    pub redirect_uri: &'a str,
    /// The requested scope.
    pub scope: &'a [String],
    /// The app's `state`, echoed in the link's fragment.
    pub state: Option<&'a str>,
    /// The app's `nonce`, put in the ID token.
    pub nonce: Option<&'a str>,
    /// The S256 PKCE challenge.
    pub code_challenge: &'a str,
}
/// Replaces the earlier open link of the new link's class (a credential link or a verification
/// link, kn-dev spec p5/03 C6) and cancels its undelivered intent atomically under the target user
/// lock. Callers commit this alongside the new intent and outbox wake.
pub async fn insert_link(tx: &mut TenantTx<'_>, lock: &UserLock, link: NewLink<'_>) -> Result<Vec<Uuid>, Error> {
    lock_user(tx, lock, link.row.user_id)?;
    if link.id.is_nil()
        || !link.purpose.has_link()
        || link.generation.target() != (tx.tenant().as_uuid(), lock.user())
        || link.credential_epoch <= 0
        || (link.resume.is_some() && !matches!(link.purpose, Purpose::PasswordReset | Purpose::MagicLink))
        || (link.headless.is_some() && !matches!(link.purpose, Purpose::MagicLink | Purpose::PortalSignup))
        || (link.purpose == Purpose::PortalSignup && link.headless.is_none())
        || (link.headless.is_some() && link.resume.is_some())
        || (link.activates
            && (!matches!(link.purpose, Purpose::FirstPassword | Purpose::PortalInvite)
                || link.resume.is_some()
                || link.headless.is_some()))
    {
        return Err(Error::Invalid);
    }
    // An invite needs no credential and an admin reset needs one; a self-service reset sets the
    // password either way, and a verification link or a sign-in link (kn-dev spec p5/10) sets none.
    if matches!(link.purpose, Purpose::FirstPassword | Purpose::AdminReset) {
        let has_credential = crate::store::sql::has_credential(tx, lock.user()).await?;
        if has_credential != (link.purpose == Purpose::AdminReset) {
            return Err(Error::Invalid);
        }
    }
    let verification = link.purpose == Purpose::EmailVerification;
    // Revoke before inserting, respecting the one-open-link-per-class unique index. Row updates
    // and intent cancellation roll back together if any following operation fails.
    let old: Vec<Uuid> = sqlx::query_scalar("UPDATE identity.claim_link SET revoked_at=clock_timestamp(),revoke_reason='superseded',updated_at=clock_timestamp() WHERE tenant_id=$1 AND user_id=$2 AND redeemed_at IS NULL AND revoked_at IS NULL AND (purpose='EMAIL_VERIFICATION')=$3 RETURNING id")
        .bind(tx.tenant().as_uuid()).bind(lock.user()).bind(verification).fetch_all(tx.conn()).await?;
    sqlx::query("UPDATE identity.delivery_intent SET state='CANCELED',sealed_request=NULL,updated_at=clock_timestamp() WHERE tenant_id=$1 AND user_id=$2 AND link_id=ANY($3) AND state IN ('PENDING','RETRYING')")
        .bind(tx.tenant().as_uuid()).bind(lock.user()).bind(&old).execute(tx.conn()).await?;
    sqlx::query("INSERT INTO identity.claim_link (id,tenant_id,user_id,token_hash,login,expires_at,created_by_tenant_id,created_by_user_id,minted_by_platform_admin,purpose,subject_generation,credential_epoch,pending_key,binding_hash,client_id,redirect_uri,scope,state,nonce,code_challenge,activates_user,updated_at) VALUES ($1,$2,$3,$4,$5,$6::text::timestamptz,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,clock_timestamp())")
        .bind(link.id).bind(tx.tenant().as_uuid()).bind(lock.user()).bind(&link.row.token_hash.expose()[..]).bind(link.row.login).bind(link.row.expires_at.to_string()).bind(link.row.created_by_tenant_id).bind(link.row.created_by_user_id).bind(link.row.minted_by_platform_admin).bind(link.purpose.as_str()).bind(link.generation.as_str()).bind(link.credential_epoch).bind(link.resume.map(|r| r.0)).bind(link.resume.map(|r| r.1))
        .bind(link.headless.map(|h| h.client_id)).bind(link.headless.map(|h| h.redirect_uri)).bind(link.headless.map(|h| h.scope.to_vec()))
        .bind(link.headless.and_then(|h| h.state)).bind(link.headless.and_then(|h| h.nonce)).bind(link.headless.map(|h| h.code_challenge))
        .bind(link.activates)
        .execute(tx.conn()).await?;
    Ok(old)
}

/// Invalidates every remaining open credential link after a password replacement/deletion,
/// preserving ambiguous acceptance evidence and leaving linkless notices untouched. A redeem
/// marks its own row consumed first, then calls this in the same transaction.
pub async fn cancel_links(tx: &mut TenantTx<'_>, lock: &UserLock) -> Result<(), Error> {
    lock.check(tx)?;
    let links:Vec<Uuid> = sqlx::query_scalar("UPDATE identity.claim_link SET revoked_at=clock_timestamp(),revoke_reason='credential-reset',updated_at=clock_timestamp() WHERE tenant_id=$1 AND user_id=$2 AND redeemed_at IS NULL AND revoked_at IS NULL AND purpose<>'EMAIL_VERIFICATION' RETURNING id")
        .bind(tx.tenant().as_uuid()).bind(lock.user()).fetch_all(tx.conn()).await?;
    sqlx::query("UPDATE identity.delivery_intent SET state='CANCELED',sealed_request=NULL,updated_at=clock_timestamp() WHERE tenant_id=$1 AND user_id=$2 AND link_id=ANY($3) AND state IN ('PENDING','RETRYING')")
        .bind(tx.tenant().as_uuid()).bind(lock.user()).bind(&links).execute(tx.conn()).await?;
    Ok(())
}

/// Public visibility expires independently from permanent canonical decision/dedup rows.
/// GET alone uses this predicate; canonical consumer replay always uses `work` directly.
pub async fn visible_work(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    retention: std::time::Duration,
) -> Result<Option<Work>, Error> {
    let seconds = i64::try_from(retention.as_secs()).map_err(|_| Error::Invalid)?;
    let visible:bool=sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM identity.delivery_work WHERE tenant_id=$1 AND id=$2 AND created_at>=clock_timestamp()-$3::bigint*interval '1 second')")
        .bind(tx.tenant().as_uuid()).bind(id).bind(seconds).fetch_one(tx.conn()).await?;
    if visible { work(tx, id).await } else { Ok(None) }
}
/// Secret-free delivery projection; GET never loads/decrypts a sealed request.
#[derive(Clone, Copy, Debug)]
pub struct DeliveryProjection {
    /// Durable delivery lifecycle.
    pub state: State,
    /// Confirmed remote logical acceptance, possibly retained after cancellation/expiry.
    pub message: Option<Uuid>,
}
/// Reads only the state/message belonging to this exact canonical work/user/intent tuple.
pub async fn delivery_projection(tx: &mut TenantTx<'_>, work: &Work) -> Result<Option<DeliveryProjection>, Error> {
    if work.tenant != tx.tenant().as_uuid() {
        return Err(Error::Invalid);
    }
    let Some(intent) = work.intent else {
        return Ok(None);
    };
    let row=sqlx::query("SELECT state,message_id FROM identity.delivery_intent WHERE tenant_id=$1 AND user_id=$2 AND work_id=$3 AND id=$4")
        .bind(work.tenant).bind(work.user).bind(work.id).bind(intent).fetch_optional(tx.conn()).await?.ok_or(Error::Invalid)?;
    let message: Option<Uuid> = row.try_get("message_id")?;
    if message.is_some_and(|id| id.is_nil()) {
        return Err(Error::Invalid);
    }
    let state = State::parse(row.try_get("state")?)?;
    if state == State::Accepted && message.is_none() {
        return Err(Error::Invalid);
    }
    Ok(Some(DeliveryProjection { state, message }))
}
