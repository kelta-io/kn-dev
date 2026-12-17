//! Kn-dev spec p9/12 R35, R37, R58: an export's files and its early erasure, the only routes
//! that read `org_node_export_part` (R38, `scans::export_parts_are_read_only_by_their_routes`).
//!
//! - `GET …/{id}/export/manifest` and `GET …/{id}/export/parts/{n}`: the stored bytes, for the
//!   requester only, bound to the assignment that started the offboarding, in a signed-in
//!   session. Any other caller of R22 gets `404`, as for a missing export. Each fetch commits
//!   `org-node.export-downloaded` before the body.
//! - `DELETE …/{id}/export`: the requester's erasure of a purged node's export (R37), then the
//!   ledger drained in batches with `records.erased` (R54).

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::RecordsState;
use core_api::records::{Gate as _, Operation};
use core_authz::{ApiError, AuthzState, RecordGate};
use core_metadata::store::Tx;
use core_org_tree::lifecycle::status;
use core_settings::api::RequestHead;
use kn_audit::Target as AuditTarget;
use kn_audit::details::OrgNodeExportDownloaded;
use kn_db::TenantTx;
use kn_service::RequestId;
use uuid::Uuid;

use super::OFFBOARDINGS;
use super::erase;
use super::offboardings::{admitted, caller, database};

/// R58's refusal.
pub const NEEDS_SESSION: &str = "OFFBOARDING_NEEDS_SESSION";
const DOWNLOADED: &str = "org-node.export-downloaded";

const ROW: &str = "SELECT status, requested_by, requested_assignment_id, export_erased_at IS NOT NULL \
     FROM org_node_offboarding WHERE tenant_id = $1 AND id = $2 FOR UPDATE";
const PART: &str = "SELECT name, media_type, bytes FROM org_node_export_part \
     WHERE tenant_id = $1 AND offboarding_id = $2 AND n = $3";

fn not_found() -> ApiError {
    ApiError::not_found("No such resource")
}

/// R58: a credential whose `amr` is `oidc`, not delegated.
pub(super) fn session(identity: &core_authz::records::Identity) -> Result<(), ApiError> {
    if identity.assertion_amr() != Some(kn_service::assertion::Amr::Oidc) || identity.is_delegated() {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            NEEDS_SESSION,
            "Fetching or erasing an export needs a signed-in session",
        ));
    }
    Ok(())
}

/// The offboarding `id` as its requester sees it, locked: its status and whether its export was
/// erased. Anyone else of R22 (another user, the requester at another assignment) reads none.
async fn requester_row(
    records: &RecordsState<RecordGate>,
    identity: &core_authz::records::Identity,
    tx: &mut TenantTx<'_>,
    user: Uuid,
    id: Uuid,
) -> Result<(String, bool), ApiError> {
    let row: Option<(String, Uuid, Uuid, bool)> = sqlx::query_as(ROW)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(database)?;
    let Some((status, requester, assignment, erased)) = row else {
        return Err(not_found());
    };
    let bound = records.gate().bound(identity).map(|(_, assignment)| assignment);
    if requester != user || bound != Some(assignment) {
        return Err(not_found());
    }
    Ok((status, erased))
}

fn parse_id(records: &RecordsState<RecordGate>, id: &str) -> Result<Uuid, ApiError> {
    let prefixes = records.engine().pipeline().registry().prefixes();
    super::stored_id(prefixes, super::OFFBOARDINGS, id).ok_or_else(not_found)
}

/// `GET …/{id}/export/manifest` (R35).
pub(crate) async fn manifest(
    State(records): State<RecordsState<RecordGate>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    fetch(records, request_id, head, &id, Some(0)).await
}

/// `GET …/{id}/export/parts/{n}` (R35).
pub(crate) async fn part(
    State(records): State<RecordsState<RecordGate>>,
    request_id: RequestId,
    head: RequestHead,
    Path((_slug, id, n)): Path<(String, String, String)>,
) -> Result<Response, ApiError> {
    // A part number that is not one is a part no one has: `None` answers `404` after the caller.
    let n: Option<i32> = n.parse().ok().filter(|n| *n >= 1);
    fetch(records, request_id, head, &id, n).await
}

async fn fetch(
    records: RecordsState<RecordGate>,
    request_id: RequestId,
    head: RequestHead,
    id: &str,
    n: Option<i32>,
) -> Result<Response, ApiError> {
    let identity = caller(&records, &head).await?;
    let id = parse_id(&records, id)?;
    let n = n.ok_or_else(not_found)?;
    session(&identity)?;
    let (mut tx, actor, user, _) = admitted(&records, &identity, Operation::Read).await?;
    let (status, erased) = requester_row(&records, &identity, &mut tx, user, id).await?;
    // R35: nothing before `EXPORTED`, nothing after the erasure. A part of a running export is
    // not the export yet.
    if erased
        || matches!(
            status.as_str(),
            status::EXPORTING | status::EXPORT_FAILED | status::CANCELLED
        )
    {
        return Err(not_found());
    }
    let part: Option<(String, String, Vec<u8>)> = sqlx::query_as(PART)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .bind(n)
        .fetch_optional(tx.conn())
        .await
        .map_err(database)?;
    let (name, media_type, bytes) = part.ok_or_else(not_found)?;
    // R35: audited before the body; a refused enqueue fails the fetch.
    let audit = records
        .engine()
        .pipeline()
        .emitter()
        .audit()
        .ok_or_else(|| ApiError::internal(&"an export fetch needs the audit queue"))?;
    let correlation = request_id.to_string();
    let event = core_metadata::audit::builder(DOWNLOADED, &actor, Some(&correlation), None)
        .target(Some(AuditTarget::new(OFFBOARDINGS, id.to_string(), None)))
        .details(&OrgNodeExportDownloaded {
            part: if n == 0 { "manifest".to_owned() } else { n.to_string() },
            bytes: bytes.len() as u64,
        })
        .build()
        .map_err(database)?;
    let pending = vec![
        core_metadata::audit::record(audit, &mut Tx::Tenant(&mut tx), event)
            .await
            .map_err(ApiError::from)?,
    ];
    records
        .engine()
        .pipeline()
        .emitter()
        .outbox()
        .commit(tx, pending)
        .await
        .map_err(database)?;
    let file = name.rsplit('/').next().unwrap_or(&name).to_owned();
    let mut response = Response::new(Body::from(bytes.clone()));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&media_type).map_err(database)?,
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(bytes.len()));
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&crate::documents::read::disposition(&file)).map_err(database)?,
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    Ok(response)
}

/// `DELETE …/{id}/export` (R37): the requester erases a purged node's export, `204`.
pub(crate) async fn delete(
    State(records): State<RecordsState<RecordGate>>,
    State(authz): State<AuthzState>,
    request_id: RequestId,
    head: RequestHead,
    Path((_slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let identity = caller(&records, &head).await?;
    let id = parse_id(&records, &id)?;
    session(&identity)?;
    let (mut tx, actor, user, _) = admitted(&records, &identity, Operation::Delete).await?;
    let (status, erased) = requester_row(&records, &identity, &mut tx, user, id).await?;
    if erased {
        return Err(not_found());
    }
    if status != status::PURGED {
        let mut meta = serde_json::Map::new();
        meta.insert("from".into(), status.clone().into());
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            core_org_tree::lifecycle::INVALID_STATUS_TRANSITION,
            "Only a purged node's export is erased; cancel the offboarding instead",
        )
        .with_meta(meta));
    }
    let correlation = request_id.to_string();
    let pending = erase::erase_in(
        &records,
        &mut tx,
        id,
        erase::Reason::Requested,
        Some((&actor, &correlation)),
    )
    .await
    .map_err(|e| database(&*e))?;
    let receipts = records
        .engine()
        .pipeline()
        .emitter()
        .outbox()
        .commit(tx, pending)
        .await
        .map_err(database)?;
    authz.echo(&receipts).await;
    // R37: the ledger, batch by batch, each its own transaction; the expiry job finishes what a
    // failure here leaves.
    if let Err(error) = erase::drain(&records, &identity_scope(&records, &identity), id).await {
        tracing::warn!(offboarding = %id, error = %error, "org-node export erase: the ledger drain stopped");
    }
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::NO_CONTENT;
    Ok(response)
}

fn identity_scope(records: &RecordsState<RecordGate>, identity: &core_authz::records::Identity) -> kn_db::TenantScope {
    records.gate().scope(identity)
}
