//! The native kn-files public-media receipt capability (p6/15 B4). This route accepts only a
//! verified native signed route or its exact sweep job, never a caller-selected principal,
//! tenant, arbitrary record writer or an ordinary module's recordAccess assertion.

mod auth;
mod contract;
mod store;

use axum::extract::{Request as HttpRequest, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use core_api::RecordsState;
use core_api::records::{self as entry, Gate, Operation};
use core_authz::error::ApiError;
use core_authz::records::{Identity, RecordGate};
use core_authz::runtime::public_media::{self, BindingError, CurrentPolicy};
use core_metadata::store::{Record, Tx};
use core_model::Collection;
use core_modules::ring::Purpose;
use core_settings::public_media::{EffectiveLimits, PublicationMode};
use kn_db::{NodeBinding, TenantScope, TenantTx};
use kn_service::is_internal_caller;
use kn_settings::Registry;
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

use self::auth::{Route, Verified};
use self::contract::{Request, VerifiedBytes};
use self::store::{Receipt, absent, busy};
use super::InternalCalls;

pub(super) const PATH: &str = "/internal/modules/kn-files/public-media";
const MODULE: &str = "kn-files";
const LIMIT_KEYS: [&str; 9] = [
    "files.allowed-types",
    "files.max-upload-bytes",
    "files.max-upload-bytes-ceiling",
    "files.max-tenant-bytes",
    "files.upload-url-ttl-seconds",
    "modules.routes.response-media-types",
    "modules.routes.max-stream-bytes",
    "quota.guest-api-calls-per-day",
    "quota.guest-records-per-day",
];

type Records = RecordsState<RecordGate>;

fn refused(error: BindingError) -> ApiError {
    match error {
        BindingError::Unavailable => busy("authorization"),
        BindingError::Invalid { .. } => absent(),
    }
}
fn record_error(error: core_api::ApiError) -> ApiError {
    if error.status().is_client_error() {
        absent()
    } else {
        busy("record authorization")
    }
}
fn records(calls: &InternalCalls) -> &Records {
    calls.modules.records()
}
async fn audit_transition(
    records: &Records,
    tx: &mut TenantTx<'_>,
    receipt: &Receipt,
    verified: &Verified,
    decision: &str,
) -> Result<kn_outbox::PendingReceipt, ApiError> {
    let queue = records
        .engine()
        .pipeline()
        .emitter()
        .audit()
        .ok_or_else(|| busy("media audit"))?;
    let actor = match verified.member {
        Some(member) => kn_audit::Actor::user(member.user).at(member.binding.node, Some(member.binding.assignment)),
        None if verified.route == Route::Sweep => kn_audit::Actor::system(),
        None => kn_audit::Actor::anonymous(),
    };
    let event = kn_audit::AuditEvent::builder("files.public-media.transition")
        .actor(actor)
        .target(None)
        .details(&kn_audit::details::PublicMediaTransition {
            collection_id: receipt.collection_id,
            upload_id: Some(receipt.upload_id),
            public_id: Some(receipt.public_id),
            receipt_id: Some(receipt.id),
            decision: decision.to_owned(),
        })
        .build()
        .map_err(busy)?;
    core_metadata::audit::record(queue, &mut Tx::Tenant(tx), event)
        .await
        .map_err(busy)
}

async fn commit_transition(
    records: &Records,
    mut tx: TenantTx<'_>,
    receipt: &Receipt,
    verified: &Verified,
    decision: &str,
) -> Result<(), ApiError> {
    let event = audit_transition(records, &mut tx, receipt, verified, decision).await?;
    records
        .engine()
        .pipeline()
        .emitter()
        .outbox()
        .commit(tx, vec![event])
        .await
        .map_err(busy)?;
    Ok(())
}
fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

async fn fresh_limits(records: &Records) -> Result<Arc<Registry>, ApiError> {
    let mut tx = records
        .db()
        .begin_platform_read("kn-core:public-media-limits")
        .await
        .map_err(busy)?;
    let layers = core_settings::layers::read_platform_keys(&mut tx, &LIMIT_KEYS)
        .await
        .map_err(busy)?;
    tx.commit().await.map_err(busy)?;
    Ok(Arc::new(Registry::from_layers(layers)))
}
async fn limits(
    registry: Arc<Registry>,
    tx: &mut TenantTx<'_>,
    current: &CurrentPolicy,
) -> Result<EffectiveLimits, ApiError> {
    let view = core_settings::hooks::view_on(registry, &mut Tx::Tenant(tx))
        .await
        .map_err(busy)?;
    current
        .policy
        .effective_limits(&view, current.index)
        .map_err(|problems| {
            if problems.iter().any(|problem| problem.code == "unavailable") {
                busy("media limits")
            } else {
                absent()
            }
        })
}
async fn current(records: &Records, tx: &mut TenantTx<'_>, id: Uuid, lock: bool) -> Result<CurrentPolicy, ApiError> {
    let authorization = records
        .gate()
        .media_authorization()
        .ok_or_else(|| busy("authorization"))?;
    public_media::current_policy(tx, authorization, id, lock)
        .await
        .map_err(refused)
}
async fn named(records: &Records, tx: &mut TenantTx<'_>, name: &str, lock: bool) -> Result<CurrentPolicy, ApiError> {
    let authorization = records
        .gate()
        .media_authorization()
        .ok_or_else(|| busy("authorization"))?;
    let head: i64 = sqlx::query_scalar("SELECT revision FROM authz_revision WHERE tenant_id = $1")
        .bind(tx.tenant().as_uuid())
        .fetch_one(tx.conn())
        .await
        .map_err(busy)?;
    let id = authorization
        .public_media_collection_id(tx.tenant(), head, name)
        .map_err(refused)?;
    let checked = current(records, tx, id, lock).await?;
    if checked.binding.media.name() != name {
        return Err(absent());
    }
    Ok(checked)
}
fn guest(records: &Records, current: &CurrentPolicy) -> Result<Identity, ApiError> {
    records
        .gate()
        .media_guest_identity(current, None)
        .ok_or_else(|| busy("Guest authorization"))
}
fn wire(collection: &Collection, id: Uuid) -> String {
    collection.prefixes.wire(collection.name(), &id.to_string())
}
fn stored(collection: &Collection, id: &str) -> Result<Uuid, ApiError> {
    collection.prefixes.stored(collection.name(), id).map_err(|_| absent())
}

/// Read exactly the specified record through the ordinary record gate and engine. No unrestricted
/// row access is used for Guest/member decisions, nor is a lookup by display name possible.
async fn read_record(
    records: &Records,
    tx: &mut TenantTx<'_>,
    identity: &Identity,
    collection: &Collection,
    id: Uuid,
) -> Result<Record, ApiError> {
    let gate = records.gate();
    if gate.is_guest(identity) {
        gate.guest_head(identity, tx).await.map_err(record_error)?;
    }
    let caller = gate.caller(identity, tx).await.map_err(record_error)?;
    let evidence = gate
        .authorization(identity, &caller)
        .ok_or_else(|| busy("record authorization"))?;
    let engine = records.engine().with_user_authorization(Some(evidence));
    let read = gate
        .access(&caller, tx, collection, Operation::Read)
        .await
        .map_err(record_error)?;
    engine
        .get(tx, collection, &wire(collection, id), &read)
        .await
        .map_err(|error| record_error(core_api::ApiError::from(error)))
}
async fn guest_parent(
    records: &Records,
    tx: &mut TenantTx<'_>,
    identity: &Identity,
    current: &CurrentPolicy,
    catalog: Uuid,
) -> Result<(), ApiError> {
    read_record(records, tx, identity, &current.binding.catalog, catalog).await?;
    Ok(())
}
async fn guest_media(
    records: &Records,
    tx: &mut TenantTx<'_>,
    identity: &Identity,
    current: &CurrentPolicy,
    media: Uuid,
    catalog: Uuid,
) -> Result<(), ApiError> {
    let row = read_record(records, tx, identity, &current.binding.media, media).await?;
    if row
        .get(&current.binding.catalog_field)
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
        != Some(catalog)
    {
        return Err(absent());
    }
    guest_parent(records, tx, identity, current, catalog).await
}

fn admission_policy(policy: &CurrentPolicy, bounds: &EffectiveLimits, catalog: Uuid) -> Result<Value, ApiError> {
    let expiry = now().saturating_add(i64::try_from(bounds.upload_ttl_seconds).map_err(busy)?);
    let moderated = policy.policy.publication_mode == PublicationMode::Moderated;
    let review_expiry = if moderated {
        expiry.saturating_add(i64::try_from(policy.policy.moderation_ttl_seconds).map_err(busy)?)
    } else {
        expiry
    };
    Ok(
        json!({"collectionId":policy.policy.collection_id, "catalogCollectionId":policy.policy.catalog_collection_id,
        "catalogRecordId":catalog,"policyRevision":policy.revision,"maxObjectBytes":bounds.object_bytes,
        "maxTenantBytes":bounds.tenant_bytes,"maxPending":policy.policy.max_pending,
        "maxDailyAttempts":bounds.daily_attempts,"maxDailyBytes":bounds.daily_bytes,
        "expiresAt":expiry,"reviewExpiresAt":review_expiry,"allowedTypes":policy.policy.allowed_types,
        "allowCaption":policy.policy.allow_caption,"moderated":moderated}),
    )
}

/// Read only the signed intake's known policy and limits so Files can debit its stable policy
/// budget before Core's later durable reservation. No arbitrary collection query or row data.
async fn prepare_intake(records: &Records, scope: &TenantScope, input: &contract::Intake) -> Result<Value, ApiError> {
    let registry = fresh_limits(records).await?;
    let mut tx = records
        .db()
        .begin_tenant_read(scope, NodeBinding::root("kn-core:media-reserve"))
        .await
        .map_err(busy)?;
    let policy = named(records, &mut tx, &input.collection, false).await?;
    if !policy.policy.guest_intake_enabled {
        return Err(absent());
    }
    let bounds = limits(registry, &mut tx, &policy).await?;
    let catalog = stored(&policy.binding.catalog, &input.catalog_key)?;
    let result = admission_policy(&policy, &bounds, catalog)?;
    tx.rollback().await.map_err(busy)?;
    Ok(result)
}

/// Resolve current effective limits only for the exact signed completion's private receipt.
/// A moderated completion cannot skip the current policy and Guest catalog checks merely
/// because it does not yet commit a row. No completion secret reaches Core.
async fn prepare_completion(
    records: &Records,
    scope: &TenantScope,
    upload: Uuid,
    receipt_id: Uuid,
) -> Result<Value, ApiError> {
    let registry = fresh_limits(records).await?;
    let mut tx = records
        .db()
        .begin_tenant_read(scope, NodeBinding::root("kn-core:media-prepare"))
        .await
        .map_err(busy)?;
    let receipt = store::upload(&mut tx, upload, false)
        .await?
        .filter(|r| {
            r.id == receipt_id
                && r.origin == "GUEST"
                && matches!(r.state.as_str(), "RESERVED" | "COMMITTED")
                && r.upload_expiry > now()
        })
        .ok_or_else(absent)?;
    let policy = current(records, &mut tx, receipt.collection_id, false).await?;
    if !policy.policy.guest_intake_enabled || !receipt.same_intent_epoch(&policy) {
        return Err(absent());
    }
    let identity = guest(records, &policy)?;
    guest_parent(records, &mut tx, &identity, &policy, receipt.catalog_record_id).await?;
    if receipt.state == "COMMITTED" {
        if !policy.policy.guest_read_enabled {
            return Err(absent());
        }
        guest_media(
            records,
            &mut tx,
            &identity,
            &policy,
            receipt.media_record_id,
            receipt.catalog_record_id,
        )
        .await?;
    }
    let bounds = limits(registry, &mut tx, &policy).await?;
    if receipt
        .original_size
        .and_then(|n| u64::try_from(n).ok())
        .is_none_or(|size| size > bounds.object_bytes)
        || !receipt
            .original_content_type
            .as_ref()
            .is_some_and(|mime| policy.policy.allowed_types.contains(mime))
    {
        return Err(absent());
    }
    let result = admission_policy(&policy, &bounds, receipt.catalog_record_id)?;
    tx.rollback().await.map_err(busy)?;
    Ok(result)
}

async fn reserve(
    records: &Records,
    scope: &TenantScope,
    verified: &Verified,
    upload: Uuid,
    attachment: Uuid,
    public: Uuid,
    input: contract::Intake,
) -> Result<Value, ApiError> {
    let registry = fresh_limits(records).await?;
    let mut tx = records
        .db()
        .begin_tenant(scope, NodeBinding::root("kn-core:media-reserve"))
        .await
        .map_err(busy)?;
    let policy = named(records, &mut tx, &input.collection, true).await?;
    let bounds = limits(registry, &mut tx, &policy).await?;
    if !policy.policy.guest_intake_enabled
        || input.size > bounds.object_bytes
        || !policy.policy.allowed_types.contains(&input.content_type)
        || (input.caption.is_some() && !policy.policy.allow_caption)
    {
        return Err(absent());
    }
    let catalog = stored(&policy.binding.catalog, &input.catalog_key)?;
    let identity = guest(records, &policy)?;
    guest_parent(records, &mut tx, &identity, &policy, catalog).await?;
    if let Some(existing) = store::by_jti(&mut tx, verified.jti).await? {
        if existing.origin != "GUEST"
            || existing.state != "RESERVED"
            || existing.upload_id != upload
            || existing.attachment_id != attachment
            || existing.public_id != public
            || existing.source_body_sha256 != verified.claims.body_sha256
            || existing.catalog_record_id != catalog
            || !existing.same_intent_epoch(&policy)
            || existing.upload_expiry <= now()
        {
            return Err(absent());
        }
        let answer = existing.reserved(&policy)?;
        tx.commit().await.map_err(busy)?;
        return Ok(answer);
    }
    if u64::try_from(store::pending(&mut tx, policy.policy.collection_id).await?).map_err(busy)?
        >= policy.policy.max_pending
    {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMIT_EXCEEDED",
            "Pending public media limit reached",
        ));
    }
    let expiry = now().saturating_add(i64::try_from(bounds.upload_ttl_seconds).map_err(busy)?);
    let reservation_expiry = if policy.policy.publication_mode == PublicationMode::Moderated {
        expiry.saturating_add(i64::try_from(policy.policy.moderation_ttl_seconds).map_err(busy)?)
    } else {
        expiry
    };
    let receipt = Receipt {
        id: Uuid::now_v7(),
        upload_id: upload,
        attachment_id: attachment,
        public_id: public,
        collection_id: policy.policy.collection_id,
        media_record_id: Uuid::now_v7(),
        catalog_collection_id: policy.policy.catalog_collection_id,
        catalog_reference_field_id: policy.policy.catalog_reference_field_id,
        catalog_record_id: catalog,
        source_jti: verified.jti,
        source_body_sha256: verified.claims.body_sha256.clone(),
        origin: "GUEST".into(),
        state: "RESERVED".into(),
        owner_user_id: None,
        policy_generation: policy.revision.policy,
        publication_generation: policy.revision.publication,
        intake_generation: policy.revision.intake,
        authorization_generation: i64::try_from(policy.revision.authorization).map_err(busy)?,
        upload_expiry: expiry,
        reservation_expiry,
        original_size: Some(i64::try_from(input.size).map_err(busy)?),
        original_sha256: Some(input.sha256),
        original_content_type: Some(input.content_type),
        verified_etag: None,
        committed_row_digest: None,
        committed_row_revision: None,
    };
    store::insert(&mut tx, &receipt).await?;
    let answer = receipt.reserved(&policy)?;
    commit_transition(records, tx, &receipt, verified, "core-reserved").await?;
    Ok(answer)
}

/// The first read locates the receipt and obtains a Guest identity for pre-transaction formula
/// settings. The mutating transaction independently locks and rechecks the current binding and
/// same receipt before the normal pipeline runs once.
async fn prepare_guest(
    records: &Records,
    scope: &TenantScope,
    upload: Uuid,
    receipt_id: Uuid,
) -> Result<(Identity, entry::ToolReady, Uuid), ApiError> {
    let mut tx = records
        .db()
        .begin_tenant_read(scope, NodeBinding::root("kn-core:media-prepare"))
        .await
        .map_err(busy)?;
    let receipt = store::upload(&mut tx, upload, false)
        .await?
        .filter(|receipt| receipt.id == receipt_id && receipt.origin == "GUEST")
        .ok_or_else(absent)?;
    let policy = current(records, &mut tx, receipt.collection_id, false).await?;
    if !receipt.same_intent_epoch(&policy) || !policy.policy.guest_read_enabled || !policy.policy.guest_intake_enabled {
        return Err(absent());
    }
    let identity = records
        .gate()
        .media_guest_identity(&policy, Some(receipt.media_record_id))
        .ok_or_else(|| busy("Guest authorization"))?;
    tx.rollback().await.map_err(busy)?;
    let ready = entry::tool_ready(records, &identity).await.map_err(record_error)?;
    Ok((identity, ready, receipt.collection_id))
}
fn verified_matches(receipt: &Receipt, bytes: &VerifiedBytes) -> bool {
    receipt.attachment_id == bytes.attachment_id
        && receipt.original_size.and_then(|size| u64::try_from(size).ok()) == Some(bytes.size)
        && receipt.original_sha256.as_deref() == Some(bytes.sha256.as_str())
        && receipt.original_content_type.as_deref() == Some(bytes.content_type.as_str())
        && receipt.verified_etag.as_ref().is_none_or(|etag| etag == &bytes.etag)
}
async fn row_revision(tx: &mut TenantTx<'_>, receipt: &Receipt) -> Result<Option<i64>, ApiError> {
    sqlx::query_scalar("SELECT max(version_number)::bigint FROM data_record_version WHERE tenant_id = $1 AND collection_id = $2 AND record_id = $3")
        .bind(tx.tenant().as_uuid()).bind(receipt.collection_id).bind(receipt.media_record_id).fetch_one(tx.conn()).await.map_err(busy)
}

async fn commit_guest(
    records: &Records,
    scope: &TenantScope,
    verified: &Verified,
    upload: Uuid,
    receipt_id: Uuid,
    bytes: VerifiedBytes,
) -> Result<Value, ApiError> {
    let registry = fresh_limits(records).await?;
    let (identity, ready, collection) = prepare_guest(records, scope, upload, receipt_id).await?;
    let moderator = if matches!(verified.route, Route::Approval(_)) {
        Some(member_identity(records, verified)?)
    } else {
        None
    };
    let mut tx = records
        .db()
        .begin_tenant(scope, NodeBinding::root("kn-core:media-commit"))
        .await
        .map_err(busy)?;
    let policy = current(records, &mut tx, collection, true).await?;
    let receipt = store::upload(&mut tx, upload, true)
        .await?
        .filter(|receipt| receipt.id == receipt_id && receipt.origin == "GUEST")
        .ok_or_else(absent)?;
    let bounds = limits(registry, &mut tx, &policy).await?;
    if !receipt.same_intent_epoch(&policy)
        || !policy.policy.guest_read_enabled
        || !policy.policy.guest_intake_enabled
        || !verified_matches(&receipt, &bytes)
        || bytes.size > bounds.object_bytes
        || !policy.policy.allowed_types.contains(&bytes.content_type)
    {
        return Err(absent());
    }
    let automatic =
        policy.policy.publication_mode == PublicationMode::Automatic && matches!(verified.route, Route::Completion(_));
    let moderated = policy.policy.publication_mode == PublicationMode::Moderated && moderator.is_some();
    if !automatic && !moderated {
        return Err(absent());
    }
    if let Some(moderator) = moderator.as_ref() {
        moderator_catalog(records, &mut tx, moderator, &policy, receipt.catalog_record_id).await?;
    }
    guest_parent(records, &mut tx, &identity, &policy, receipt.catalog_record_id).await?;
    if receipt.state == "COMMITTED" {
        guest_media(
            records,
            &mut tx,
            &identity,
            &policy,
            receipt.media_record_id,
            receipt.catalog_record_id,
        )
        .await?;
        return Ok(receipt.committed(&policy));
    }
    if receipt.state != "RESERVED"
        || (automatic && receipt.upload_expiry <= now())
        || (moderated && receipt.reservation_expiry <= now())
    {
        return Err(absent());
    }
    let body = json!({"data": {"type": policy.binding.media.name(), "relationships": {
        (policy.binding.catalog_field.clone()): {"data": {"type": policy.binding.catalog.name(), "id": wire(&policy.binding.catalog, receipt.catalog_record_id)}}
    }}});
    // The normal Guest record path, with the reserved id. No raw row insert or elevated actor.
    let call = entry::ComposedCall {
        slug: identity.slug(),
        collection: policy.binding.media.name(),
        id: Some(receipt.media_record_id),
        body: Bytes::from(body.to_string()),
        request: verified.jti,
    };
    let answer = entry::composed_call(records, &identity, &ready, &mut tx, &call)
        .await
        .map_err(record_error)?;
    guest_media(
        records,
        &mut tx,
        &identity,
        &policy,
        receipt.media_record_id,
        receipt.catalog_record_id,
    )
    .await?;
    let row = core_metadata::store::find(
        &mut Tx::Tenant(&mut tx),
        &policy.binding.media,
        receipt.media_record_id,
        false,
    )
    .await
    .map_err(busy)?
    .ok_or_else(absent)?;
    let revision = row_revision(&mut tx, &receipt).await?;
    store::committed(
        &mut tx,
        &receipt,
        &bytes.etag,
        &core_metadata::pipeline::public_media_record_digest(&row),
        revision,
    )
    .await?;
    let reply = receipt.committed(&policy);
    let mut pending = answer.pending;
    pending.push(audit_transition(records, &mut tx, &receipt, verified, "core-committed").await?);
    records
        .engine()
        .pipeline()
        .emitter()
        .outbox()
        .commit(tx, pending)
        .await
        .map_err(busy)?;
    Ok(reply)
}

async fn published(records: &Records, scope: &TenantScope, route: &Route, ids: &[Uuid]) -> Result<Value, ApiError> {
    let registry = fresh_limits(records).await?;
    let mut tx = records
        .db()
        .begin_tenant_read(scope, NodeBinding::root("kn-core:media-public-read"))
        .await
        .map_err(busy)?;
    let binding = if let Route::List {
        collection,
        catalog_key,
    } = route
    {
        let policy = named(records, &mut tx, collection, false).await?;
        if !policy.policy.guest_read_enabled {
            return Err(absent());
        }
        limits(registry.clone(), &mut tx, &policy).await?;
        let catalog = stored(&policy.binding.catalog, catalog_key)?;
        let identity = guest(records, &policy)?;
        guest_parent(records, &mut tx, &identity, &policy, catalog).await?;
        Some(
            json!({"collectionId":policy.policy.collection_id,"catalogRecordId":catalog,"policyRevision":policy.revision}),
        )
    } else {
        None
    };
    let mut answers = Vec::with_capacity(ids.len());
    for public_id in ids {
        let decision = async {
            let receipt = store::by_public(&mut tx, *public_id, false).await?.ok_or_else(absent)?;
            if !matches!(receipt.state.as_str(), "COMMITTED" | "AUTHORIZED") {
                return Err(absent());
            }
            let policy = current(records, &mut tx, receipt.collection_id, false).await?;
            let bounds = limits(registry.clone(), &mut tx, &policy).await?;
            if !policy.policy.guest_read_enabled || !receipt.same_binding(&policy) {
                return Err(absent());
            }
            if let Route::List {
                collection,
                catalog_key,
            } = route
                && (policy.binding.media.name() != collection
                    || stored(&policy.binding.catalog, catalog_key)? != receipt.catalog_record_id)
            {
                return Err(absent());
            }
            let identity = guest(records, &policy)?;
            guest_media(
                records,
                &mut tx,
                &identity,
                &policy,
                receipt.media_record_id,
                receipt.catalog_record_id,
            )
            .await?;
            Ok((
                bounds.object_bytes,
                policy.policy.allow_caption,
                policy.policy.allowed_types.clone(),
            ))
        }
        .await;
        let decision = match decision {
            Ok(value) => Some(value),
            Err(error) if error.status().is_client_error() => None,
            Err(error) => return Err(error),
        };
        answers.push(
            json!({"publicId":public_id,"allowed":decision.is_some(),"maxObjectBytes":decision.as_ref().map(|item|item.0),"allowCaption":decision.as_ref().is_some_and(|item|item.1),"allowedTypes":decision.map(|item|item.2).unwrap_or_default()}),
        );
    }
    tx.rollback().await.map_err(busy)?;
    Ok(json!({"records": answers,"binding":binding}))
}

fn member_identity(records: &Records, verified: &Verified) -> Result<Identity, ApiError> {
    let member = verified.member.ok_or_else(absent)?;
    records
        .gate()
        .bound_run_identity(verified.tenant, member.user, None, member.binding)
        .ok_or_else(absent)
}
async fn moderate(records: &Records, tx: &mut TenantTx<'_>, identity: &Identity) -> Result<(), ApiError> {
    let gate = records.gate();
    let caller = gate.caller(identity, tx).await.map_err(record_error)?;
    for permission in ["API_ACCESS", "KN_FILES__USE", "CUSTOMIZE_APPLICATION"] {
        if !gate.permission_result(&caller, permission).map_err(record_error)? {
            return Err(absent());
        }
    }
    Ok(())
}
async fn moderator_catalog(
    records: &Records,
    tx: &mut TenantTx<'_>,
    identity: &Identity,
    policy: &CurrentPolicy,
    catalog: Uuid,
) -> Result<(), ApiError> {
    moderate(records, tx, identity).await?;
    read_record(records, tx, identity, &policy.binding.catalog, catalog).await?;
    Ok(())
}

async fn member_update(
    records: &Records,
    tx: &mut TenantTx<'_>,
    identity: &Identity,
    collection: &Collection,
    id: Uuid,
) -> Result<Record, ApiError> {
    let gate = records.gate();
    let caller = gate.caller(identity, tx).await.map_err(record_error)?;
    for permission in ["API_ACCESS", "KN_FILES__USE"] {
        if !gate.permission_result(&caller, permission).map_err(record_error)? {
            return Err(absent());
        }
    }
    let evidence = gate
        .authorization(identity, &caller)
        .ok_or_else(|| busy("member authorization"))?;
    let engine = records.engine().with_user_authorization(Some(evidence));
    let read = gate
        .access(&caller, tx, collection, Operation::Read)
        .await
        .map_err(record_error)?;
    let id = wire(collection, id);
    let row = engine
        .get(tx, collection, &id, &read)
        .await
        .map_err(|error| record_error(core_api::ApiError::from(error)))?;
    let admitted = entry::admit_update(gate, &engine, tx, &caller, collection, &id, None, None)
        .await
        .map_err(record_error)?;
    core_metadata::placement::stored_frozen(&mut Tx::Tenant(tx), collection, &admitted, false)
        .await
        .map_err(|error| record_error(core_api::ApiError::from(error)))?;
    Ok(row)
}

fn catalog_of(row: &Record, current: &CurrentPolicy) -> Result<Uuid, ApiError> {
    row.get(&current.binding.catalog_field)
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(absent)
}

/// Resolve a member's actual catalog relationship under the normal read/update decision.
/// Files uses the returned stable policy before reserving derivative bytes; register repeats
/// the same binding under the receipt and policy locks.
async fn prepare_publication(
    records: &Records,
    scope: &TenantScope,
    verified: &Verified,
    input: &contract::Publication,
) -> Result<Value, ApiError> {
    let registry = fresh_limits(records).await?;
    let identity = member_identity(records, verified)?;
    let mut tx = records
        .db()
        .begin_tenant(scope, NodeBinding::root("kn-core:media-register"))
        .await
        .map_err(busy)?;
    let policy = named(records, &mut tx, &input.collection, false).await?;
    let bounds = limits(registry, &mut tx, &policy).await?;
    if !policy.policy.guest_read_enabled {
        return Err(absent());
    }
    let media = stored(&policy.binding.media, &input.record)?;
    let row = member_update(records, &mut tx, &identity, &policy.binding.media, media).await?;
    let catalog = catalog_of(&row, &policy)?;
    let guest_identity = guest(records, &policy)?;
    guest_media(records, &mut tx, &guest_identity, &policy, media, catalog).await?;
    let result =
        json!({"policy":admission_policy(&policy,&bounds,catalog)?,"catalogKey":wire(&policy.binding.catalog,catalog)});
    tx.rollback().await.map_err(busy)?;
    Ok(result)
}

fn member_receipt(receipt: &Receipt) -> Result<Value, ApiError> {
    Ok(
        json!({ "receiptId": receipt.id, "publicId": receipt.public_id, "policyRevision": receipt.revision()?, "state": receipt.state }),
    )
}

// Keep each signed request binding explicit at the receipt boundary.
#[allow(clippy::too_many_arguments)]
async fn register_member(
    records: &Records,
    scope: &TenantScope,
    verified: &Verified,
    upload: Uuid,
    public: Uuid,
    attachment: Uuid,
    collection: &str,
    media_key: &str,
    catalog_key: &str,
) -> Result<Value, ApiError> {
    let registry = fresh_limits(records).await?;
    let identity = member_identity(records, verified)?;
    let owner = verified.member.ok_or_else(absent)?.user;
    let mut tx = records
        .db()
        .begin_tenant(scope, NodeBinding::root("kn-core:media-register"))
        .await
        .map_err(busy)?;
    let policy = named(records, &mut tx, collection, true).await?;
    limits(registry, &mut tx, &policy).await?;
    if !policy.policy.guest_read_enabled {
        return Err(absent());
    }
    let media = stored(&policy.binding.media, media_key)?;
    let catalog = stored(&policy.binding.catalog, catalog_key)?;
    let row = member_update(records, &mut tx, &identity, &policy.binding.media, media).await?;
    if catalog_of(&row, &policy)? != catalog {
        return Err(absent());
    }
    let guest_identity = guest(records, &policy)?;
    guest_media(records, &mut tx, &guest_identity, &policy, media, catalog).await?;
    if let Some(existing) = store::by_jti(&mut tx, verified.jti).await? {
        if existing.origin != "MEMBER"
            || !matches!(existing.state.as_str(), "AWAITING_APPROVAL" | "AUTHORIZED")
            || existing.upload_id != upload
            || existing.public_id != public
            || existing.attachment_id != attachment
            || existing.owner_user_id != Some(owner)
            || existing.source_body_sha256 != verified.claims.body_sha256
            || existing.media_record_id != media
            || existing.catalog_record_id != catalog
            || !existing.same_intent_epoch(&policy)
        {
            return Err(absent());
        }
        return member_receipt(&existing);
    }
    let moderated = policy.policy.publication_mode == PublicationMode::Moderated;
    if moderated
        && u64::try_from(store::pending(&mut tx, policy.policy.collection_id).await?).map_err(busy)?
            >= policy.policy.max_pending
    {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMIT_EXCEEDED",
            "Pending public media limit reached",
        ));
    }
    let expiry = now().saturating_add(i64::try_from(policy.policy.moderation_ttl_seconds).map_err(busy)?);
    let receipt = Receipt {
        id: Uuid::now_v7(),
        upload_id: upload,
        attachment_id: attachment,
        public_id: public,
        collection_id: policy.policy.collection_id,
        media_record_id: media,
        catalog_collection_id: policy.policy.catalog_collection_id,
        catalog_reference_field_id: policy.policy.catalog_reference_field_id,
        catalog_record_id: catalog,
        source_jti: verified.jti,
        source_body_sha256: verified.claims.body_sha256.clone(),
        origin: "MEMBER".into(),
        state: if moderated {
            "AWAITING_APPROVAL".into()
        } else {
            "AUTHORIZED".into()
        },
        owner_user_id: Some(owner),
        policy_generation: policy.revision.policy,
        publication_generation: policy.revision.publication,
        intake_generation: policy.revision.intake,
        authorization_generation: i64::try_from(policy.revision.authorization).map_err(busy)?,
        upload_expiry: expiry,
        reservation_expiry: expiry,
        original_size: None,
        original_sha256: None,
        original_content_type: None,
        verified_etag: None,
        committed_row_digest: None,
        committed_row_revision: None,
    };
    store::insert(&mut tx, &receipt).await?;
    let answer = member_receipt(&receipt)?;
    commit_transition(records, tx, &receipt, verified, "core-registered").await?;
    Ok(answer)
}

async fn review_access(
    records: &Records,
    tx: &mut TenantTx<'_>,
    moderator: &Identity,
    policy: &CurrentPolicy,
    receipt: &Receipt,
) -> Result<(), ApiError> {
    if !receipt.same_intent_epoch(policy)
        || !matches!(receipt.state.as_str(), "RESERVED" | "AWAITING_APPROVAL")
        || receipt.reservation_expiry <= now()
    {
        return Err(absent());
    }
    moderator_catalog(records, tx, moderator, policy, receipt.catalog_record_id).await?;
    if receipt.origin == "MEMBER" {
        let row = read_record(records, tx, moderator, &policy.binding.media, receipt.media_record_id).await?;
        if catalog_of(&row, policy)? != receipt.catalog_record_id {
            return Err(absent());
        }
    }
    Ok(())
}
async fn review(records: &Records, scope: &TenantScope, verified: &Verified, ids: &[Uuid]) -> Result<Value, ApiError> {
    let moderator = member_identity(records, verified)?;
    let mut tx = records
        .db()
        .begin_tenant_read(scope, NodeBinding::root("kn-core:media-review"))
        .await
        .map_err(busy)?;
    moderate(records, &mut tx, &moderator).await?;
    let binding = if let Route::ReviewList { collection, .. } = &verified.route {
        let policy = named(records, &mut tx, collection, false).await?;
        Some(json!({"collectionId":policy.policy.collection_id,"policyRevision":policy.revision}))
    } else {
        None
    };
    let mut answers = Vec::with_capacity(ids.len());
    for id in ids {
        let result = async {
            let receipt = store::upload(&mut tx, *id, false).await?.ok_or_else(absent)?;
            let policy = current(records, &mut tx, receipt.collection_id, false).await?;
            if let Route::ReviewList { collection, .. } = &verified.route
                && policy.binding.media.name() != collection
            {
                return Err(absent());
            }
            let published = matches!(verified.route, Route::ReviewList { published: true, .. })
                || matches!(verified.route, Route::Approval(_) | Route::ReviewContent(_))
                    && matches!(receipt.state.as_str(), "COMMITTED" | "AUTHORIZED");
            if published {
                if !matches!(receipt.state.as_str(), "COMMITTED" | "AUTHORIZED") || !receipt.same_binding(&policy) {
                    return Err(absent());
                }
                moderator_catalog(records, &mut tx, &moderator, &policy, receipt.catalog_record_id).await?;
                let row = read_record(
                    records,
                    &mut tx,
                    &moderator,
                    &policy.binding.media,
                    receipt.media_record_id,
                )
                .await?;
                if catalog_of(&row, &policy)? != receipt.catalog_record_id {
                    return Err(absent());
                }
            } else {
                review_access(records, &mut tx, &moderator, &policy, &receipt).await?;
            }
            Ok((
                wire(&policy.binding.catalog, receipt.catalog_record_id),
                policy.binding.catalog.name().to_owned(),
            ))
        }
        .await;
        let parent = match result {
            Ok(parent) => Some(parent),
            Err(error) if error.status().is_client_error() => None,
            Err(error) => return Err(error),
        };
        answers.push(json!({"uploadId":id,"allowed":parent.is_some(),"catalogRecord":parent.as_ref().map(|value|&value.0),"catalogCollection":parent.as_ref().map(|value|&value.1)}));
    }
    tx.rollback().await.map_err(busy)?;
    Ok(json!({"records": answers,"binding":binding}))
}

async fn approve_member(
    records: &Records,
    scope: &TenantScope,
    verified: &Verified,
    upload: Uuid,
    receipt_id: Uuid,
    decision: contract::Decision,
) -> Result<Value, ApiError> {
    let registry = fresh_limits(records).await?;
    let moderator = member_identity(records, verified)?;
    let mut tx = records
        .db()
        .begin_tenant(scope, NodeBinding::root("kn-core:media-approval"))
        .await
        .map_err(busy)?;
    let initial = store::upload(&mut tx, upload, false)
        .await?
        .filter(|receipt| receipt.id == receipt_id && receipt.origin == "MEMBER")
        .ok_or_else(absent)?;
    let policy = current(records, &mut tx, initial.collection_id, true).await?;
    let receipt = store::upload(&mut tx, upload, true)
        .await?
        .filter(|receipt| receipt.id == receipt_id && receipt.origin == "MEMBER")
        .ok_or_else(absent)?;
    moderator_catalog(records, &mut tx, &moderator, &policy, receipt.catalog_record_id).await?;
    let target = match decision {
        contract::Decision::Approve => "AUTHORIZED",
        contract::Decision::Reject => "REJECTED",
    };
    if receipt.state == target {
        return member_receipt(&receipt);
    }
    review_access(records, &mut tx, &moderator, &policy, &receipt).await?;
    if decision == contract::Decision::Approve {
        limits(registry, &mut tx, &policy).await?;
        if !policy.policy.guest_read_enabled || policy.policy.publication_mode != PublicationMode::Moderated {
            return Err(absent());
        }
        let guest_identity = guest(records, &policy)?;
        guest_media(
            records,
            &mut tx,
            &guest_identity,
            &policy,
            receipt.media_record_id,
            receipt.catalog_record_id,
        )
        .await?;
    }
    store::transition(&mut tx, &receipt, target).await?;
    let mut answer = member_receipt(&receipt)?;
    answer["state"] = json!(target);
    commit_transition(
        records,
        tx,
        &receipt,
        verified,
        if target == "AUTHORIZED" {
            "core-approved"
        } else {
            "core-rejected"
        },
    )
    .await?;
    Ok(answer)
}

/// Close a receipt under its durable head even if the setting has been withdrawn. Cancellation is
/// a narrowing operation; no current positive permission is inferred from a stale receipt.
async fn lock_head(tx: &mut TenantTx<'_>, collection: Uuid) -> Result<(), ApiError> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM public_media_policy_head WHERE tenant_id = $1 AND collection_id = $2 FOR UPDATE",
    )
    .bind(tx.tenant().as_uuid())
    .bind(collection)
    .fetch_one(tx.conn())
    .await
    .map_err(busy)?;
    Ok(())
}
async fn cancel(
    calls: &InternalCalls,
    scope: &TenantScope,
    verified: &Verified,
    upload: Uuid,
    receipt_id: Uuid,
) -> Result<Value, ApiError> {
    let records = records(calls);
    let terminal = if verified.route == Route::Sweep {
        let mut read = records
            .db()
            .begin_tenant_read(scope, NodeBinding::root("kn-core:media-cancel"))
            .await
            .map_err(busy)?;
        let initial = store::upload(&mut read, upload, false)
            .await?
            .filter(|r| r.id == receipt_id)
            .ok_or_else(absent)?;
        read.rollback().await.map_err(busy)?;
        if matches!(initial.state.as_str(), "CANCELLED" | "REJECTED") {
            return Ok(json!({"state":initial.state}));
        }
        if initial.reservation_expiry <= now() {
            true
        } else {
            terminal_proof(calls, verified, &initial).await.is_ok()
        }
    } else {
        false
    };
    let mut tx = records
        .db()
        .begin_tenant(scope, NodeBinding::root("kn-core:media-cancel"))
        .await
        .map_err(busy)?;
    let initial = store::upload(&mut tx, upload, false)
        .await?
        .filter(|receipt| receipt.id == receipt_id)
        .ok_or_else(absent)?;
    let moderator = if matches!(verified.route, Route::Approval(_)) {
        Some(member_identity(records, verified)?)
    } else {
        None
    };
    if let Some(moderator) = moderator.as_ref() {
        let policy = current(records, &mut tx, initial.collection_id, true).await?;
        moderator_catalog(records, &mut tx, moderator, &policy, initial.catalog_record_id).await?;
    } else {
        lock_head(&mut tx, initial.collection_id).await?;
    }
    let receipt = store::upload(&mut tx, upload, true)
        .await?
        .filter(|receipt| receipt.id == receipt_id)
        .ok_or_else(absent)?;
    if matches!(receipt.state.as_str(), "CANCELLED" | "REJECTED") {
        return Ok(json!({"state": receipt.state}));
    }
    if !matches!(receipt.state.as_str(), "RESERVED" | "AWAITING_APPROVAL") {
        return Err(absent());
    }
    if matches!(verified.route, Route::Completion(_)) && receipt.origin != "GUEST" {
        return Err(absent());
    }
    if verified.route == Route::Sweep && receipt.reservation_expiry > now() && !terminal {
        return Err(absent());
    }
    let target = if moderator.is_some() { "REJECTED" } else { "CANCELLED" };
    store::transition(&mut tx, &receipt, target).await?;
    commit_transition(
        records,
        tx,
        &receipt,
        verified,
        if target == "REJECTED" {
            "core-rejected"
        } else {
            "core-cancelled"
        },
    )
    .await?;
    Ok(json!({"state": target}))
}

async fn revoke(
    calls: &InternalCalls,
    scope: &TenantScope,
    verified: &Verified,
    public: Uuid,
) -> Result<Value, ApiError> {
    let records = records(calls);
    let terminal = if verified.route == Route::Sweep {
        let mut read = records
            .db()
            .begin_tenant_read(scope, NodeBinding::root("kn-core:media-revoke"))
            .await
            .map_err(busy)?;
        let initial = store::by_public(&mut read, public, false).await?.ok_or_else(absent)?;
        read.rollback().await.map_err(busy)?;
        if matches!(
            initial.state.as_str(),
            "REVOKED" | "CANCELLED" | "REJECTED" | "COMPENSATED"
        ) {
            return Ok(json!({"state":initial.state}));
        }
        match terminal_proof(calls, verified, &initial).await {
            Ok(_) => true,
            Err(error) if error.status().is_client_error() => false,
            Err(_) => false,
        }
    } else {
        false
    };
    let mut tx = records
        .db()
        .begin_tenant(scope, NodeBinding::root("kn-core:media-revoke"))
        .await
        .map_err(busy)?;
    let initial = store::by_public(&mut tx, public, false).await?.ok_or_else(absent)?;
    if terminal {
        lock_head(&mut tx, initial.collection_id).await?;
    } else if verified.route == Route::Sweep {
        // A job can close an expired/invalidated binding or one whose precise current Guest
        // parent checks refuse. An unknown/unavailable check is never a reason to revoke/delete.
        let checked = match current(records, &mut tx, initial.collection_id, true).await {
            Err(error) if error.status().is_client_error() => {
                lock_head(&mut tx, initial.collection_id).await?;
                false
            }
            Err(error) => return Err(error),
            Ok(policy) => {
                if !policy.policy.guest_read_enabled
                    || !initial.same_binding(&policy)
                    || (initial.state == "AWAITING_APPROVAL" && initial.reservation_expiry <= now())
                {
                    false
                } else {
                    let identity = guest(records, &policy)?;
                    match guest_media(
                        records,
                        &mut tx,
                        &identity,
                        &policy,
                        initial.media_record_id,
                        initial.catalog_record_id,
                    )
                    .await
                    {
                        Ok(()) => true,
                        Err(error) if error.status().is_client_error() => false,
                        Err(error) => return Err(error),
                    }
                }
            }
        };
        if checked {
            return Err(absent());
        }
    } else {
        let identity = member_identity(records, verified)?;
        let policy = current(records, &mut tx, initial.collection_id, true).await?;
        let update = member_update(
            records,
            &mut tx,
            &identity,
            &policy.binding.media,
            initial.media_record_id,
        )
        .await;
        match update {
            Ok(_) => {}
            Err(error) if error.status().is_client_error() => {
                moderator_catalog(records, &mut tx, &identity, &policy, initial.catalog_record_id).await?;
                read_record(
                    records,
                    &mut tx,
                    &identity,
                    &policy.binding.media,
                    initial.media_record_id,
                )
                .await?;
            }
            Err(error) => return Err(error),
        }
    }
    let receipt = store::by_public(&mut tx, public, true).await?.ok_or_else(absent)?;
    if matches!(
        receipt.state.as_str(),
        "REVOKED" | "CANCELLED" | "REJECTED" | "COMPENSATED"
    ) {
        return Ok(json!({"state": receipt.state}));
    }
    store::transition(&mut tx, &receipt, "REVOKED").await?;
    commit_transition(records, tx, &receipt, verified, "core-revoked").await?;
    Ok(json!({"state":"REVOKED"}))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TerminalProof {
    upload_id: Uuid,
    receipt_id: Uuid,
    attachment_id: Uuid,
    public_id: Uuid,
    collection_id: Uuid,
    media_record_id: String,
    catalog_record_id: Uuid,
    state: String,
    ever_published: bool,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ProofOutput {
    proof: Option<TerminalProof>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ProofAnswer {
    output: ProofOutput,
}

/// Native Core signs a fresh exact Files job call to read its independent immutable terminal
/// tombstone. The original sweep assertion authorizes only this exact existing Core receipt.
async fn terminal_proof(
    calls: &InternalCalls,
    verified: &Verified,
    receipt: &Receipt,
) -> Result<TerminalProof, ApiError> {
    use core_modules::{call::Body, native};
    let version = native::distribution(&calls.modules, MODULE)
        .await
        .map_err(busy)?
        .ok_or_else(absent)?;
    native::admit(
        calls.modules.native(),
        Some(&version),
        MODULE,
        native::Capability::Job("public-media-proof"),
    )
    .map_err(busy)?;
    let native_client = calls.modules.native().ok_or_else(|| busy("native Files proof"))?;
    let slug = verified
        .claims
        .tenant_slug
        .as_deref()
        .ok_or_else(ApiError::unauthorized)?;
    let body=Bytes::from(serde_json::to_vec(&json!({"runId":Uuid::now_v7(),"job":"public-media-proof","parameters":{"uploadId":receipt.upload_id,"receiptId":receipt.id},"settings":{},"timeoutMs":5000})).map_err(busy)?);
    let request = native::NativeRequest {
        module_id: MODULE,
        scope: native::Scope::Tenant {
            id: verified.tenant.as_uuid(),
            slug,
        },
        method: http::Method::POST,
        path: "/jobs/public-media-proof",
        query: None,
        body: Some(Body {
            content_type: "application/json",
            bytes: body,
        }),
        idempotency_key: None,
        caller: None,
        traceparent: None,
        route: None,
        headers: Vec::new(),
    };
    let response = native_client
        .send(
            request,
            kn_egress::Limits {
                connect: std::time::Duration::from_secs(2),
                total: std::time::Duration::from_secs(5),
                max_body: 4096,
            },
        )
        .await
        .map_err(busy)?;
    if !response.status.is_success() {
        return Err(busy("native Files proof"));
    }
    let proof = serde_json::from_slice::<ProofAnswer>(&response.body)
        .map_err(busy)?
        .output
        .proof
        .ok_or_else(absent)?;
    if proof.upload_id != receipt.upload_id
        || proof.receipt_id != receipt.id
        || proof.attachment_id != receipt.attachment_id
        || proof.public_id != receipt.public_id
        || proof.collection_id != receipt.collection_id
        || proof.catalog_record_id != receipt.catalog_record_id
        || !matches!(
            proof.state.as_str(),
            "CANCELLED" | "REJECTED" | "REVOKED" | "COMPENSATED"
        )
    {
        return Err(absent());
    }
    Ok(proof)
}

async fn compensate(
    calls: &InternalCalls,
    scope: &TenantScope,
    verified: &Verified,
    upload: Uuid,
    receipt_id: Uuid,
) -> Result<Value, ApiError> {
    let records = records(calls);
    let mut tx = records
        .db()
        .begin_tenant_read(scope, NodeBinding::root("kn-core:media-compensate"))
        .await
        .map_err(busy)?;
    let receipt = store::upload(&mut tx, upload, false)
        .await?
        .filter(|r| {
            r.id == receipt_id
                && r.origin == "GUEST"
                && matches!(r.state.as_str(), "COMMITTED" | "REVOKED" | "COMPENSATED")
        })
        .ok_or_else(absent)?;
    tx.rollback().await.map_err(busy)?;
    if receipt.state == "COMPENSATED" {
        return Ok(json!({"state":"COMPENSATED"}));
    }
    let proof = terminal_proof(calls, verified, &receipt).await?;
    if proof.ever_published || proof.state == "REVOKED" {
        return Err(absent());
    }
    // Files terminal evidence is irreversible. No remote call occurs inside this tenant write.
    let mut tx = records
        .db()
        .begin_tenant(scope, NodeBinding::root("kn-core:media-compensate"))
        .await
        .map_err(busy)?;
    let policy = current(records, &mut tx, receipt.collection_id, true).await?;
    let receipt = store::upload(&mut tx, upload, true)
        .await?
        .filter(|r| {
            r.id == receipt_id
                && r.origin == "GUEST"
                && matches!(r.state.as_str(), "COMMITTED" | "REVOKED" | "COMPENSATED")
        })
        .ok_or_else(absent)?;
    if receipt.state == "COMPENSATED" {
        return Ok(json!({"state":"COMPENSATED"}));
    }
    if proof.media_record_id != wire(&policy.binding.media, receipt.media_record_id)
        || policy.policy.catalog_collection_id != receipt.catalog_collection_id
        || policy.policy.catalog_reference_field_id != receipt.catalog_reference_field_id
    {
        return Err(absent());
    }
    let digest = receipt.committed_row_digest.as_deref().ok_or_else(absent)?;
    let revision = receipt.committed_row_revision.ok_or_else(absent)?;
    let row = core_metadata::store::find(
        &mut Tx::Tenant(&mut tx),
        &policy.binding.media,
        receipt.media_record_id,
        true,
    )
    .await
    .map_err(busy)?;
    let mut pending = Vec::new();
    if let Some(row) = row {
        if catalog_of(&row, &policy)? != receipt.catalog_record_id
            || core_metadata::pipeline::public_media_record_digest(&row).as_slice() != digest
            || row_revision(&mut tx, &receipt).await? != Some(revision)
        {
            return Err(absent());
        }
        let written = records
            .engine()
            .pipeline()
            .delete_public_media_pristine(
                &mut Tx::Tenant(&mut tx),
                &policy.binding.media,
                receipt.media_record_id,
                digest,
            )
            .await
            .map_err(|error| record_error(core_api::ApiError::from(error)))?;
        pending.extend(written.pending);
    }
    store::transition(&mut tx, &receipt, "COMPENSATED").await?;
    pending.push(audit_transition(records, &mut tx, &receipt, verified, "core-compensated").await?);
    records
        .engine()
        .pipeline()
        .emitter()
        .outbox()
        .commit(tx, pending)
        .await
        .map_err(busy)?;
    Ok(json!({"state":"COMPENSATED"}))
}

async fn execute(calls: &InternalCalls, verified: &Verified, request: Request) -> Result<Value, ApiError> {
    let records = records(calls);
    let Some(tenant) = calls.tenants.get(verified.tenant).filter(|tenant| tenant.is_routable()) else {
        return Err(ApiError::unauthorized());
    };
    if verified.claims.tenant_slug.as_deref() != Some(tenant.slug.as_str()) {
        return Err(ApiError::unauthorized());
    }
    let scope = tenant.scope();
    match request {
        Request::PreparePublication { body, .. } => {
            prepare_publication(
                records,
                &scope,
                verified,
                &contract::publication(&body, &verified.claims.body_sha256)?,
            )
            .await
        }
        Request::PrepareIntake { body, .. } => {
            prepare_intake(records, &scope, &contract::intake(&body, &verified.claims.body_sha256)?).await
        }
        Request::PrepareCompletion {
            upload_id, receipt_id, ..
        } => prepare_completion(records, &scope, upload_id, receipt_id).await,
        Request::Reserve {
            upload_id,
            attachment_id,
            public_id,
            body,
            ..
        } => {
            reserve(
                records,
                &scope,
                verified,
                upload_id,
                attachment_id,
                public_id,
                contract::intake(&body, &verified.claims.body_sha256)?,
            )
            .await
        }
        Request::Commit {
            upload_id,
            receipt_id,
            verified: bytes,
            ..
        } => commit_guest(records, &scope, verified, upload_id, receipt_id, bytes).await,
        Request::RegisterPublication {
            upload_id,
            public_id,
            attachment_id,
            collection,
            record,
            catalog_key,
            ..
        } => {
            register_member(
                records,
                &scope,
                verified,
                upload_id,
                public_id,
                attachment_id,
                &collection,
                &record,
                &catalog_key,
            )
            .await
        }
        Request::ReviewIntent { upload_ids, .. } => review(records, &scope, verified, &upload_ids).await,
        Request::ApprovePublication {
            upload_id,
            receipt_id,
            body,
            ..
        } => {
            approve_member(
                records,
                &scope,
                verified,
                upload_id,
                receipt_id,
                contract::approval(&body, &verified.claims.body_sha256)?,
            )
            .await
        }
        Request::ReadPublishedParent { public_ids, .. } => {
            published(records, &scope, &verified.route, &public_ids).await
        }
        Request::Cancel {
            upload_id, receipt_id, ..
        } => cancel(calls, &scope, verified, upload_id, receipt_id).await,
        Request::RevokePublication { public_id, .. } => revoke(calls, &scope, verified, public_id).await,
        Request::CompensatePristine {
            upload_id, receipt_id, ..
        } => compensate(calls, &scope, verified, upload_id, receipt_id).await,
    }
}

pub(crate) async fn post(State(calls): State<InternalCalls>, request: HttpRequest) -> Response {
    let result = async {
        if !is_internal_caller(request.headers(), &calls.token) {
            return Err(ApiError::unauthorized());
        }
        let body = axum::body::to_bytes(request.into_body(), contract::MAX_BODY)
            .await
            .map_err(|_| {
                ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "INVALID_PAYLOAD",
                    "The public-media request is invalid",
                )
            })?;
        let request = contract::parse(&body)?;
        let ring = calls
            .modules
            .native()
            .and_then(|native| native.rings().ring(Purpose::ModuleCall))
            .ok_or_else(|| busy("module-call ring"))?;
        let issuer = core_modules::call::issuer(&calls.settings.platform()).ok_or_else(ApiError::unauthorized)?;
        let verified = auth::verify(request.assertion(), ring.keys(), &issuer, kn_revocation::now_ms())?;
        auth::admits(&verified, &request)?;
        let version = core_modules::native::distribution(&calls.modules, MODULE)
            .await
            .map_err(busy)?
            .ok_or_else(ApiError::unauthorized)?;
        if !core_modules::seed::version_serves_every_tenant(&version)
            || !version.manifest.as_ref().is_some_and(|manifest| {
                manifest.get("publicMedia").and_then(Value::as_bool) == Some(true)
                    && core_modules::manifest::source_problems(manifest, core_modules::manifest::Source::Seed)
                        .is_empty()
            })
        {
            return Err(ApiError::unauthorized());
        }
        kn_telemetry::tenant::record(&tracing::Span::current(), verified.tenant.as_uuid());
        execute(&calls, &verified, request).await
    }
    .await;
    let mut response = match result {
        Ok(value) => axum::Json(value).into_response(),
        Err(error) => error.into_response(),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
