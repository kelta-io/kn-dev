//! The one place that seals and opens a form document's bytes (kn-dev spec p6/17 R31). A key is
//! made ready before the transaction that seals, never inside it (kn-dev spec p10/18 R16), and
//! every failure is `503 DOCUMENT_KEY_UNAVAILABLE`.

use std::sync::Arc;

use axum::http::StatusCode;
use core_api::error::ApiError;
use core_protection::{DocumentSlot, FieldKeys, Owner, PURPOSE_DOCUMENTS, claimed_document_dek};
use kn_config::Secret;
use kn_db::TenantId;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::codes;
use crate::documents::Documents;

/// Plaintext bytes, zeroized on drop.
pub(crate) type Plain = Secret<Zeroizing<Vec<u8>>>;

/// `form_document.answers`.
pub(crate) const ANSWERS: (&str, &str) = ("form_document", "answers");
/// `form_review.content`.
pub(crate) const REVIEW_CONTENT: (&str, &str) = ("form_review", "content");
/// `form_review.pdf`.
pub(crate) const REVIEW_PDF: (&str, &str) = ("form_review", "pdf");
/// `form_evidence.evidence`.
pub(crate) const EVIDENCE: (&str, &str) = ("form_evidence", "evidence");
/// `report_run_result.result` (kn-dev spec p11/02 R28).
pub(crate) const REPORT_RESULT: (&str, &str) = ("report_run_result", "result");
/// `report_draft.content` (kn-dev spec p11/03 R27).
pub(crate) const REPORT_DRAFT: (&str, &str) = ("report_draft", "content");
/// `report_summary.content` (kn-dev spec p11/03 R37).
pub(crate) const REPORT_SUMMARY: (&str, &str) = ("report_summary", "content");
/// `report_file.content` (kn-dev spec p11/05 R15).
pub(crate) const REPORT_FILE: (&str, &str) = ("report_file", "content");
/// `report_delivery_part.content` (kn-dev spec p11/06 R9).
pub(crate) const REPORT_DELIVERY_PART: (&str, &str) = ("report_delivery_part", "content");
/// `document_content.sealed`.
pub(crate) const DOCUMENT: (&str, &str) = ("document_content", "sealed");

/// `503 DOCUMENT_KEY_UNAVAILABLE`: one answer for a revoked, destroyed or unreachable key.
pub(crate) fn unavailable() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        codes::KEY_UNAVAILABLE,
        "the key that protects this content is not available",
    )
    .with_retry_after(5)
}

/// One tenant's sealed columns.
#[derive(Clone)]
pub(crate) struct Sealer {
    keys: Arc<FieldKeys>,
    tenant: Uuid,
}

impl std::fmt::Debug for Sealer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sealer").finish_non_exhaustive()
    }
}

impl Sealer {
    /// The sealer of `tenant`.
    pub(crate) fn new(documents: &Documents, tenant: TenantId) -> Result<Self, ApiError> {
        Self::of(documents.records.engine(), tenant)
    }

    /// The sealer of `tenant` over `engine`'s keys.
    pub(crate) fn of(engine: &core_query::Engine, tenant: TenantId) -> Result<Self, ApiError> {
        let keys = engine.field_keys().ok_or_else(unavailable)?;
        Ok(Self {
            keys: Arc::clone(keys),
            tenant: tenant.as_uuid(),
        })
    }

    /// The sealer of `tenant` over `keys`.
    #[cfg(test)]
    pub(crate) fn with_keys(keys: Arc<FieldKeys>, tenant: Uuid) -> Self {
        Self { keys, tenant }
    }

    /// Makes the tenant's active key ready, before the transaction that seals with it.
    pub(crate) async fn ready(&self) -> Result<(), ApiError> {
        self.keys
            .ensure_seal(Owner::Tenant(self.tenant), PURPOSE_DOCUMENTS)
            .await
            .map_err(|_| unavailable())
    }

    fn slot<'a>(&self, (table, part): (&'a str, &'a str), row: Uuid) -> DocumentSlot<'a> {
        DocumentSlot {
            tenant: self.tenant,
            table,
            row,
            part,
        }
    }

    /// `plain` sealed for `column` of `row`.
    pub(crate) fn seal(&self, column: (&str, &str), row: Uuid, plain: &[u8]) -> Result<Vec<u8>, ApiError> {
        self.keys
            .document_seal(&self.slot(column, row), plain)
            .map_err(|_| unavailable())
    }

    /// `plain` sealed for `column` of `row`, the key made ready with it. Never call it with a
    /// transaction open. A workspace's first key is announced to every pod, its maker included,
    /// which then drops it: a seal that finds it gone makes it ready again.
    pub(crate) async fn sealed(&self, column: (&str, &str), row: Uuid, plain: &[u8]) -> Result<Vec<u8>, ApiError> {
        const TRIES: usize = 3;
        let mut sealed = Err(unavailable());
        for _ in 0..TRIES {
            self.ready().await?;
            sealed = self.seal(column, row, plain);
            if sealed.is_ok() {
                break;
            }
        }
        sealed
    }

    /// The plaintext of `envelope`, read from `column` of `row`. Never call it with a transaction
    /// open: the key may have to be fetched.
    pub(crate) async fn open(&self, column: (&str, &str), row: Uuid, envelope: &[u8]) -> Result<Plain, ApiError> {
        if let Some(dek) = claimed_document_dek(envelope) {
            self.keys
                .ensure_open(Owner::Tenant(self.tenant), dek)
                .await
                .map_err(|_| unavailable())?;
        }
        self.keys
            .document_open(&self.slot(column, row), envelope)
            .map_err(|_| unavailable())
    }
}
