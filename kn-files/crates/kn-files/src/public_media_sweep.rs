//! The native Files sweep's bounded public-media pass. A missing/unavailable authority never
//! becomes permission to remove a Core row. Terminal Files evidence is durable and verified
//! independently by Core before its exact pristine compensation.
use crate::core::CoreError;
use crate::ops::{Files, FilesError};
use crate::public_media_state::{self as state, Intent};
use crate::store::{ObjectKey, StoreError};
use crate::sweep::Budget;
use kn_config::Secret;
use kn_db::TenantId;
use serde_json::{Value, json};
use std::time::Duration;

async fn core(
    files: &Files,
    assertion: &Secret<String>,
    operation: Value,
    budget: &Budget,
) -> Result<Value, CoreError> {
    let Value::Object(operation) = operation else {
        return Err(CoreError::Malformed);
    };
    let remaining = budget.remaining().min(Duration::from_secs(5));
    if remaining.is_zero() {
        return Err(CoreError::Unavailable);
    }
    files
        .core()
        .public_media(assertion, operation, remaining)
        .await
}
async fn load(
    files: &Files,
    tenant: TenantId,
    upload: uuid::Uuid,
) -> Result<Option<Intent>, FilesError> {
    let mut tx = files.begin(tenant).await?;
    let row = state::read(&mut tx, upload, false).await?;
    tx.commit().await?;
    Ok(row)
}

async fn published(
    files: &Files,
    tenant: TenantId,
    assertion: &Secret<String>,
    row: &Intent,
    budget: &Budget,
) -> Result<(), FilesError> {
    let Some(receipt) = row.receipt_id else {
        return Err(FilesError::Unavailable);
    };
    let Some(store) = files.store_slot().store() else {
        return Err(FilesError::StoreUnavailable);
    };
    let key = ObjectKey::public_derivative(tenant.as_uuid(), row.public_id);
    let changed = match store.head(&key).await {
        Ok(head) => {
            row.derivative_etag.as_deref() != Some(&head.etag)
                || u64::try_from(row.derivative_size).ok() != Some(head.size)
                || row
                    .derivative_digest
                    .as_deref()
                    .and_then(crate::store::s3::checksum_b64)
                    != head.checksum_sha256
        }
        Err(StoreError::NotFound) => true,
        Err(_) => false,
    };
    if changed {
        state::revoke(
            files,
            tenant,
            row.public_id,
            receipt,
            kn_audit::Actor::system(),
        )
        .await?;
    }
    match core(
        files,
        assertion,
        json!({"operation":"revokePublication","publicId":row.public_id}),
        budget,
    )
    .await
    {
        Ok(_) => {
            state::revoke(
                files,
                tenant,
                row.public_id,
                receipt,
                kn_audit::Actor::system(),
            )
            .await?;
            state::checked(files, tenant, row.upload_id, true, false).await?;
        }
        Err(CoreError::NotFound | CoreError::Refused(404)) => {
            state::checked(files, tenant, row.upload_id, false, false).await?
        }
        Err(_) => return Err(FilesError::AccessUnavailable),
    }
    Ok(())
}

async fn terminal(
    files: &Files,
    tenant: TenantId,
    assertion: &Secret<String>,
    row: &Intent,
    budget: &Budget,
) -> Result<(), FilesError> {
    let mut reconciled;
    let mut compensated = false;
    if let Some(receipt) = row.receipt_id {
        if row.ever_published || row.origin == "member" {
            // Terminal local proof permits exact Core binding reconciliation even when its
            // existing private parent remains readable. Never compensate a member row.
            reconciled = core(
                files,
                assertion,
                json!({"operation":"revokePublication","publicId":row.public_id}),
                budget,
            )
            .await
            .is_ok();
            if !reconciled {
                reconciled = core(
                    files,
                    assertion,
                    json!({"operation":"cancel","uploadId":row.upload_id,"receiptId":receipt}),
                    budget,
                )
                .await
                .is_ok();
            }
        } else {
            // Only a committed Guest row with a verified private pristine revision and
            // independent terminal proof can be removed. An uncommitted receipt just cancels.
            compensated=core(files,assertion,json!({"operation":"compensatePristine","uploadId":row.upload_id,"receiptId":receipt}),budget).await.is_ok();
            reconciled = compensated
                || core(
                    files,
                    assertion,
                    json!({"operation":"cancel","uploadId":row.upload_id,"receiptId":receipt}),
                    budget,
                )
                .await
                .is_ok();
        }
    } else {
        reconciled = true;
    }
    state::cleanup_original(files, tenant, row.upload_id).await?;
    state::cleanup_derivative(files, tenant, row.upload_id).await?;
    state::checked(files, tenant, row.upload_id, reconciled, compensated).await?;
    // An indeterminate/changed Core row stays terminal and requires operator disposition.
    // The durable un-reconciled receipt is retried without any publication or byte refund.
    Ok(())
}

/// Run a bounded pass in the existing signed sweep. Private terminal rows cannot become live.
pub async fn run(
    files: &Files,
    tenant: TenantId,
    assertion: &Secret<String>,
    budget: &Budget,
) -> Result<bool, FilesError> {
    let batch = state::sweep_batch(files, tenant, 50).await?;
    for row in batch {
        if !budget.left() {
            return Ok(false);
        }
        if row.state == "PUBLISHED" {
            published(files, tenant, assertion, &row, budget).await?;
            continue;
        }
        if matches!(
            row.state.as_str(),
            "RESERVING" | "PENDING" | "AWAITING_APPROVAL" | "READY" | "COMMITTING"
        ) {
            state::expire_intent(files, tenant, row.upload_id).await?;
        }
        let Some(current) = load(files, tenant, row.upload_id).await? else {
            continue;
        };
        if matches!(
            current.state.as_str(),
            "CANCELLED" | "REJECTED" | "REVOKED" | "COMPENSATED"
        ) {
            terminal(files, tenant, assertion, &current, budget).await?;
        }
    }
    Ok(budget.left())
}
