//! Private receipt state. All SQL is tenant scoped, and a mutation holds the policy head followed
//! by its receipt row. The underlying media record is written only through the record pipeline.

use core_authz::error::ApiError;
use core_authz::runtime::public_media::{CurrentPolicy, Revision};
use kn_db::TenantTx;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Clone, sqlx::FromRow)]
pub(super) struct Receipt {
    pub id: Uuid,
    pub upload_id: Uuid,
    pub attachment_id: Uuid,
    pub public_id: Uuid,
    pub collection_id: Uuid,
    pub media_record_id: Uuid,
    pub catalog_collection_id: Uuid,
    pub catalog_reference_field_id: Uuid,
    pub catalog_record_id: Uuid,
    pub source_jti: Uuid,
    pub source_body_sha256: String,
    pub origin: String,
    pub state: String,
    pub owner_user_id: Option<Uuid>,
    pub policy_generation: i64,
    pub publication_generation: i64,
    pub intake_generation: i64,
    pub authorization_generation: i64,
    pub upload_expiry: i64,
    pub reservation_expiry: i64,
    pub original_size: Option<i64>,
    pub original_sha256: Option<String>,
    pub original_content_type: Option<String>,
    pub verified_etag: Option<String>,
    pub committed_row_digest: Option<Vec<u8>>,
    pub committed_row_revision: Option<i64>,
}

impl Receipt {
    pub(super) fn same_binding(&self, current: &CurrentPolicy) -> bool {
        self.collection_id == current.policy.collection_id
            && self.catalog_collection_id == current.policy.catalog_collection_id
            && self.catalog_reference_field_id == current.policy.catalog_reference_field_id
            && self.publication_generation == current.revision.publication
            && u64::try_from(self.authorization_generation).ok() == Some(current.revision.authorization)
    }
    pub(super) fn same_intent_epoch(&self, current: &CurrentPolicy) -> bool {
        self.same_binding(current) && self.intake_generation == current.revision.intake
    }
    pub(super) fn revision(&self) -> Result<Revision, ApiError> {
        Ok(Revision {
            policy: self.policy_generation,
            publication: self.publication_generation,
            intake: self.intake_generation,
            authorization: u64::try_from(self.authorization_generation).map_err(busy)?,
        })
    }
    pub(super) fn reserved(&self, current: &CurrentPolicy) -> Result<Value, ApiError> {
        let media_id = current
            .binding
            .media
            .prefixes
            .wire(current.binding.media.name(), &self.media_record_id.to_string());
        let expires = jiff::Timestamp::from_second(self.upload_expiry).map_err(busy)?;
        Ok(
            json!({ "uploadId": self.upload_id, "receiptId": self.id, "mediaRecordId": media_id,
            "collectionId": self.collection_id, "catalogRecordId": self.catalog_record_id,
            "policyRevision": self.revision()?, "expiresAt": expires.to_string() }),
        )
    }
    pub(super) fn committed(&self, current: &CurrentPolicy) -> Value {
        json!({ "mediaRecordId": current.binding.media.prefixes.wire(current.binding.media.name(), &self.media_record_id.to_string()), "publicId": self.public_id })
    }
}

pub(super) fn busy(error: impl std::fmt::Display) -> ApiError {
    ApiError::busy(&error.to_string())
}
pub(super) fn absent() -> ApiError {
    ApiError::new(
        axum::http::StatusCode::NOT_FOUND,
        "NOT_FOUND",
        "The public media resource is unavailable",
    )
}

macro_rules! columns {
    () => { "id, upload_id, attachment_id, public_id, collection_id, media_record_id, catalog_collection_id, \
      catalog_reference_field_id, catalog_record_id, source_jti, source_body_sha256, origin, state, owner_user_id, \
      policy_generation, publication_generation, intake_generation, authorization_generation, \
      extract(epoch from upload_expires_at)::bigint AS upload_expiry, extract(epoch from reservation_expires_at)::bigint AS reservation_expiry, \
      original_size, original_sha256, original_content_type, verified_etag, committed_row_digest, committed_row_revision" };
}

pub(super) async fn upload(tx: &mut TenantTx<'_>, upload_id: Uuid, lock: bool) -> Result<Option<Receipt>, ApiError> {
    let statement = if lock {
        concat!(
            "SELECT ",
            columns!(),
            " FROM public_media_receipt WHERE tenant_id = $1 AND upload_id = $2 FOR UPDATE"
        )
    } else {
        concat!(
            "SELECT ",
            columns!(),
            " FROM public_media_receipt WHERE tenant_id = $1 AND upload_id = $2"
        )
    };
    sqlx::query_as(statement)
        .bind(tx.tenant().as_uuid())
        .bind(upload_id)
        .fetch_optional(tx.conn())
        .await
        .map_err(busy)
}

pub(super) async fn by_public(tx: &mut TenantTx<'_>, public_id: Uuid, lock: bool) -> Result<Option<Receipt>, ApiError> {
    let statement = if lock {
        concat!(
            "SELECT ",
            columns!(),
            " FROM public_media_receipt WHERE tenant_id = $1 AND public_id = $2 FOR UPDATE"
        )
    } else {
        concat!(
            "SELECT ",
            columns!(),
            " FROM public_media_receipt WHERE tenant_id = $1 AND public_id = $2"
        )
    };
    sqlx::query_as(statement)
        .bind(tx.tenant().as_uuid())
        .bind(public_id)
        .fetch_optional(tx.conn())
        .await
        .map_err(busy)
}

pub(super) async fn by_jti(tx: &mut TenantTx<'_>, jti: Uuid) -> Result<Option<Receipt>, ApiError> {
    sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM public_media_receipt WHERE tenant_id = $1 AND source_jti = $2"
    ))
    .bind(tx.tenant().as_uuid())
    .bind(jti)
    .fetch_optional(tx.conn())
    .await
    .map_err(busy)
}

pub(super) async fn pending(tx: &mut TenantTx<'_>, collection_id: Uuid) -> Result<i64, ApiError> {
    sqlx::query_scalar(
        "SELECT count(*) FROM public_media_receipt WHERE tenant_id = $1 AND collection_id = $2 \
        AND state IN ('RESERVED','AWAITING_APPROVAL') AND reservation_expires_at > now()",
    )
    .bind(tx.tenant().as_uuid())
    .bind(collection_id)
    .fetch_one(tx.conn())
    .await
    .map_err(busy)
}

pub(super) async fn insert(tx: &mut TenantTx<'_>, receipt: &Receipt) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO public_media_receipt (id, tenant_id, upload_id, attachment_id, public_id, collection_id, \
        media_record_id, catalog_collection_id, catalog_reference_field_id, catalog_record_id, source_jti, source_body_sha256, origin, state, owner_user_id, \
        policy_generation, publication_generation, intake_generation, authorization_generation, upload_expires_at, reservation_expires_at, original_size, original_sha256, original_content_type) \
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,to_timestamp($20),to_timestamp($21),$22,$23,$24)")
        .bind(receipt.id).bind(tx.tenant().as_uuid()).bind(receipt.upload_id).bind(receipt.attachment_id).bind(receipt.public_id)
        .bind(receipt.collection_id).bind(receipt.media_record_id).bind(receipt.catalog_collection_id).bind(receipt.catalog_reference_field_id)
        .bind(receipt.catalog_record_id).bind(receipt.source_jti).bind(&receipt.source_body_sha256).bind(&receipt.origin).bind(&receipt.state)
        .bind(receipt.owner_user_id).bind(receipt.policy_generation).bind(receipt.publication_generation).bind(receipt.intake_generation).bind(receipt.authorization_generation)
        .bind(receipt.upload_expiry).bind(receipt.reservation_expiry).bind(receipt.original_size).bind(&receipt.original_sha256).bind(&receipt.original_content_type)
        .execute(tx.conn()).await.map_err(|error| {
            if error.as_database_error().is_some_and(|error| error.is_unique_violation()) { absent() } else { busy(error) }
        })?;
    Ok(())
}

pub(super) async fn committed(
    tx: &mut TenantTx<'_>,
    receipt: &Receipt,
    etag: &str,
    row_digest: &[u8],
    row_revision: Option<i64>,
) -> Result<(), ApiError> {
    let result = sqlx::query("UPDATE public_media_receipt SET state = 'COMMITTED', verified_etag = $3, committed_row_digest = $4, committed_row_revision = $5, updated_at = now() \
        WHERE tenant_id = $1 AND id = $2 AND state = 'RESERVED' AND origin = 'GUEST'")
        .bind(tx.tenant().as_uuid()).bind(receipt.id).bind(etag).bind(row_digest).bind(row_revision).execute(tx.conn()).await.map_err(busy)?;
    if result.rows_affected() != 1 {
        return Err(absent());
    }
    Ok(())
}

pub(super) async fn transition(tx: &mut TenantTx<'_>, receipt: &Receipt, next: &'static str) -> Result<(), ApiError> {
    if next == receipt.state {
        return Ok(());
    }
    let allowed = matches!(
        (receipt.state.as_str(), next),
        ("RESERVED", "CANCELLED" | "REJECTED")
            | ("AWAITING_APPROVAL", "AUTHORIZED" | "REJECTED" | "CANCELLED" | "REVOKED")
            | ("AUTHORIZED" | "COMMITTED", "REVOKED")
            | ("REVOKED" | "COMMITTED", "COMPENSATED")
    );
    if !allowed {
        return Err(absent());
    }
    let result = sqlx::query("UPDATE public_media_receipt SET state = $4, updated_at = now() WHERE tenant_id = $1 AND id = $2 AND state = $3")
        .bind(tx.tenant().as_uuid()).bind(receipt.id).bind(&receipt.state).bind(next).execute(tx.conn()).await.map_err(busy)?;
    if result.rows_affected() != 1 {
        return Err(absent());
    }
    Ok(())
}
