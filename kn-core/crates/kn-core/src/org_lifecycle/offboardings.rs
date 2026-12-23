//! `/{slug}/api/org-node-offboardings` (kn-dev spec p9/12 R22–R28, R57): an offboarding's start
//! and cancel. Reads are the generic routes' (R29); the static paths below would otherwise answer a
//! `GET` `405`, since a static path wins over `/{slug}/api/{collection}` for every method, so the
//! list and the single read are registered here and delegate to them.
//!
//! The routes are `root-only` (R22): the tree gate refuses a binding below the root with
//! `403 ORG_NODE_NOT_ENFORCED` before they run. A start and a cancel need no signed-in session
//! (R58): they hand out and erase nothing of the customer's.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_api::RecordsState;
use core_api::records::{Gate as _, Operation};
use core_authz::{ApiError, AuthzState, RecordGate};
use core_metadata::store::Tx;
use core_org_tree::lifecycle::{self, Refusal, Requester, status};
use core_settings::api::RequestHead;
use kn_audit::Target as AuditTarget;
use kn_audit::details::{OrgNodeOffboardingCancelled, OrgNodeOffboardingStarted};
use kn_db::{DbError, TenantTx};
use kn_jobs::{JobQueue, NewJob, NodeContext};
use kn_service::RequestId;
use serde_json::{Map, Value, json};
use std::time::Duration;
use uuid::Uuid;

use super::OFFBOARDINGS;

/// `POST` (start) and `GET` (the list).
pub const PATH: &str = "/{slug}/api/org-node-offboardings";
/// `PATCH` (cancel and retry; the confirm and resume are later steps) and `GET` (one).
pub const ONE_PATH: &str = "/{slug}/api/org-node-offboardings/{id}";
/// The permission of every write (R22).
pub const OFFBOARD_ORG_NODES: &str = "OFFBOARD_ORG_NODES";
/// The queue kind of the export (R30).
pub const EXPORT_KIND: &str = "core.org-node.export";
/// R23's audit.
pub const STARTED: &str = "org-node.offboarding-started";
/// R28's audit.
pub const CANCELLED: &str = "org-node.offboarding-cancelled";

const ORG_NODES: &str = "org-nodes";
/// The root assignment of a caller whose credential names none (R23: the requester's).
const ROOT_ASSIGNMENT: &str = "SELECT id FROM org_assignment \
     WHERE tenant_id = $1 AND user_id = $2 AND org_node_id = $1 AND status = 'ACTIVE'";

/// The export job of offboarding `id` (R30).
pub fn export_job(id: Uuid) -> NewJob {
    NewJob::new(EXPORT_KIND, json!({ "offboardingId": id }))
}

fn payload(detail: impl Into<String>, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail, pointer)
}

pub(super) fn api(error: core_api::ApiError) -> ApiError {
    let retry = error.status() == StatusCode::SERVICE_UNAVAILABLE;
    let refused = ApiError::from(error);
    if retry { refused.with_retry_after(1) } else { refused }
}

/// The caller of a lifecycle route, before its path or body is read: a request whose assertion
/// names no user is `401`, as on every route of the table (kn-dev spec p2/25 R20). No lifecycle
/// route admits a guest.
pub(super) async fn caller(
    records: &RecordsState<RecordGate>,
    head: &RequestHead,
) -> Result<core_authz::records::Identity, ApiError> {
    let identity = records.gate().identify(head).await.map_err(api)?;
    if !identity.has_user() {
        return Err(api(core_api::ApiError::no_credential()));
    }
    Ok(identity)
}

pub(super) fn database(error: impl std::fmt::Display) -> ApiError {
    ApiError::internal(&error)
}

fn meta(name: &str, value: Value) -> Map<String, Value> {
    let mut meta = Map::new();
    meta.insert(name.to_owned(), value);
    meta
}

/// A [`Refusal`] as its answer (R23, R28, R57). `pointer` names the member a refusal of the
/// request's own value is about.
fn refused(refusal: Refusal, pointer: &str) -> ApiError {
    match refusal {
        Refusal::Root => ApiError::at(
            StatusCode::CONFLICT,
            lifecycle::ORG_NODE_ROOT,
            "The root is never offboarded",
            pointer,
        ),
        Refusal::Frozen { offboarding } => ApiError::at(
            StatusCode::CONFLICT,
            lifecycle::ORG_NODE_OFFBOARDING,
            "An offboarding already freezes this node, an ancestor or a descendant",
            pointer,
        )
        .with_meta(meta(
            "offboarding",
            json!(core_metadata::error::offboarding_wire_id(&offboarding.to_string())),
        )),
        Refusal::NotSuspended { status } => ApiError::at(
            StatusCode::CONFLICT,
            lifecycle::ORG_NODE_NOT_SUSPENDED,
            "Only a suspended node is offboarded",
            pointer,
        )
        .with_meta(meta("status", json!(status))),
        Refusal::NotFound => ApiError::not_found("No such resource"),
        Refusal::Transition { from, to } => {
            let mut meta = meta("from", json!(from));
            meta.insert("to".into(), json!(to));
            ApiError::at(
                StatusCode::CONFLICT,
                lifecycle::INVALID_STATUS_TRANSITION,
                format!("An offboarding in {from} cannot become {to}"),
                "/data/attributes/status",
            )
            .with_meta(meta)
        }
        Refusal::Db(error) => db(error),
    }
}

fn db(error: DbError) -> ApiError {
    match error {
        DbError::LockTimeout | DbError::StatementTimeout | DbError::PoolTimeout => ApiError::busy(&error),
        DbError::OrgNodeOffboarding { offboarding } => ApiError::new(
            StatusCode::CONFLICT,
            lifecycle::ORG_NODE_OFFBOARDING,
            "The node is frozen by an offboarding",
        )
        .with_meta(meta(
            "offboarding",
            json!(core_metadata::error::offboarding_wire_id(&offboarding)),
        )),
        other => database(other),
    }
}

/// R23's body: `data.type`, and `relationships.orgNode` only.
fn parse_start(bytes: &[u8], prefixes: &core_model::Prefixes) -> Result<Uuid, ApiError> {
    let body: Value =
        serde_json::from_slice(bytes).map_err(|_| ApiError::invalid("The body is not a JSON:API document"))?;
    let data = body
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| payload("The document has a resource object", "/data"))?;
    if let Some(name) = data
        .keys()
        .find(|name| !matches!(name.as_str(), "type" | "attributes" | "relationships"))
    {
        return Err(payload("An offboarding takes its node only", &format!("/data/{name}")));
    }
    if data.get("type").and_then(Value::as_str) != Some(OFFBOARDINGS) {
        return Err(ApiError::at(
            StatusCode::CONFLICT,
            "TYPE_MISMATCH",
            "The resource is an org-node-offboardings resource",
            "/data/type",
        ));
    }
    match data.get("attributes") {
        None => {}
        Some(Value::Object(attributes)) if attributes.is_empty() => {}
        Some(Value::Object(attributes)) => {
            let name = attributes.keys().next().cloned().unwrap_or_default();
            return Err(ApiError::at(
                StatusCode::BAD_REQUEST,
                core_metadata::pipeline::UNKNOWN_ATTRIBUTE,
                format!("A start has no attribute {name}"),
                &format!("/data/attributes/{name}"),
            ));
        }
        Some(_) => return Err(payload("The attributes are an object", "/data/attributes")),
    }
    let relationships = data
        .get("relationships")
        .and_then(Value::as_object)
        .ok_or_else(|| payload("An offboarding names its node", "/data/relationships"))?;
    if let Some(name) = relationships.keys().find(|name| name.as_str() != "orgNode") {
        return Err(payload(
            format!("An offboarding has no relationship {name}"),
            &format!("/data/relationships/{name}"),
        ));
    }
    let pointer = "/data/relationships/orgNode";
    let node = relationships
        .get("orgNode")
        .and_then(|r| r.get("data"))
        .ok_or_else(|| payload("An offboarding names its node", pointer))?;
    if node.get("type").and_then(Value::as_str) != Some(ORG_NODES) {
        return Err(payload("orgNode is an org-nodes resource", pointer));
    }
    node.get("id")
        .and_then(Value::as_str)
        .and_then(|id| super::stored_id(prefixes, ORG_NODES, id))
        .ok_or_else(|| payload("orgNode names no id", pointer))
}

/// The update's `status` (R28), checked against the path's id.
fn parse_update(
    bytes: &[u8],
    id: Uuid,
    prefixes: &core_model::Prefixes,
) -> Result<(String, Map<String, Value>), ApiError> {
    let body: Value =
        serde_json::from_slice(bytes).map_err(|_| ApiError::invalid("The body is not a JSON:API document"))?;
    let data = body
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| payload("The document has a resource object", "/data"))?;
    if data.get("type").and_then(Value::as_str) != Some(OFFBOARDINGS) {
        return Err(ApiError::at(
            StatusCode::CONFLICT,
            "TYPE_MISMATCH",
            "The resource is an org-node-offboardings resource",
            "/data/type",
        ));
    }
    if data
        .get("id")
        .and_then(Value::as_str)
        .and_then(|s| super::stored_id(prefixes, OFFBOARDINGS, s))
        != Some(id)
    {
        return Err(ApiError::at(
            StatusCode::CONFLICT,
            "ID_MISMATCH",
            "The resource's id is the path's",
            "/data/id",
        ));
    }
    let attributes = data
        .get("attributes")
        .and_then(Value::as_object)
        .cloned()
        .ok_or_else(|| payload("The attributes are an object", "/data/attributes"))?;
    if let Some(name) = attributes
        .keys()
        .find(|name| !matches!(name.as_str(), "status" | "confirmExportSha256"))
    {
        return Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            core_metadata::pipeline::UNKNOWN_ATTRIBUTE,
            format!("An offboarding has no writable attribute {name}"),
            &format!("/data/attributes/{name}"),
        ));
    }
    let status = attributes
        .get("status")
        .and_then(Value::as_str)
        .ok_or_else(|| payload("An update names a status", "/data/attributes/status"))?
        .to_owned();
    Ok((status, attributes))
}

fn lock_timeout(records: &RecordsState<RecordGate>) -> Duration {
    records
        .settings()
        .platform()
        .millis_or(core_org_tree::LOCK_TIMEOUT_KEY, core_org_tree::LOCK_TIMEOUT_DEFAULT)
}

/// The record routes' read of the row, answered with `status` (R23: `202`).
async fn read(
    records: RecordsState<RecordGate>,
    request_id: RequestId,
    head: RequestHead,
    slug: String,
    id: Uuid,
    status: StatusCode,
) -> Response {
    let wire = records.wire_id(OFFBOARDINGS, id);
    let mut response = core_api::records::get::<RecordGate>(
        State(records),
        request_id,
        head,
        Path((slug, OFFBOARDINGS.to_owned(), wire)),
    )
    .await;
    if response.status() == StatusCode::OK {
        *response.status_mut() = status;
    }
    response
}

/// The caller's write transaction and actor: a user holding `OFFBOARD_ORG_NODES` at the root,
/// not delegated (R22).
pub(super) async fn admitted<'a>(
    records: &'a RecordsState<RecordGate>,
    identity: &'a core_authz::records::Identity,
    operation: Operation,
) -> Result<(TenantTx<'a>, core_metadata::Actor, Uuid, Option<Uuid>), ApiError> {
    let gate = records.gate();
    // R22: an agent never offboards (agent tier `never`).
    if identity.is_delegated() {
        return Err(ApiError::forbidden("An agent never offboards a node"));
    }
    let scope = gate.scope(identity);
    let (mut tx, _) = gate
        .begin_write(records.db(), identity, scope, OFFBOARDINGS, None, operation)
        .await
        .map_err(api)?;
    let (actor, user, assignment) = admit_in(records, identity, &mut tx, operation).await?;
    Ok((tx, actor, user, assignment))
}

/// R22 in `tx`: `OFFBOARD_ORG_NODES` held by a user; the actor, the user and the bound assignment.
async fn admit_in(
    records: &RecordsState<RecordGate>,
    identity: &core_authz::records::Identity,
    tx: &mut TenantTx<'_>,
    operation: Operation,
) -> Result<(core_metadata::Actor, Uuid, Option<Uuid>), ApiError> {
    let gate = records.gate();
    let caller = gate.caller(identity, tx).await.map_err(api)?;
    if !gate.permission_result(&caller, OFFBOARD_ORG_NODES).map_err(api)? {
        return Err(api(core_api::ApiError::forbidden(operation.action(), OFFBOARDINGS)));
    }
    let actor = gate.actor(&caller).ok_or_else(ApiError::unauthorized)?;
    let core_metadata::Actor::User { user_id, .. } = &actor else {
        return Err(ApiError::forbidden("Only a user offboards a node"));
    };
    let user = *user_id;
    let assignment = gate.bound(identity).map(|(_, assignment)| assignment);
    Ok((actor, user, assignment))
}

/// R23 in `tx`, admitted: the start, its audit and the export's job, nothing committed. The route
/// and the flow tool `org-node.offboard` (R20) share it; the started offboarding's id.
async fn start_admitted(
    records: &RecordsState<RecordGate>,
    tx: &mut TenantTx<'_>,
    admitted: (core_metadata::Actor, Uuid, Option<Uuid>),
    node: Uuid,
    correlation: &str,
) -> Result<(Uuid, Vec<kn_outbox::PendingReceipt>), ApiError> {
    let (actor, user, bound) = admitted;
    // R23: the requester's root assignment, the export's reader (R35).
    let assignment = match bound {
        Some(assignment) => assignment,
        None => sqlx::query_scalar::<_, Uuid>(ROOT_ASSIGNMENT)
            .bind(tx.tenant().as_uuid())
            .bind(user)
            .fetch_optional(tx.conn())
            .await
            .map_err(database)?
            .ok_or_else(|| ApiError::forbidden("The requester holds no assignment at the root"))?,
    };
    let started = lifecycle::start(tx, node, Requester { user, assignment }, lock_timeout(records))
        .await
        .map_err(|refusal| match refusal {
            // R23: a node out of the caller's reach reads as no node.
            Refusal::NotFound => payload_reference(),
            other => refused(other, "/data/relationships/orgNode"),
        })?;
    let pipeline = records.engine().pipeline();
    let audit = pipeline
        .emitter()
        .audit()
        .ok_or_else(|| ApiError::internal(&"an offboarding needs the audit queue"))?;
    let event = core_metadata::audit::builder(STARTED, &actor, Some(correlation), None)
        .target(Some(AuditTarget::new(OFFBOARDINGS, started.id.to_string(), None)))
        .details(&OrgNodeOffboardingStarted {
            org_node: node,
            node_count: u64::try_from(started.node_count).unwrap_or_default(),
        })
        .build()
        .map_err(database)?;
    let pending = vec![
        core_metadata::audit::record(audit, &mut Tx::Tenant(tx), event)
            .await
            .map_err(ApiError::from)?,
    ];
    // R30: the export, in the requester's context at the root (06 R2).
    let context = NodeContext::bound(tx, Some(assignment), Some(user), &core_org_tree::hop::HopCheck)
        .await
        .map_err(|e| ApiError::forbidden(&format!("The requester's context ended: {e}")))?;
    core_jobs::engine::queue()
        .enqueue(tx, &context, export_job(started.id))
        .await
        .map_err(database)?;
    Ok((started.id, pending))
}

/// The flow tool `org-node.offboard` (R20): R22's admission and R23's start as `identity` in the
/// step's `tx`, nothing committed. The caller refused a binding below the root and a `runAs` run.
pub(crate) async fn start_in(
    records: &RecordsState<RecordGate>,
    identity: &core_authz::records::Identity,
    tx: &mut TenantTx<'_>,
    node: Uuid,
    correlation: &str,
) -> Result<(Uuid, Vec<kn_outbox::PendingReceipt>), ApiError> {
    if identity.is_delegated() {
        return Err(ApiError::forbidden("An agent never offboards a node"));
    }
    let admitted = admit_in(records, identity, tx, Operation::Create).await?;
    start_admitted(records, tx, admitted, node, correlation).await
}

/// `POST /{slug}/api/org-node-offboardings` (R23).
pub(crate) async fn start(
    State(records): State<RecordsState<RecordGate>>,
    State(authz): State<AuthzState>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let identity = caller(&records, &head).await?;
    let node = parse_start(&bytes, records.engine().pipeline().registry().prefixes())?;
    let correlation = request_id.to_string();
    let (mut tx, actor, user, bound) = admitted(&records, &identity, Operation::Create).await?;
    let (id, pending) = start_admitted(&records, &mut tx, (actor, user, bound), node, &correlation).await?;
    let receipts = records
        .engine()
        .pipeline()
        .emitter()
        .outbox()
        .commit(tx, pending)
        .await
        .map_err(database)?;
    authz.echo(&receipts).await;
    wake(&core_jobs::engine::queue());
    Ok(read(records, request_id, head, slug, id, StatusCode::ACCEPTED).await)
}

fn wake(queue: &JobQueue) {
    queue.wake();
}

/// R23: an `orgNode` that names no node in the tenant.
fn payload_reference() -> ApiError {
    ApiError::at(
        StatusCode::BAD_REQUEST,
        core_metadata::guards::references::REFERENCE,
        "No such org node",
        "/data/relationships/orgNode",
    )
}

/// `PATCH /{slug}/api/org-node-offboardings/{id}` (R28; R57's other steps answer
/// `409 INVALID_STATUS_TRANSITION` until they are built).
pub(crate) async fn update(
    State(records): State<RecordsState<RecordGate>>,
    State(authz): State<AuthzState>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let identity = caller(&records, &head).await?;
    let prefixes = records.engine().pipeline().registry().prefixes();
    let id = super::stored_id(prefixes, OFFBOARDINGS, &id).ok_or_else(|| ApiError::not_found("No such resource"))?;
    let (to, attributes) = parse_update(&bytes, id, prefixes)?;
    let correlation = request_id.to_string();
    let (mut tx, actor, user, bound) = admitted(&records, &identity, Operation::Update).await?;
    if to == status::EXPORTING {
        retry(&mut tx, id, user, bound).await?;
        records
            .engine()
            .pipeline()
            .emitter()
            .outbox()
            .commit(tx, Vec::new())
            .await
            .map_err(database)?;
        wake(&core_jobs::engine::queue());
        return Ok(read(records, request_id, head, slug, id, StatusCode::OK).await);
    }
    if to == status::PURGE_SCHEDULED || to == status::PURGING {
        // R58: a confirm or a resume needs the requester's signed-in session.
        super::download::session(&identity)?;
        let pending = if to == status::PURGE_SCHEDULED {
            let digest = parse_digest(&attributes)?;
            confirm(&records, &mut tx, &actor, &correlation, id, user, bound, &digest).await?
        } else {
            resume(&records, &mut tx, &actor, &correlation, id, user, bound).await?
        };
        let receipts = records
            .engine()
            .pipeline()
            .emitter()
            .outbox()
            .commit(tx, pending)
            .await
            .map_err(database)?;
        authz.echo(&receipts).await;
        wake(&core_jobs::engine::queue());
        return Ok(read(records, request_id, head, slug, id, StatusCode::OK).await);
    }
    if to != status::CANCELLED {
        let from: Option<String> =
            sqlx::query_scalar("SELECT status FROM org_node_offboarding WHERE tenant_id = $1 AND id = $2")
                .bind(tx.tenant().as_uuid())
                .bind(id)
                .fetch_optional(tx.conn())
                .await
                .map_err(database)?;
        let from = from.ok_or_else(|| ApiError::not_found("No such resource"))?;
        return Err(refused(Refusal::Transition { from, to }, "/data/attributes/status"));
    }
    let cancelled = lifecycle::cancel(&mut tx, id, lock_timeout(&records))
        .await
        .map_err(|refusal| refused(refusal, "/data/attributes/status"))?;
    let pipeline = records.engine().pipeline();
    let audit = pipeline
        .emitter()
        .audit()
        .ok_or_else(|| ApiError::internal(&"an offboarding needs the audit queue"))?;
    let event = core_metadata::audit::builder(CANCELLED, &actor, Some(&correlation), None)
        .target(Some(AuditTarget::new(OFFBOARDINGS, id.to_string(), None)))
        .details(&OrgNodeOffboardingCancelled {
            org_node: cancelled.node,
            from_status: cancelled.from,
            reason: "requested".to_owned(),
        })
        .build()
        .map_err(database)?;
    let pending = vec![
        core_metadata::audit::record(audit, &mut Tx::Tenant(&mut tx), event)
            .await
            .map_err(ApiError::from)?,
    ];
    let receipts = pipeline
        .emitter()
        .outbox()
        .commit(tx, pending)
        .await
        .map_err(database)?;
    authz.echo(&receipts).await;
    Ok(read(records, request_id, head, slug, id, StatusCode::OK).await)
}

/// R39's `confirmExportSha256`: 64 lower-case hex.
fn parse_digest(attributes: &Map<String, Value>) -> Result<String, ApiError> {
    attributes
        .get("confirmExportSha256")
        .and_then(Value::as_str)
        .filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        .map(str::to_owned)
        .ok_or_else(not_confirmed)
}

fn not_confirmed() -> ApiError {
    ApiError::at(
        StatusCode::BAD_REQUEST,
        EXPORT_NOT_CONFIRMED,
        "The digest is not the export manifest's",
        "/data/attributes/confirmExportSha256",
    )
}

fn not_requester(what: &str) -> ApiError {
    ApiError::forbidden(&format!("Only the requester {what}")).with_meta(meta("reason", json!("requester")))
}

/// R39's constraint code of a wrong digest.
pub const EXPORT_NOT_CONFIRMED: &str = "exportNotConfirmed";
/// R39: an incomplete export is never purged.
pub const EXPORT_INCOMPLETE: &str = "EXPORT_INCOMPLETE";
/// R39: what blocks a purge.
pub const ORG_NODE_PURGE_BLOCKED: &str = "ORG_NODE_PURGE_BLOCKED";
/// R39's audit.
pub const PURGE_SCHEDULED: &str = "org-node.purge-scheduled";

const CONFIRM_ROW: &str = "SELECT o.status, o.requested_by, o.requested_assignment_id, o.org_node_id, \
     p.sha256, p.bytes FROM org_node_offboarding o LEFT JOIN org_node_export_part p \
     ON p.tenant_id = o.tenant_id AND p.offboarding_id = o.id AND p.n = 0 \
     WHERE o.tenant_id = $1 AND o.id = $2 FOR UPDATE OF o";
const SCHEDULE: &str = "UPDATE org_node_offboarding SET status = 'PURGE_SCHEDULED', \
     not_before = now() + make_interval(hours => $3::int), confirmed_by = $4, confirmed_at = now(), \
     updated_at = now(), updated_by = $4 \
     WHERE tenant_id = $1 AND id = $2 AND status = 'EXPORTED' RETURNING to_char(not_before AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')";

type ConfirmRow = (String, Uuid, Uuid, Uuid, Option<String>, Option<Vec<u8>>);

/// The contents of `manifest` whose counts or fields differ (R33): `[]` when it is complete.
pub(super) fn gaps(manifest: &Value) -> Vec<Value> {
    if manifest.get("complete") == Some(&Value::Bool(true)) {
        return Vec::new();
    }
    let found: Vec<Value> = manifest
        .get("contents")
        .and_then(Value::as_array)
        .map(|contents| {
            contents
                .iter()
                .filter(|c| {
                    c.get("rows") != c.get("stored")
                        || c.get("hiddenFields")
                            .and_then(Value::as_array)
                            .is_some_and(|h| !h.is_empty())
                })
                .take(100)
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    if found.is_empty() {
        vec![json!({"part": "manifest"})]
    } else {
        found
    }
}

/// R39: the requester confirms the purge with the manifest's digest: `EXPORTED → PURGE_SCHEDULED`
/// with `notBefore` fixed, audited, and the purge's job enqueued to run then.
#[allow(clippy::too_many_arguments)]
async fn confirm(
    records: &RecordsState<RecordGate>,
    tx: &mut TenantTx<'_>,
    actor: &core_metadata::Actor,
    correlation: &str,
    id: Uuid,
    user: Uuid,
    bound: Option<Uuid>,
    digest: &str,
) -> Result<Vec<kn_outbox::PendingReceipt>, ApiError> {
    let tenant = tx.tenant().as_uuid();
    let row: Option<ConfirmRow> = sqlx::query_as(CONFIRM_ROW)
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(database)?;
    let (from, requester, assignment, node, sha256, bytes) =
        row.ok_or_else(|| ApiError::not_found("No such resource"))?;
    if from != status::EXPORTED {
        return Err(refused(
            Refusal::Transition {
                from,
                to: status::PURGE_SCHEDULED.to_owned(),
            },
            "/data/attributes/status",
        ));
    }
    if requester != user || bound.is_some_and(|bound| bound != assignment) {
        return Err(not_requester(
            "confirms the purge: only the requester could fetch the manifest",
        ));
    }
    let (Some(sha256), Some(bytes)) = (sha256, bytes) else {
        return Err(not_confirmed());
    };
    if sha256 != digest {
        return Err(not_confirmed());
    }
    let manifest: Value = serde_json::from_slice(&bytes).map_err(database)?;
    let gaps = gaps(&manifest);
    if !gaps.is_empty() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            EXPORT_INCOMPLETE,
            "The export misses rows or fields the requester could not read",
        )
        .with_meta(meta("gaps", Value::Array(gaps))));
    }
    // R39: the blockers, read through a root binding so no read rule hides one.
    let found = {
        let mut read = records
            .db()
            .begin_tenant_read(tx.scope(), kn_db::NodeBinding::root(super::blockers::LABEL))
            .await
            .map_err(database)?;
        let found = super::blockers::find(
            &mut read,
            records.engine().pipeline().registry(),
            records.settings(),
            node,
        )
        .await
        .map_err(database)?;
        read.commit().await.map_err(database)?;
        found
    };
    if !found.is_empty() {
        let found = super::blockers::served(records.engine().pipeline().registry().prefixes(), found);
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            ORG_NODE_PURGE_BLOCKED,
            "Records outside the subtree or domains at it block the purge",
        )
        .with_meta(meta("blockers", Value::Array(found))));
    }
    let view = records.settings().tenant(tx.tenant()).await.map_err(database)?;
    let hours = view
        .u64_or(super::purge::DELAY_KEY, 24)
        .max(view.u64_or(super::purge::MIN_DELAY_KEY, 0))
        .min(720);
    let hours_i32 = i32::try_from(hours).unwrap_or(720);
    let not_before: Option<String> = sqlx::query_scalar(SCHEDULE)
        .bind(tenant)
        .bind(id)
        .bind(hours_i32)
        .bind(user)
        .fetch_optional(tx.conn())
        .await
        .map_err(database)?;
    let not_before = not_before.ok_or_else(|| {
        refused(
            Refusal::Transition {
                from: status::EXPORTED.to_owned(),
                to: status::PURGE_SCHEDULED.to_owned(),
            },
            "/data/attributes/status",
        )
    })?;
    let audit = records
        .engine()
        .pipeline()
        .emitter()
        .audit()
        .ok_or_else(|| ApiError::internal(&"an offboarding needs the audit queue"))?;
    let event = core_metadata::audit::builder(PURGE_SCHEDULED, actor, Some(correlation), None)
        .target(Some(AuditTarget::new(OFFBOARDINGS, id.to_string(), None)))
        .details(&kn_audit::details::OrgNodePurgeScheduled {
            org_node: node,
            not_before,
        })
        .build()
        .map_err(database)?;
    let pending = vec![
        core_metadata::audit::record(audit, &mut Tx::Tenant(tx), event)
            .await
            .map_err(ApiError::from)?,
    ];
    super::purge::enqueue(tx, id, Duration::from_secs(hours.saturating_mul(3600)))
        .await
        .map_err(database)?;
    Ok(pending)
}

const RESUME: &str = "UPDATE org_node_offboarding SET status = 'PURGING', blockers = '[]'::jsonb, \
     cursor = cursor - 'checked', updated_at = now(), updated_by = $3 \
     WHERE tenant_id = $1 AND id = $2 AND status = 'PURGE_BLOCKED' RETURNING id";

/// R45: the requester resumes a blocked purge: `PURGE_BLOCKED → PURGING`; the purge's job checks
/// R40's blockers again and goes on at its stored phase and cursor.
async fn resume(
    records: &RecordsState<RecordGate>,
    tx: &mut TenantTx<'_>,
    actor: &core_metadata::Actor,
    correlation: &str,
    id: Uuid,
    user: Uuid,
    bound: Option<Uuid>,
) -> Result<Vec<kn_outbox::PendingReceipt>, ApiError> {
    let _ = (records, actor, correlation);
    let tenant = tx.tenant().as_uuid();
    let row: Option<ConfirmRow> = sqlx::query_as(CONFIRM_ROW)
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(database)?;
    let (from, requester, assignment, ..) = row.ok_or_else(|| ApiError::not_found("No such resource"))?;
    let transition = || {
        refused(
            Refusal::Transition {
                from: from.clone(),
                to: status::PURGING.to_owned(),
            },
            "/data/attributes/status",
        )
    };
    if from != status::PURGE_BLOCKED {
        return Err(transition());
    }
    if requester != user || bound.is_some_and(|bound| bound != assignment) {
        return Err(not_requester("resumes the purge"));
    }
    let moved: Option<Uuid> = sqlx::query_scalar(RESUME)
        .bind(tenant)
        .bind(id)
        .bind(user)
        .fetch_optional(tx.conn())
        .await
        .map_err(database)?;
    if moved.is_none() {
        return Err(transition());
    }
    super::purge::enqueue(tx, id, Duration::ZERO).await.map_err(database)?;
    Ok(Vec::new())
}

const RETRY_ROW: &str = "SELECT status, requested_by, requested_assignment_id FROM org_node_offboarding \
     WHERE tenant_id = $1 AND id = $2 FOR UPDATE";
const RETRY: &str = "UPDATE org_node_offboarding SET status = 'EXPORTING', error_code = NULL, phase = NULL, \
     cursor = '{}'::jsonb, blockers = '[]'::jsonb, updated_at = now() \
     WHERE tenant_id = $1 AND id = $2 AND status = 'EXPORT_FAILED' RETURNING id";
const RETRY_PARTS: &str = "DELETE FROM org_node_export_part WHERE tenant_id = $1 AND offboarding_id = $2";

/// R34, R57: the requester's retry of a failed export, from nothing: `EXPORT_FAILED → EXPORTING`,
/// the old parts deleted, the export's job enqueued in the requester's context.
async fn retry(tx: &mut TenantTx<'_>, id: Uuid, user: Uuid, bound: Option<Uuid>) -> Result<(), ApiError> {
    let tenant = tx.tenant().as_uuid();
    let row: Option<(String, Uuid, Uuid)> = sqlx::query_as(RETRY_ROW)
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(database)?;
    let (from, requester, assignment) = row.ok_or_else(|| ApiError::not_found("No such resource"))?;
    if from != status::EXPORT_FAILED {
        return Err(refused(
            Refusal::Transition {
                from,
                to: status::EXPORTING.to_owned(),
            },
            "/data/attributes/status",
        ));
    }
    // Only the requester at its assignment reads the export it starts again.
    if requester != user || bound.is_some_and(|bound| bound != assignment) {
        return Err(
            ApiError::forbidden("Only the requester retries its export").with_meta(meta("reason", json!("requester")))
        );
    }
    sqlx::query(RETRY_PARTS)
        .bind(tenant)
        .bind(id)
        .execute(tx.conn())
        .await
        .map_err(database)?;
    let moved: Option<Uuid> = sqlx::query_scalar(RETRY)
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(database)?;
    if moved.is_none() {
        return Err(refused(
            Refusal::Transition {
                from: status::EXPORT_FAILED.to_owned(),
                to: status::EXPORTING.to_owned(),
            },
            "/data/attributes/status",
        ));
    }
    let context = NodeContext::bound(tx, Some(assignment), Some(user), &core_org_tree::hop::HopCheck)
        .await
        .map_err(|e| ApiError::forbidden(&format!("The requester's context ended: {e}")))?;
    core_jobs::engine::queue()
        .enqueue(tx, &context, export_job(id))
        .await
        .map_err(database)?;
    Ok(())
}

/// `GET /{slug}/api/org-node-offboardings`: the generic list (R29).
pub(crate) async fn list(
    state: State<RecordsState<RecordGate>>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
) -> Response {
    core_api::records::list::<RecordGate>(state, request_id, head, Path((slug, OFFBOARDINGS.to_owned()))).await
}

/// `GET /{slug}/api/org-node-offboardings/{id}`: the generic read (R29).
pub(crate) async fn one(
    state: State<RecordsState<RecordGate>>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Response {
    core_api::records::get::<RecordGate>(state, request_id, head, Path((slug, OFFBOARDINGS.to_owned(), id))).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start_doc(relationships: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({"data": {"type": OFFBOARDINGS, "relationships": relationships}})).unwrap()
    }

    #[test]
    fn a_start_names_its_node_only() {
        let prefixes = core_model::Prefixes::of([(ORG_NODES, "org")]);
        let parse_start = |bytes: &[u8]| super::parse_start(bytes, &prefixes);
        let node = Uuid::now_v7();
        let parsed = parse_start(&start_doc(
            json!({"orgNode": {"data": {"type": ORG_NODES, "id": prefixes.wire(ORG_NODES, &node.to_string())}}}),
        ));
        assert_eq!(parsed.unwrap(), node);
        let refused = parse_start(&start_doc(json!({"parent": {"data": null}}))).unwrap_err();
        assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
        let typed = parse_start(&start_doc(
            json!({"orgNode": {"data": {"type": "users", "id": node.to_string()}}}),
        ))
        .unwrap_err();
        assert_eq!(typed.code(), "INVALID_PAYLOAD");
    }

    #[test]
    fn an_update_names_the_paths_id() {
        let prefixes = core_model::Prefixes::of([(OFFBOARDINGS, "ono")]);
        let id = Uuid::now_v7();
        let body = serde_json::to_vec(&json!({"data": {"type": OFFBOARDINGS, "id": Uuid::nil().to_string(),
            "attributes": {"status": "CANCELLED"}}}))
        .unwrap();
        assert_eq!(parse_update(&body, id, &prefixes).unwrap_err().code(), "ID_MISMATCH");
        let body = serde_json::to_vec(&json!({"data": {"type": OFFBOARDINGS, "id": id.to_string(),
            "attributes": {"status": "CANCELLED"}}}))
        .unwrap();
        assert_eq!(parse_update(&body, id, &prefixes).unwrap().0, "CANCELLED");
    }

    #[test]
    fn refusals_carry_their_meta() {
        let frozen = refused(
            Refusal::Frozen {
                offboarding: Uuid::nil(),
            },
            "/data/relationships/orgNode",
        );
        assert_eq!(frozen.status(), StatusCode::CONFLICT);
        assert_eq!(frozen.code(), lifecycle::ORG_NODE_OFFBOARDING);
        let transition = refused(
            Refusal::Transition {
                from: "PURGING".into(),
                to: "CANCELLED".into(),
            },
            "/data/attributes/status",
        );
        assert_eq!(transition.code(), lifecycle::INVALID_STATUS_TRANSITION);
    }
}
