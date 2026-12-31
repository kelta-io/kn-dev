//! Private native Files state for P6/15. All queries are exact tenant-scoped, and byte/pending
//! mutations share the ordinary attachment quota advisory lock. No remote call holds that lock.
use crate::attachments::{self, Attachment, Creator, NewAttachment};
use crate::ops::{Files, FilesError};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use kn_config::Secret;
use kn_db::{TenantId, TenantTx};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

/// Exact effective limits and stable policy binding read by Core for an admitted intake.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntakePolicy {
    /// Stable media collection identity.
    pub collection_id: Uuid,
    /// Stable catalog collection identity.
    pub catalog_collection_id: Uuid,
    /// Stable catalog record identity authorized by Guest row and field checks.
    pub catalog_record_id: Uuid,
    /// Current durable policy and authorization epochs.
    pub policy_revision: Value,
    /// Effective finite original and derivative limit.
    pub max_object_bytes: u64,
    /// Existing tenant quota ceiling.
    pub max_tenant_bytes: u64,
    /// Concurrent private intents.
    pub max_pending: i64,
    /// UTC day attempt ceiling.
    pub max_daily_attempts: i64,
    /// UTC day reserved original byte ceiling.
    pub max_daily_bytes: i64,
    /// Upload proof expiry in Unix seconds, bounded by store URL TTL.
    pub expires_at: i64,
    /// Review expiry in Unix seconds.
    pub review_expires_at: i64,
    /// Effective permitted types.
    pub allowed_types: Vec<String>,
    /// Captions are expressly permitted by policy.
    pub allow_caption: bool,
    /// Publication requires a moderator.
    pub moderated: bool,
}

/// The sanitized signed intake values. The policy is obtained from Core, not this body.
pub struct Intake<'a> {
    /// Exact signed current collection name.
    pub collection: &'a str,
    /// Cleaned private filename.
    pub name: &'a str,
    /// Signed original byte count.
    pub size: u64,
    /// Signed exact passive MIME.
    pub content_type: &'a str,
    /// Signed lower-case hex SHA-256.
    pub sha256: &'a str,
    /// Private until publication with approved caption policy.
    pub caption: Option<&'a str>,
}

/// All native-generated identifiers and the once-issued completion capability.
pub struct Reservation {
    /// Private upload id.
    pub upload_id: Uuid,
    /// Distinct private original attachment id.
    pub attachment_id: Uuid,
    /// Prospective independent CSPRNG publication id.
    pub public_id: Uuid,
    /// Returned only in the successful intake answer, never to Core or audit.
    pub secret: Secret<String>,
}

/// Business refusal after the known policy's daily attempt is charged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The attempt cap was reached.
    Attempts,
    /// The pending slot cap was reached.
    Pending,
    /// The daily bytes or tenant bytes are exhausted.
    Bytes,
    /// The known policy did not admit this signed size, type or caption.
    Policy,
}

/// Catalog-validated audit detail carries only identities and the bounded decision.
async fn stage_media(
    staged: &mut crate::audit::Staged,
    files: &Files,
    tx: &mut TenantTx<'_>,
    details: kn_audit::details::PublicMediaTransition,
    actor: kn_audit::Actor,
) -> Result<(), FilesError> {
    let event = kn_audit::AuditEvent::builder("files.public-media.transition")
        .actor(actor)
        .target(None)
        .details(&details)
        .build()?;
    staged.enqueue_event(files.queue(), tx, event).await?;
    Ok(())
}

fn media_details(
    collection_id: Uuid,
    upload_id: Option<Uuid>,
    public_id: Option<Uuid>,
    receipt_id: Option<Uuid>,
    decision: &str,
) -> kn_audit::details::PublicMediaTransition {
    kn_audit::details::PublicMediaTransition {
        collection_id,
        upload_id,
        public_id,
        receipt_id,
        decision: decision.to_owned(),
    }
}

/// Audit an authorized list or content access before returning the representation.
pub(crate) async fn audit_read(
    files: &Files,
    tenant_id: TenantId,
    collection: Uuid,
    intent: Option<&Intent>,
    actor: kn_audit::Actor,
) -> Result<(), FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    let details = intent.map_or_else(
        || media_details(collection, None, None, None, "listed"),
        |row| row.audit_details("read"),
    );
    let mut staged = crate::audit::Staged::new();
    stage_media(&mut staged, files, &mut tx, details, actor).await?;
    staged.commit(files.queue(), tx).await?;
    Ok(())
}

fn tenant(tx: &TenantTx<'_>) -> Uuid {
    tx.tenant().as_uuid()
}

fn count(value: u64) -> Result<i64, FilesError> {
    i64::try_from(value).map_err(|_| FilesError::Unavailable)
}

/// Reserve one intent with the existing attachment quota lock. A known policy's attempt is
/// committed before returning a later business refusal; charged bytes are never refunded.
pub async fn reserve(
    files: &Files,
    tenant_id: TenantId,
    policy: &IntakePolicy,
    intake: &Intake<'_>,
) -> Result<Result<Reservation, Refusal>, FilesError> {
    if policy.max_daily_attempts <= 0
        || policy.max_pending <= 0
        || policy.max_daily_bytes <= 0
        || policy.max_object_bytes == 0
    {
        return Err(FilesError::AccessUnavailable);
    }
    let mut tx = files.begin(tenant_id).await?;
    attachments::lock_tenant(&mut tx).await?;
    let charged = sqlx::query("INSERT INTO files.public_media_daily (tenant_id,collection_id,utc_day,attempts) VALUES($1,$2,(transaction_timestamp() AT TIME ZONE 'UTC')::date,1) ON CONFLICT (tenant_id,collection_id,utc_day) DO UPDATE SET attempts=files.public_media_daily.attempts+1 WHERE files.public_media_daily.attempts < $3")
        .bind(tenant_id.as_uuid()).bind(policy.collection_id).bind(policy.max_daily_attempts).execute(tx.conn()).await?.rows_affected() == 1;
    if !charged {
        tx.commit().await?;
        return Ok(Err(Refusal::Attempts));
    }
    let now = jiff::Timestamp::now().as_second();
    if intake.size == 0
        || intake.size > policy.max_object_bytes
        || !policy
            .allowed_types
            .iter()
            .any(|mime| mime == intake.content_type)
        || (intake.caption.is_some() && !policy.allow_caption)
        || policy.expires_at <= now
        || policy.review_expires_at < policy.expires_at
    {
        tx.commit().await?;
        return Ok(Err(Refusal::Policy));
    }
    let pending: i64 = sqlx::query_scalar("SELECT count(*) FROM files.public_media_intent WHERE tenant_id=$1 AND collection_id=$2 AND state IN ('RESERVING','PENDING','AWAITING_APPROVAL','READY','COMMITTING')")
        .bind(tenant_id.as_uuid()).bind(policy.collection_id).fetch_one(tx.conn()).await?;
    if pending >= policy.max_pending {
        tx.commit().await?;
        return Ok(Err(Refusal::Pending));
    }
    let used = attachments::tenant_bytes(&mut tx).await?;
    if intake.size > policy.max_tenant_bytes.saturating_sub(used)
        || count(intake.size)? > policy.max_daily_bytes
    {
        tx.commit().await?;
        return Ok(Err(Refusal::Bytes));
    }
    let bytes_charged = sqlx::query("UPDATE files.public_media_daily SET reserved_bytes=reserved_bytes+$3 WHERE tenant_id=$1 AND collection_id=$2 AND utc_day=(transaction_timestamp() AT TIME ZONE 'UTC')::date AND reserved_bytes <= $4-$3")
        .bind(tenant_id.as_uuid()).bind(policy.collection_id).bind(count(intake.size)?).bind(policy.max_daily_bytes)
        .execute(tx.conn()).await?.rows_affected() == 1;
    if !bytes_charged {
        tx.commit().await?;
        return Ok(Err(Refusal::Bytes));
    }
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).map_err(|_| FilesError::Unavailable)?;
    let digest = Sha256::digest(secret);
    let reservation = Reservation {
        upload_id: Uuid::new_v4(),
        attachment_id: Uuid::now_v7(),
        public_id: Uuid::new_v4(),
        secret: Secret::new(URL_SAFE_NO_PAD.encode(secret)),
    };
    sqlx::query("INSERT INTO files.public_media_intent (tenant_id,upload_id,public_id,attachment_id,collection_id,collection,catalog_collection_id,catalog_record_id,origin,state,policy_revision,name,caption,original_size,original_type,original_digest,reserved_original_bytes,completion_digest,upload_expires_at,review_expires_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,'guest','RESERVING',$9,$10,$11,$12,$13,$14,$12,$15,to_timestamp($16),to_timestamp($17))")
        .bind(tenant_id.as_uuid()).bind(reservation.upload_id).bind(reservation.public_id).bind(reservation.attachment_id)
        .bind(policy.collection_id).bind(intake.collection).bind(policy.catalog_collection_id).bind(policy.catalog_record_id)
        .bind(&policy.policy_revision).bind(intake.name).bind(intake.caption).bind(count(intake.size)?).bind(intake.content_type).bind(intake.sha256)
        .bind(digest.as_slice()).bind(policy.expires_at as f64).bind(policy.review_expires_at as f64).execute(tx.conn()).await?;
    let mut staged = crate::audit::Staged::new();
    stage_media(
        &mut staged,
        files,
        &mut tx,
        media_details(
            policy.collection_id,
            Some(reservation.upload_id),
            Some(reservation.public_id),
            None,
            "reserved",
        ),
        kn_audit::Actor::anonymous(),
    )
    .await?;
    staged.commit(files.queue(), tx).await?;
    Ok(Ok(reservation))
}

/// Immutable receipt returned by the current Core reserve capability.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reserved {
    /// Native upload id echoed exactly.
    pub upload_id: Uuid,
    /// Core's private receipt id.
    pub receipt_id: Uuid,
    /// Canonical wire id of the reserved prospective row.
    pub media_record_id: String,
    /// Stable media collection.
    pub collection_id: Uuid,
    /// Stable catalog row.
    pub catalog_record_id: Uuid,
    /// Current policy and authz head.
    pub policy_revision: Value,
    /// Core's maximum upload expiry.
    pub expires_at: jiff::Timestamp,
}

/// An exact private intent row. It never derives a public response from arbitrary record data.
#[derive(Clone, sqlx::FromRow)]
pub struct Intent {
    /// Native upload id.
    pub upload_id: Uuid,
    /// Prospective public id.
    pub public_id: Uuid,
    /// Original attachment.
    pub attachment_id: Uuid,
    /// Core receipt, once bound.
    pub receipt_id: Option<Uuid>,
    /// Stable policy and catalog identity.
    pub collection_id: Uuid,
    /// Collection name pinned by intake (Core resolves the stable id again at publication).
    pub collection: String,
    /// Stable catalog collection.
    pub catalog_collection_id: Uuid,
    /// Stable catalog row.
    pub catalog_record_id: Uuid,
    /// Prospective media wire id.
    pub media_record: Option<String>,
    /// Guest or member origin.
    pub origin: String,
    /// Current lifecycle state.
    pub state: String,
    /// Durable epochs from Core.
    pub policy_revision: Value,
    /// Cleaned private filename.
    pub name: String,
    /// Optional approved public text.
    pub caption: Option<String>,
    /// Original signed byte count.
    pub original_size: i64,
    /// Original signed passive type.
    pub original_type: String,
    /// Original signed digest.
    pub original_digest: String,
    /// Validated original ETag.
    pub original_etag: Option<String>,
    /// Reserved original bytes (zero after conversion to the attachment).
    pub reserved_original_bytes: i64,
    /// Hash only of the one-time random secret.
    pub completion_digest: Option<Vec<u8>>,
    /// UTC epoch seconds, bounded by the signed upload URL.
    pub upload_expiry: i64,
    /// UTC seconds of the original private intent.
    pub created_at: i64,
    /// UTC epoch seconds for moderation/approval.
    pub review_expiry: i64,
    /// Derivative byte reservation, retained until deletion is confirmed.
    pub derivative_size: i64,
    /// Derivative MIME.
    pub derivative_type: Option<String>,
    /// Derived digest.
    pub derivative_digest: Option<String>,
    /// Immutable verified derivative ETag.
    pub derivative_etag: Option<String>,
    /// Sticky publication evidence.
    pub ever_published: bool,
}
impl Intent {
    fn audit_details(&self, decision: &str) -> kn_audit::details::PublicMediaTransition {
        media_details(
            self.collection_id,
            Some(self.upload_id),
            Some(self.public_id),
            self.receipt_id,
            decision,
        )
    }

    /// The completion secret authorizes only that guest intent, while the proof is unexpired.
    pub fn admits_secret(&self, supplied: &str, now: i64) -> bool {
        if self.origin != "guest" || self.upload_expiry <= now || supplied.len() != 43 {
            return false;
        }
        let Ok(secret) = URL_SAFE_NO_PAD.decode(supplied) else {
            return false;
        };
        let Some(expected) = self.completion_digest.as_deref() else {
            return false;
        };
        secret.len() == 32
            && URL_SAFE_NO_PAD.encode(&secret) == supplied
            && bool::from(expected.ct_eq(Sha256::digest(secret).as_slice()))
    }
}
macro_rules! columns {
    () => { "upload_id,public_id,attachment_id,receipt_id,collection_id,collection,catalog_collection_id,catalog_record_id,media_record,origin,state,policy_revision,name,caption,original_size,original_type,original_digest,original_etag,reserved_original_bytes,completion_digest,extract(epoch FROM upload_expires_at)::bigint AS upload_expiry,extract(epoch FROM created_at)::bigint AS created_at,extract(epoch FROM review_expires_at)::bigint AS review_expiry,derivative_size,derivative_type,derivative_digest,derivative_etag,ever_published" };
}

/// Locate this exact Files intent, optionally holding its row lock within the tenant quota lock.
pub async fn read(
    tx: &mut TenantTx<'_>,
    upload: Uuid,
    lock: bool,
) -> Result<Option<Intent>, FilesError> {
    let statement = if lock {
        concat!(
            "SELECT ",
            columns!(),
            " FROM files.public_media_intent WHERE tenant_id=$1 AND upload_id=$2 FOR UPDATE"
        )
    } else {
        concat!(
            "SELECT ",
            columns!(),
            " FROM files.public_media_intent WHERE tenant_id=$1 AND upload_id=$2"
        )
    };
    Ok(sqlx::query_as(statement)
        .bind(tenant(tx))
        .bind(upload)
        .fetch_optional(tx.conn())
        .await?)
}

/// Convert the original-byte reservation into a PENDING attachment in one transaction.
/// The Core receipt may only bind the previously reserved exact policy/parent/head.
pub async fn bind(
    files: &Files,
    tenant_id: TenantId,
    reservation: &Reservation,
    receipt: &Reserved,
) -> Result<Attachment, FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    attachments::lock_tenant(&mut tx).await?;
    let row = read(&mut tx, reservation.upload_id, true)
        .await?
        .ok_or(FilesError::NotFound)?;
    if row.state != "RESERVING"
        || row.attachment_id != reservation.attachment_id
        || row.public_id != reservation.public_id
        || receipt.upload_id != row.upload_id
        || receipt.collection_id != row.collection_id
        || receipt.catalog_record_id != row.catalog_record_id
        || receipt.policy_revision != row.policy_revision
        || receipt.expires_at <= jiff::Timestamp::now()
    {
        return Err(FilesError::NotFound);
    }
    let created = attachments::insert(
        &mut tx,
        &NewAttachment {
            id: row.attachment_id,
            collection: &row.collection,
            record: &receipt.media_record_id,
            name: &row.name,
            size: u64::try_from(row.original_size).map_err(|_| FilesError::Unavailable)?,
            declared_type: &row.original_type,
            sha256: &row.original_digest,
            created_by: Creator::Guest,
        },
    )
    .await?;
    sqlx::query("UPDATE files.public_media_intent SET state='PENDING',receipt_id=$3,media_record=$4,reserved_original_bytes=0,upload_expires_at=to_timestamp($5) WHERE tenant_id=$1 AND upload_id=$2 AND state='RESERVING'")
        .bind(tenant_id.as_uuid()).bind(row.upload_id).bind(receipt.receipt_id).bind(&receipt.media_record_id).bind(receipt.expires_at.as_second().min(row.upload_expiry) as f64).execute(tx.conn()).await?;
    let mut staged = crate::audit::Staged::new();
    staged
        .enqueue(
            files.queue(),
            &mut tx,
            crate::audit::Change::Created,
            &created,
            kn_audit::Actor::anonymous(),
        )
        .await?;
    staged.commit(files.queue(), tx).await?;
    Ok(created)
}

/// Terminal transition before external reconciliation. Bytes already charged remain accounted
/// until their actual object/attachment cleanup; a never-bound original reservation has no URL.
pub async fn cancel(
    files: &Files,
    tenant_id: TenantId,
    upload: Uuid,
    actor: kn_audit::Actor,
) -> Result<(), FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    attachments::lock_tenant(&mut tx).await?;
    let changed = sqlx::query("UPDATE files.public_media_intent SET state='CANCELLED',reserved_original_bytes=CASE WHEN state='RESERVING' THEN 0 ELSE reserved_original_bytes END WHERE tenant_id=$1 AND upload_id=$2 AND state IN ('RESERVING','PENDING','AWAITING_APPROVAL','READY','COMMITTING')")
        .bind(tenant_id.as_uuid()).bind(upload).execute(tx.conn()).await?.rows_affected() == 1;
    let mut staged = crate::audit::Staged::new();
    if changed {
        let row = read(&mut tx, upload, false)
            .await?
            .ok_or(FilesError::NotFound)?;
        stage_media(
            &mut staged,
            files,
            &mut tx,
            row.audit_details("cancelled"),
            actor,
        )
        .await?;
    }
    staged.commit(files.queue(), tx).await?;
    Ok(())
}

/// Reserve byte accounting and pin the exact original and prospective derivative, before any
/// immutable derivative PUT. No byte reservation can escape the ordinary tenant quota.
#[allow(clippy::too_many_arguments)] // The tenant, original and derivative bindings are explicit.
pub async fn reserve_derivative(
    files: &Files,
    tenant_id: TenantId,
    upload: Uuid,
    original_etag: &str,
    size: u64,
    mime: &str,
    digest: &str,
    tenant_limit: u64,
) -> Result<(), FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    attachments::lock_tenant(&mut tx).await?;
    let intent = read(&mut tx, upload, true)
        .await?
        .ok_or(FilesError::NotFound)?;
    if intent.state != "PENDING"
        || intent.original_type != mime
        || intent.upload_expiry <= jiff::Timestamp::now().as_second()
    {
        return Err(FilesError::NotFound);
    }
    if intent.derivative_size != 0 {
        if intent.derivative_size == count(size)?
            && intent.derivative_digest.as_deref() == Some(digest)
            && intent.original_etag.as_deref() == Some(original_etag)
        {
            tx.commit().await?;
            return Ok(());
        }
        return Err(FilesError::Changed);
    }
    if size == 0 || size > tenant_limit.saturating_sub(attachments::tenant_bytes(&mut tx).await?) {
        return Err(FilesError::StorageFull {
            limit: tenant_limit,
        });
    }
    sqlx::query("UPDATE files.public_media_intent SET original_etag=$3,derivative_size=$4,derivative_type=$5,derivative_digest=$6,derivative_reserved_at=clock_timestamp() WHERE tenant_id=$1 AND upload_id=$2 AND state='PENDING' AND derivative_size=0")
        .bind(tenant_id.as_uuid()).bind(upload).bind(original_etag).bind(count(size)?).bind(mime).bind(digest).execute(tx.conn()).await?;
    tx.commit().await?;
    Ok(())
}

/// Finalize privately verified original and derivative ETags atomically. This publishes no link.
pub async fn verified(
    files: &Files,
    tenant_id: TenantId,
    upload: Uuid,
    derivative_etag: &str,
    moderated: bool,
    actor: kn_audit::Actor,
) -> Result<String, FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    attachments::lock_tenant(&mut tx).await?;
    let intent = read(&mut tx, upload, true)
        .await?
        .ok_or(FilesError::NotFound)?;
    if matches!(
        intent.state.as_str(),
        "AWAITING_APPROVAL" | "READY" | "COMMITTING" | "PUBLISHED"
    ) && intent.derivative_etag.as_deref() == Some(derivative_etag)
    {
        tx.commit().await?;
        return Ok(intent.state);
    }
    if intent.state != "PENDING"
        || intent.derivative_size == 0
        || intent.upload_expiry <= jiff::Timestamp::now().as_second()
    {
        return Err(FilesError::NotFound);
    }
    let original = intent
        .original_etag
        .as_deref()
        .ok_or(FilesError::NotFound)?;
    let attachment = if intent.origin == "guest" {
        attachments::mark_stored(
            &mut tx,
            intent.attachment_id,
            &intent.original_type,
            original,
        )
        .await?
        .ok_or(FilesError::Changed)?
    } else {
        let row = attachments::get_for_update(&mut tx, intent.attachment_id)
            .await?
            .ok_or(FilesError::Changed)?;
        if row.status != attachments::Status::Stored || row.etag.as_deref() != Some(original) {
            return Err(FilesError::Changed);
        }
        row
    };
    let next = if moderated {
        "AWAITING_APPROVAL"
    } else {
        "READY"
    };
    sqlx::query("UPDATE files.public_media_intent SET state=$3,derivative_etag=$4 WHERE tenant_id=$1 AND upload_id=$2 AND state='PENDING'")
        .bind(tenant_id.as_uuid()).bind(upload).bind(next).bind(derivative_etag).execute(tx.conn()).await?;
    let mut staged = crate::audit::Staged::new();
    if intent.origin == "guest" {
        staged
            .enqueue(
                files.queue(),
                &mut tx,
                crate::audit::Change::Stored,
                &attachment,
                kn_audit::Actor::anonymous(),
            )
            .await?;
    }
    stage_media(
        &mut staged,
        files,
        &mut tx,
        intent.audit_details("verified"),
        actor,
    )
    .await?;
    staged.commit(files.queue(), tx).await?;
    Ok(next.to_owned())
}

/// Close the state to competing decisions before asking Core to commit its reserved record.
pub async fn committing(
    files: &Files,
    tenant_id: TenantId,
    upload: Uuid,
    moderator: bool,
) -> Result<Intent, FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    attachments::lock_tenant(&mut tx).await?;
    let intent = read(&mut tx, upload, true)
        .await?
        .ok_or(FilesError::NotFound)?;
    let now = jiff::Timestamp::now().as_second();
    let admitted = (moderator && intent.review_expiry > now && intent.state == "AWAITING_APPROVAL")
        || (!moderator && intent.upload_expiry > now && intent.state == "READY");
    if !admitted && !matches!(intent.state.as_str(), "COMMITTING" | "PUBLISHED") {
        return Err(FilesError::NotFound);
    }
    if admitted {
        sqlx::query("UPDATE files.public_media_intent SET state='COMMITTING' WHERE tenant_id=$1 AND upload_id=$2")
            .bind(tenant_id.as_uuid()).bind(upload).execute(tx.conn()).await?;
    }
    tx.commit().await?;
    Ok(intent)
}

/// Publish only the exact Core-confirmed private receipt, with a sticky never-reusable id.
pub async fn publish(
    files: &Files,
    tenant_id: TenantId,
    upload: Uuid,
    receipt: Uuid,
    public: Uuid,
    media_record: &str,
    actor: kn_audit::Actor,
) -> Result<(), FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    attachments::lock_tenant(&mut tx).await?;
    let intent = read(&mut tx, upload, true)
        .await?
        .ok_or(FilesError::NotFound)?;
    if intent.receipt_id != Some(receipt)
        || intent.public_id != public
        || intent.media_record.as_deref() != Some(media_record)
    {
        return Err(FilesError::NotFound);
    }
    if intent.state == "PUBLISHED" {
        tx.commit().await?;
        return Ok(());
    }
    if intent.state != "COMMITTING" || intent.derivative_etag.is_none() {
        return Err(FilesError::NotFound);
    }
    let attachment = attachments::get_for_update(&mut tx, intent.attachment_id)
        .await?
        .ok_or(FilesError::NotFound)?;
    if attachment.status != attachments::Status::Stored
        || attachment.etag.as_deref() != intent.original_etag.as_deref()
    {
        return Err(FilesError::Changed);
    }
    sqlx::query("INSERT INTO files.public_media_publication (tenant_id,public_id,upload_id,receipt_id,attachment_id,collection_id,catalog_record_id) VALUES ($1,$2,$3,$4,$5,$6,$7)")
        .bind(tenant_id.as_uuid()).bind(public).bind(upload).bind(receipt).bind(intent.attachment_id).bind(intent.collection_id).bind(intent.catalog_record_id).execute(tx.conn()).await?;
    sqlx::query("UPDATE files.public_media_intent SET state='PUBLISHED',ever_published=true WHERE tenant_id=$1 AND upload_id=$2 AND state='COMMITTING'")
        .bind(tenant_id.as_uuid()).bind(upload).execute(tx.conn()).await?;
    let mut staged = crate::audit::Staged::new();
    stage_media(
        &mut staged,
        files,
        &mut tx,
        intent.audit_details("published"),
        actor,
    )
    .await?;
    staged.commit(files.queue(), tx).await?;
    Ok(())
}

/// Only this immutable terminal, never-published evidence can support a pristine Core orphan
/// compensation. A receipt absent in Files is not proof. An ever-published link cannot compensate.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalProof {
    /// Exact native upload id.
    pub upload_id: Uuid,
    /// Exact Core receipt.
    pub receipt_id: Uuid,
    /// Exact attachment id.
    pub attachment_id: Uuid,
    /// Exact publication id.
    pub public_id: Uuid,
    /// Stable media collection.
    pub collection_id: Uuid,
    /// Core reserved media row wire id.
    pub media_record_id: String,
    /// Stable catalog target.
    pub catalog_record_id: Uuid,
    /// Immutable terminal state.
    pub state: String,
    /// Sticky proof of whether the exact link was ever published.
    pub ever_published: bool,
}
/// Verify the existing Files receipt under the tenant's exact scope, with no arbitrary lookup.
pub async fn terminal_proof(
    files: &Files,
    tenant_id: TenantId,
    upload: Uuid,
    receipt: Uuid,
) -> Result<Option<TerminalProof>, FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    let Some(intent) = read(&mut tx, upload, false).await? else {
        return Ok(None);
    };
    if intent.receipt_id != Some(receipt)
        || !matches!(
            intent.state.as_str(),
            "CANCELLED" | "REJECTED" | "REVOKED" | "COMPENSATED"
        )
    {
        return Ok(None);
    }
    let published:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM files.public_media_publication WHERE tenant_id=$1 AND upload_id=$2)")
        .bind(tenant_id.as_uuid()).bind(upload).fetch_one(tx.conn()).await?;
    let Some(media_record_id) = intent.media_record else {
        return Ok(None);
    };
    tx.commit().await?;
    if published != intent.ever_published {
        return Ok(None);
    }
    Ok(Some(TerminalProof {
        upload_id: upload,
        receipt_id: receipt,
        attachment_id: intent.attachment_id,
        public_id: intent.public_id,
        collection_id: intent.collection_id,
        media_record_id,
        catalog_record_id: intent.catalog_record_id,
        state: intent.state,
        ever_published: intent.ever_published,
    }))
}

/// Read one live publication only while its ordinary original attachment is still STORED.
pub async fn public(
    files: &Files,
    tenant_id: TenantId,
    public_id: Uuid,
) -> Result<Option<Intent>, FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    let row=sqlx::query_as(concat!("SELECT ",columns!()," FROM files.public_media_intent i WHERE i.tenant_id=$1 AND i.public_id=$2 AND i.state='PUBLISHED' AND EXISTS (SELECT 1 FROM files.public_media_publication p JOIN files.attachment a ON a.tenant_id=p.tenant_id AND a.id=p.attachment_id WHERE p.tenant_id=i.tenant_id AND p.public_id=i.public_id AND p.revoked_at IS NULL AND a.status='STORED' AND a.etag=i.original_etag)"))
        .bind(tenant_id.as_uuid()).bind(public_id).fetch_optional(tx.conn()).await?;
    tx.commit().await?;
    Ok(row)
}

/// Bounded keyset batch for the one already-authorized stable tenant/policy/catalog binding.
/// The caller rechecks each candidate through the current Core Guest record gate.
pub async fn gallery(
    files: &Files,
    tenant_id: TenantId,
    collection: Uuid,
    catalog: Uuid,
    after: Option<Uuid>,
) -> Result<Vec<Intent>, FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    let rows=sqlx::query_as(concat!("SELECT ",columns!()," FROM files.public_media_intent i WHERE i.tenant_id=$1 AND i.collection_id=$2 AND i.catalog_record_id=$3 AND i.state='PUBLISHED' AND i.public_id IN (SELECT p.public_id FROM files.public_media_publication p JOIN files.attachment a ON a.tenant_id=p.tenant_id AND a.id=p.attachment_id WHERE p.tenant_id=$1 AND p.collection_id=$2 AND p.catalog_record_id=$3 AND p.revoked_at IS NULL AND a.status='STORED' AND a.etag=(SELECT m.original_etag FROM files.public_media_intent m WHERE m.tenant_id=p.tenant_id AND m.public_id=p.public_id) AND ($4::uuid IS NULL OR (p.published_at,p.public_id)<(SELECT c.published_at,c.public_id FROM files.public_media_publication c WHERE c.tenant_id=$1 AND c.collection_id=$2 AND c.catalog_record_id=$3 AND c.public_id=$4)) ORDER BY p.published_at DESC,p.public_id DESC LIMIT 50) ORDER BY (SELECT p.published_at FROM files.public_media_publication p WHERE p.tenant_id=i.tenant_id AND p.public_id=i.public_id) DESC,i.public_id DESC"))
        .bind(tenant_id.as_uuid()).bind(collection).bind(catalog).bind(after).fetch_all(tx.conn()).await?;
    tx.commit().await?;
    Ok(rows)
}

/// Immediately close the exact publication before any remote receipt reconciliation. The
/// sticky published evidence remains, and only its derivative gets removed by the media sweep.
pub async fn revoke(
    files: &Files,
    tenant_id: TenantId,
    public_id: Uuid,
    receipt_id: Uuid,
    actor: kn_audit::Actor,
) -> Result<bool, FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    attachments::lock_tenant(&mut tx).await?;
    let revoked=sqlx::query("UPDATE files.public_media_publication SET revoked_at=clock_timestamp() WHERE tenant_id=$1 AND public_id=$2 AND receipt_id=$3 AND revoked_at IS NULL")
        .bind(tenant_id.as_uuid()).bind(public_id).bind(receipt_id).execute(tx.conn()).await?.rows_affected()==1;
    let mut staged = crate::audit::Staged::new();
    if revoked {
        sqlx::query("UPDATE files.public_media_intent SET state='REVOKED' WHERE tenant_id=$1 AND public_id=$2 AND receipt_id=$3 AND state='PUBLISHED'").bind(tenant_id.as_uuid()).bind(public_id).bind(receipt_id).execute(tx.conn()).await?;
        let row: Intent = sqlx::query_as(concat!(
            "SELECT ",
            columns!(),
            " FROM files.public_media_intent WHERE tenant_id=$1 AND public_id=$2 AND receipt_id=$3"
        ))
        .bind(tenant_id.as_uuid())
        .bind(public_id)
        .bind(receipt_id)
        .fetch_one(tx.conn())
        .await?;
        stage_media(
            &mut staged,
            files,
            &mut tx,
            row.audit_details("revoked"),
            actor,
        )
        .await?;
    }
    staged.commit(files.queue(), tx).await?;
    Ok(revoked)
}

/// Reserve an existing member attachment's publication slot. No Guest attempt is charged;
/// the derivative alone consumes additional storage after its full validation.
pub async fn reserve_member(
    files: &Files,
    tenant_id: TenantId,
    policy: &IntakePolicy,
    attachment: &Attachment,
    member: Uuid,
) -> Result<Reservation, FilesError> {
    if attachment.status != attachments::Status::Stored
        || attachment.tenant != tenant_id.as_uuid()
        || attachment.size > policy.max_object_bytes
    {
        return Err(FilesError::NotFound);
    }
    let content_type = attachment
        .content_type
        .as_deref()
        .filter(|mime| policy.allowed_types.iter().any(|allowed| allowed == mime))
        .ok_or(FilesError::TypeNotAllowed { sniffed: None })?;
    let original_etag = attachment.etag.as_ref().ok_or(FilesError::Changed)?;
    let mut tx = files.begin(tenant_id).await?;
    attachments::lock_tenant(&mut tx).await?;
    let current = attachments::get_for_update(&mut tx, attachment.id)
        .await?
        .ok_or(FilesError::NotFound)?;
    if current != *attachment {
        return Err(FilesError::Changed);
    }
    let pending:i64=sqlx::query_scalar("SELECT count(*) FROM files.public_media_intent WHERE tenant_id=$1 AND collection_id=$2 AND state IN ('RESERVING','PENDING','AWAITING_APPROVAL','READY','COMMITTING')")
        .bind(tenant_id.as_uuid()).bind(policy.collection_id).fetch_one(tx.conn()).await?;
    if pending >= policy.max_pending {
        return Err(FilesError::LimitReached {
            limit: u64::try_from(policy.max_pending).unwrap_or(0),
        });
    }
    let ids = Reservation {
        upload_id: Uuid::new_v4(),
        attachment_id: attachment.id,
        public_id: Uuid::new_v4(),
        secret: Secret::new(String::new()),
    };
    sqlx::query("INSERT INTO files.public_media_intent (tenant_id,upload_id,public_id,attachment_id,collection_id,collection,catalog_collection_id,catalog_record_id,media_record,origin,member_id,state,policy_revision,name,original_size,original_type,original_digest,original_etag,reserved_original_bytes,upload_expires_at,review_expires_at) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,'member',$10,'PENDING',$11,$12,$13,$14,$15,$16,0,to_timestamp($17),to_timestamp($18))")
        .bind(tenant_id.as_uuid()).bind(ids.upload_id).bind(ids.public_id).bind(ids.attachment_id).bind(policy.collection_id).bind(&attachment.collection).bind(policy.catalog_collection_id).bind(policy.catalog_record_id).bind(&attachment.record).bind(member).bind(&policy.policy_revision).bind(&attachment.name).bind(count(attachment.size)?).bind(content_type).bind(&attachment.sha256).bind(original_etag).bind(policy.review_expires_at as f64).bind(policy.review_expires_at as f64).execute(tx.conn()).await?;
    let mut staged = crate::audit::Staged::new();
    stage_media(
        &mut staged,
        files,
        &mut tx,
        media_details(
            policy.collection_id,
            Some(ids.upload_id),
            Some(ids.public_id),
            None,
            "reserved",
        ),
        kn_audit::Actor::user(member),
    )
    .await?;
    staged.commit(files.queue(), tx).await?;
    Ok(ids)
}

/// Exact member publication receipt from Core.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemberReceipt {
    /// The immutable Core binding.
    pub receipt_id: Uuid,
    /// The exact reserved publication id.
    pub public_id: Uuid,
    /// Current durable policy and authz epochs.
    pub policy_revision: Value,
    /// Awaiting approval, authorized or rejected.
    pub state: String,
}

/// Bind a member's prevalidated intent to its immutable Core receipt before decoding bytes.
pub async fn bind_member(
    files: &Files,
    tenant_id: TenantId,
    upload: Uuid,
    receipt: &MemberReceipt,
) -> Result<(), FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    attachments::lock_tenant(&mut tx).await?;
    let row = read(&mut tx, upload, true)
        .await?
        .ok_or(FilesError::NotFound)?;
    if row.origin != "member"
        || row.state != "PENDING"
        || row.public_id != receipt.public_id
        || row.policy_revision != receipt.policy_revision
        || !matches!(receipt.state.as_str(), "AUTHORIZED" | "AWAITING_APPROVAL")
    {
        return Err(FilesError::NotFound);
    }
    sqlx::query("UPDATE files.public_media_intent SET receipt_id=$3 WHERE tenant_id=$1 AND upload_id=$2 AND receipt_id IS NULL")
        .bind(tenant_id.as_uuid()).bind(upload).bind(receipt.receipt_id).execute(tx.conn()).await?;
    tx.commit().await?;
    Ok(())
}

/// Bounded private review listing for a single exact policy. The native route rechecks every
/// row through the current moderator access capability before emitting result metadata.
pub async fn review_batch(
    files: &Files,
    tenant_id: TenantId,
    collection: Uuid,
    after: Option<Uuid>,
    published: bool,
) -> Result<Vec<Intent>, FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    let rows=sqlx::query_as(concat!("SELECT ",columns!()," FROM files.public_media_intent i WHERE i.tenant_id=$1 AND i.collection_id=$2 AND i.state=$3 AND ($4::uuid IS NULL OR (i.created_at,i.upload_id)>(SELECT c.created_at,c.upload_id FROM files.public_media_intent c WHERE c.tenant_id=$1 AND c.collection_id=$2 AND c.upload_id=$4)) ORDER BY i.created_at,i.upload_id LIMIT 50"))
        .bind(tenant_id.as_uuid()).bind(collection).bind(if published{"PUBLISHED"}else{"AWAITING_APPROVAL"}).bind(after).fetch_all(tx.conn()).await?;
    tx.commit().await?;
    Ok(rows)
}

/// Mark a moderator-rejected intent terminal; an existing member attachment stays private.
pub async fn reject(
    files: &Files,
    tenant_id: TenantId,
    upload: Uuid,
    receipt: Uuid,
    actor: kn_audit::Actor,
) -> Result<(), FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    attachments::lock_tenant(&mut tx).await?;
    let row = read(&mut tx, upload, true)
        .await?
        .ok_or(FilesError::NotFound)?;
    if row.receipt_id != Some(receipt)
        || row.ever_published
        || !matches!(row.state.as_str(), "AWAITING_APPROVAL" | "REJECTED")
    {
        return Err(FilesError::NotFound);
    }
    let changed = sqlx::query("UPDATE files.public_media_intent SET state='REJECTED' WHERE tenant_id=$1 AND upload_id=$2 AND state='AWAITING_APPROVAL'").bind(tenant_id.as_uuid()).bind(upload).execute(tx.conn()).await?.rows_affected() == 1;
    let mut staged = crate::audit::Staged::new();
    if changed {
        stage_media(
            &mut staged,
            files,
            &mut tx,
            row.audit_details("rejected"),
            actor,
        )
        .await?;
    }
    staged.commit(files.queue(), tx).await?;
    Ok(())
}

/// The exact private native proof job arguments, issued only by Core to verify one receipt.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProofArgs {
    upload_id: Uuid,
    receipt_id: Uuid,
}
#[derive(Serialize)]
struct ProofOutput {
    proof: Option<TerminalProof>,
}

/// Register the internal native proof handler. It is deliberately not a scheduled job type
/// and has no public route; the SDK verifies Core's native signature, body and exact job path.
pub fn register_proof(files: Files, builder: kn_module::Builder) -> kn_module::Builder {
    builder.job::<ProofArgs, ProofOutput, _, _>("public-media-proof", move |call| {
        let files = files.clone();
        async move {
            use kn_module::jobs::JobError;
            if call.install_id().is_some() || call.caller().is_some() || call.context().has_token()
            {
                return Err(JobError::Failed {
                    code: "FILES_PROOF_REFUSED".into(),
                });
            }
            let tenant = call
                .tenant_id()
                .and_then(|id| TenantId::from_uuid(id).ok())
                .ok_or_else(|| JobError::Failed {
                    code: "TENANT_REQUIRED".into(),
                })?;
            let args = call.body();
            let proof = terminal_proof(&files, tenant, args.upload_id, args.receipt_id)
                .await
                .map_err(|_| JobError::Transient)?;
            Ok(ProofOutput { proof })
        }
    })
}

/// Bound the existing sweep's public-media work fairly. Expired pending rows, irreversible
/// tombstones and live rows needing a fresh authority check are selected within one tenant.
pub async fn sweep_batch(
    files: &Files,
    tenant_id: TenantId,
    maximum: i64,
) -> Result<Vec<Intent>, FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    let rows=sqlx::query_as(concat!("SELECT ",columns!()," FROM files.public_media_intent WHERE tenant_id=$1 AND ((state IN ('RESERVING','PENDING') AND upload_expires_at<=now()) OR (state IN ('AWAITING_APPROVAL','READY','COMMITTING') AND review_expires_at<=now()) OR state='PUBLISHED' OR (state IN ('CANCELLED','REJECTED','REVOKED','COMPENSATED') AND (derivative_size>0 OR reserved_original_bytes>0 OR NOT core_reconciled))) ORDER BY checked_at NULLS FIRST,created_at,upload_id LIMIT $2"))
        .bind(tenant_id.as_uuid()).bind(maximum).fetch_all(tx.conn()).await?;
    tx.commit().await?;
    Ok(rows)
}

/// Retire a due pending intent under its normal quota lock before external cleanup. Never
/// remove an original while a signed upload URL can still write its immutable key.
pub async fn expire_intent(
    files: &Files,
    tenant_id: TenantId,
    upload: Uuid,
) -> Result<(), FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    attachments::lock_tenant(&mut tx).await?;
    let changed = sqlx::query("UPDATE files.public_media_intent SET state='CANCELLED',reserved_original_bytes=CASE WHEN state='RESERVING' THEN 0 ELSE reserved_original_bytes END WHERE tenant_id=$1 AND upload_id=$2 AND ((state IN ('RESERVING','PENDING') AND upload_expires_at<=now()) OR (state IN ('AWAITING_APPROVAL','READY','COMMITTING') AND review_expires_at<=now()))")
        .bind(tenant_id.as_uuid()).bind(upload).execute(tx.conn()).await?.rows_affected() == 1;
    let mut staged = crate::audit::Staged::new();
    if changed {
        let row = read(&mut tx, upload, false)
            .await?
            .ok_or(FilesError::NotFound)?;
        stage_media(
            &mut staged,
            files,
            &mut tx,
            row.audit_details("cancelled"),
            kn_audit::Actor::system(),
        )
        .await?;
    }
    staged.commit(files.queue(), tx).await?;
    Ok(())
}

/// Mark a never-published guest attachment deleting (ordinary member originals remain private)
/// and atomically stage its normal attachment audit. A previously published original remains a
/// normal private attachment upon take-down; its derivative alone is removed.
pub async fn cleanup_original(
    files: &Files,
    tenant_id: TenantId,
    upload: Uuid,
) -> Result<(), FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    attachments::lock_tenant(&mut tx).await?;
    let row = read(&mut tx, upload, true)
        .await?
        .ok_or(FilesError::NotFound)?;
    if row.origin != "guest"
        || row.ever_published
        || !matches!(row.state.as_str(), "CANCELLED" | "REJECTED" | "COMPENSATED")
        || row.upload_expiry > jiff::Timestamp::now().as_second()
    {
        return Ok(());
    }
    let mut staged = crate::audit::Staged::new();
    if let Some(attachment) =
        attachments::mark_deleting(&mut tx, row.attachment_id, attachments::Reason::Expired).await?
    {
        staged
            .enqueue(
                files.queue(),
                &mut tx,
                crate::audit::Change::Deleted(attachments::Reason::Expired),
                &attachment,
                kn_audit::Actor::system(),
            )
            .await?;
    }
    staged.commit(files.queue(), tx).await?;
    files
        .finish(tenant_id, Some(&[row.attachment_id]), 1)
        .await?;
    Ok(())
}

/// Clear derivative accounting only after an irreversible terminal receipt and a completed
/// delete of the separate immutable object. Wait past the bounded in-flight derivative PUT.
pub async fn cleanup_derivative(
    files: &Files,
    tenant_id: TenantId,
    upload: Uuid,
) -> Result<(), FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    let public:Option<Uuid>=sqlx::query_scalar("SELECT public_id FROM files.public_media_intent WHERE tenant_id=$1 AND upload_id=$2 AND state IN ('CANCELLED','REJECTED','REVOKED','COMPENSATED') AND derivative_size>0 AND derivative_reserved_at+interval '60 seconds'<=now()")
        .bind(tenant_id.as_uuid()).bind(upload).fetch_optional(tx.conn()).await?;
    tx.commit().await?;
    let Some(public) = public else { return Ok(()) };
    let Some(store) = files.store_slot().store() else {
        return Err(FilesError::StoreUnavailable);
    };
    let key = crate::store::ObjectKey::public_derivative(tenant_id.as_uuid(), public);
    match store.delete(&key).await {
        Ok(()) | Err(crate::store::StoreError::NotFound) => {}
        Err(_) => return Err(FilesError::StoreUnavailable),
    }
    let mut tx = files.begin(tenant_id).await?;
    attachments::lock_tenant(&mut tx).await?;
    sqlx::query("UPDATE files.public_media_intent SET derivative_size=0,derivative_type=NULL,derivative_digest=NULL,derivative_etag=NULL WHERE tenant_id=$1 AND upload_id=$2 AND state IN ('CANCELLED','REJECTED','REVOKED','COMPENSATED')")
        .bind(tenant_id.as_uuid()).bind(upload).execute(tx.conn()).await?;
    tx.commit().await?;
    Ok(())
}

/// Record a completed/attempted reconciliation without releasing charged historical budget.
pub async fn checked(
    files: &Files,
    tenant_id: TenantId,
    upload: Uuid,
    reconciled: bool,
    compensated: bool,
) -> Result<(), FilesError> {
    let mut tx = files.begin(tenant_id).await?;
    sqlx::query("UPDATE files.public_media_intent SET checked_at=clock_timestamp(),core_reconciled=core_reconciled OR $3,state=CASE WHEN $4 AND state IN ('CANCELLED','REJECTED') AND NOT ever_published THEN 'COMPENSATED' ELSE state END WHERE tenant_id=$1 AND upload_id=$2")
        .bind(tenant_id.as_uuid()).bind(upload).bind(reconciled).bind(compensated).execute(tx.conn()).await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::it::Stack;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    fn policy() -> IntakePolicy {
        let now = jiff::Timestamp::now().as_second();
        IntakePolicy {
            collection_id: Uuid::now_v7(),
            catalog_collection_id: Uuid::now_v7(),
            catalog_record_id: Uuid::now_v7(),
            policy_revision: serde_json::json!({"policy":1,"publication":1,"intake":1,"authorization":1}),
            max_object_bytes: 50,
            max_tenant_bytes: 100,
            max_pending: 2,
            max_daily_attempts: 4,
            max_daily_bytes: 40,
            expires_at: now + 300,
            review_expires_at: now + 600,
            allowed_types: vec!["image/png".into()],
            allow_caption: false,
            moderated: true,
        }
    }

    async fn total(files: &Files, tenant: TenantId) -> u64 {
        let mut tx = files.begin(tenant).await.unwrap();
        let bytes = attachments::tenant_bytes(&mut tx).await.unwrap();
        tx.commit().await.unwrap();
        bytes
    }

    #[sqlx::test(migrations = false)]
    async fn quota_replay_isolation_and_irreversible_publication(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
    ) {
        let stack = Stack::new(pool, connect).await;
        let files = &stack.files;
        let tenant = stack.tenant;
        let policy = policy();
        let hash = "a".repeat(64);
        let intake = Intake {
            collection: "photos",
            name: "private.png",
            size: 20,
            content_type: "image/png",
            sha256: &hash,
            caption: None,
        };
        let (first, second) = tokio::join!(
            reserve(files, tenant, &policy, &intake),
            reserve(files, tenant, &policy, &intake)
        );
        let first = first.unwrap().unwrap();
        let second = second.unwrap().unwrap();
        assert_eq!(total(files, tenant).await, 40);
        assert!(matches!(
            reserve(files, tenant, &policy, &intake).await.unwrap(),
            Err(Refusal::Pending)
        ));
        cancel(
            files,
            tenant,
            second.upload_id,
            kn_audit::Actor::anonymous(),
        )
        .await
        .unwrap();
        assert_eq!(total(files, tenant).await, 20);
        assert!(matches!(
            reserve(files, tenant, &policy, &intake).await.unwrap(),
            Err(Refusal::Bytes)
        ));
        assert!(matches!(
            reserve(files, tenant, &policy, &intake).await.unwrap(),
            Err(Refusal::Attempts)
        ));
        let receipt = Reserved {
            upload_id: first.upload_id,
            receipt_id: Uuid::now_v7(),
            media_record_id: format!("rec_{}", Uuid::now_v7().simple()),
            collection_id: policy.collection_id,
            catalog_record_id: policy.catalog_record_id,
            policy_revision: policy.policy_revision.clone(),
            expires_at: jiff::Timestamp::from_second(policy.expires_at).unwrap(),
        };
        let attachment = bind(files, tenant, &first, &receipt).await.unwrap();
        assert_eq!(attachment.created_by, Creator::Guest);
        assert_eq!(total(files, tenant).await, 20);
        let mut tx = files.begin(tenant).await.unwrap();
        let row = read(&mut tx, first.upload_id, false)
            .await
            .unwrap()
            .unwrap();
        tx.commit().await.unwrap();
        assert!(row.admits_secret(first.secret.expose(), policy.expires_at - 1));
        assert!(!row.admits_secret(second.secret.expose(), policy.expires_at - 1));
        assert!(!row.admits_secret(first.secret.expose(), policy.expires_at));
        assert!(
            terminal_proof(files, stack.other, first.upload_id, receipt.receipt_id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            public(files, tenant, first.public_id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            reserve_derivative(
                files,
                tenant,
                first.upload_id,
                "original",
                81,
                "image/png",
                &hash,
                100
            )
            .await,
            Err(FilesError::StorageFull { .. })
        ));
        reserve_derivative(
            files,
            tenant,
            first.upload_id,
            "original",
            30,
            "image/png",
            &hash,
            100,
        )
        .await
        .unwrap();
        assert_eq!(total(files, tenant).await, 50);
        assert_eq!(
            verified(
                files,
                tenant,
                first.upload_id,
                "derivative",
                true,
                kn_audit::Actor::anonymous()
            )
            .await
            .unwrap(),
            "AWAITING_APPROVAL"
        );
        assert!(
            public(files, tenant, first.public_id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            committing(files, tenant, first.upload_id, false)
                .await
                .is_err()
        );
        committing(files, tenant, first.upload_id, true)
            .await
            .unwrap();
        publish(
            files,
            tenant,
            first.upload_id,
            receipt.receipt_id,
            first.public_id,
            &receipt.media_record_id,
            kn_audit::Actor::user(stack.user),
        )
        .await
        .unwrap();
        assert!(
            public(files, tenant, first.public_id)
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            public(files, stack.other, first.public_id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            revoke(
                files,
                tenant,
                first.public_id,
                receipt.receipt_id,
                kn_audit::Actor::user(stack.user)
            )
            .await
            .unwrap()
        );
        assert!(
            public(files, tenant, first.public_id)
                .await
                .unwrap()
                .is_none()
        );
        let proof = terminal_proof(files, tenant, first.upload_id, receipt.receipt_id)
            .await
            .unwrap()
            .unwrap();
        assert!(proof.ever_published);
        assert_eq!(proof.state, "REVOKED");
        assert!(
            publish(
                files,
                tenant,
                first.upload_id,
                receipt.receipt_id,
                first.public_id,
                &receipt.media_record_id,
                kn_audit::Actor::user(stack.user)
            )
            .await
            .is_err()
        );
        let audit = serde_json::to_string(&stack.audit_payloads().await).unwrap();
        assert!(audit.contains("files.public-media.transition"));
        assert!(!audit.contains("private.png"));
        assert!(!audit.contains(first.secret.expose()));
        assert!(!audit.contains(&hash));
    }
}
