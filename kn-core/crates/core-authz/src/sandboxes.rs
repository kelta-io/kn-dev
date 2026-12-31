//! Sandboxes (kn-dev spec p6/03; **security path**): the routes under `/{slug}/api/admin/sandboxes`,
//! the bodies of the two runs `core.sandboxes.provision` and `core.sandboxes.archive`, and the
//! three typed writers' effects.
//!
//! No transaction spans two tenants (CLAUDE.md rule 4): the parent's rows are written in the
//! parent's `TenantTx` as `PlatformWriter::SANDBOXES`; the sandbox tenant is created in one
//! `PlatformTx` labelled `sandbox-provision` from a [`SandboxRequest`]; the copy is planned and
//! applied in the sandbox's `TenantTx` as the owner's sandbox user (the owner evidence:
//! [`owner_caller`]); the limits and the decommission are the sandbox's `TenantTx` as
//! `SANDBOX_LIMITS` and `SANDBOX_LIFECYCLE`, each from a [`SandboxTarget`].

use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_config::scope::Scope;
use core_config_tree::TreeFile;
use core_events::invitations::Initiator;
use core_metadata::actor::PlatformWriter;
use core_metadata::pipeline::Request;
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Actor, WriteError};
use core_settings::api::RequestHead;
use core_tenancy::sandboxes::{
    self as rows, InheritKeys, Inherited, RequestRefusal, RunToken, SANDBOX_INHERIT_TX, SANDBOX_PROVISION_TX,
    SANDBOX_SEPARATOR, SANDBOXES, SandboxOwner, SandboxRequest, SandboxRow, SandboxStatus, SandboxTarget,
};
use kn_db::{ExportGuardMode, ExportWriteTarget, TenantId, TenantTx};
use kn_jobs::{JobPolicy, JobQueue, NewJob};
use kn_jsonapi::LinkBuilder;
use kn_service::assertion::Amr;
use kn_service::tenancy::TenantStatus;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::api::AuthzState;
use crate::caller::Caller;
use crate::config_plan::{self, SANDBOX_ARCHIVED, SandboxApplied, SandboxCopy};
use crate::error::{ApiError, document, meta};
use crate::principal;

/// The permission every sandbox route needs (R1).
pub const MANAGE_SANDBOXES: &str = "MANAGE_SANDBOXES";
/// The queue kind of the provision run (C15).
pub const PROVISION_KIND: &str = "core.sandboxes.provision";
/// The queue kind of the archive run.
pub const ARCHIVE_KIND: &str = "core.sandboxes.archive";
/// Finalize a first-admin invitation after an initial copy has failed durably.
pub const FIRST_ADMIN_KIND: &str = "core.sandboxes.first-admin";
/// The copy's excluded types (C10).
pub const EXCLUDED_TYPES: &str = "sandboxes.excluded-types";
/// The copy's excluded setting keys (C10).
pub const EXCLUDED_SETTINGS: &str = "sandboxes.excluded-settings";

const REQUIRED: &str = "Sandboxes need MANAGE_SANDBOXES";
const NEEDS_SESSION: &str = "SANDBOX_NEEDS_SESSION";
const OF_SANDBOX: &str = "SANDBOX_OF_SANDBOX";
const OWNER_REQUIRED: &str = "SANDBOX_OWNER_REQUIRED";
const OWNER_INACTIVE: &str = "SANDBOX_OWNER_INACTIVE";
const BUSY: &str = "SANDBOX_BUSY";
const NOT_PROVISIONED: &str = "SANDBOX_NOT_PROVISIONED";
const REQUESTER_REVOKED: &str = "SANDBOX_REQUESTER_REVOKED";
const SANDBOX_ARCHIVES: &str = "sandbox-archives";
const NAME: &str = "/data/attributes/name";
/// The longest tenant slug (spec p1/06 R1).
const SLUG_MAX: usize = 63;
/// The longest description.
const DESCRIPTION_MAX: usize = 500;
/// A failure's bounded detail (R12).
const DETAIL_MAX: usize = 500;

/// Both runs: 2 attempts, 60 s apart, 900 s each (the `job-types` rows).
fn run_policy() -> JobPolicy {
    JobPolicy {
        max_attempts: 2,
        backoff: Duration::from_secs(60),
        timeout: Duration::from_secs(900),
    }
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn forbidden(code: &str, detail: &str) -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, code, detail)
}

fn conflict(code: &str, detail: &str) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, code, detail)
}

fn at(code: &str, detail: impl Into<String>, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, code, detail, pointer)
}

// ---- Admission ------------------------------------------------------------------------------

/// R1: a current, `ACTIVE`, `INTERNAL` caller holding `MANAGE_SANDBOXES` (`401` anonymous).
async fn admitted(state: &AuthzState, head: &RequestHead) -> Result<Caller, ApiError> {
    let caller = state.auth.signed_in(head).await?;
    let principal = &caller.principal;
    if principal.status != "ACTIVE" || principal.user_type != "INTERNAL" || !principal.has(MANAGE_SANDBOXES) {
        return Err(ApiError::forbidden(REQUIRED));
    }
    Ok(caller)
}

/// C7: a write needs a signed-in session: a PAT, a delegated, service or app token is refused.
fn session(caller: &Caller) -> Result<(), ApiError> {
    if caller.amr != Some(Amr::Oidc) || caller.principal.delegation.is_some() {
        return Err(forbidden(NEEDS_SESSION, "Sandbox changes need a signed-in session"));
    }
    Ok(())
}

fn row_id(state: &AuthzState, id: &str) -> Result<Uuid, ApiError> {
    state
        .pipeline
        .stored_id(SANDBOXES, id)
        .or_else(|| Uuid::try_parse(id).ok())
        .ok_or_else(|| ApiError::not_found("No such sandbox"))
}

fn sandboxes_collection(state: &AuthzState) -> Result<core_model::Collection, ApiError> {
    state
        .pipeline
        .registry()
        .get(SANDBOXES)
        .cloned()
        .ok_or_else(|| ApiError::internal(&"the sandboxes collection is not registered"))
}

fn records(state: &AuthzState) -> Result<core_api::RecordsState<crate::RecordGate>, ApiError> {
    state
        .records
        .clone()
        .ok_or_else(|| ApiError::busy(&"the record routes are not ready"))
}

// ---- Reads ----------------------------------------------------------------------------------

/// `GET /{slug}/api/admin/sandboxes`: the generic read of `sandboxes`, newest first unless the
/// request sorts.
pub(crate) async fn list(
    State(state): State<AuthzState>,
    request_id: kn_service::RequestId,
    head: RequestHead,
    Path(_slug): Path<String>,
) -> Result<Response, ApiError> {
    admitted(&state, &head).await?;
    let mut params = core_api::records::query_params(&head);
    if !params.iter().any(|(name, _)| name == "sort") {
        params.push(("sort".to_owned(), "-createdAt".to_owned()));
    }
    let records = records(&state)?;
    Ok(no_store(
        core_api::records::list_with(State(records), request_id, head, SANDBOXES, &params).await,
    ))
}

/// `GET /{slug}/api/admin/sandboxes/{id}`.
pub(crate) async fn get(
    State(state): State<AuthzState>,
    request_id: kn_service::RequestId,
    head: RequestHead,
    Path((_slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    admitted(&state, &head).await?;
    let params = core_api::records::query_params(&head);
    let records = records(&state)?;
    Ok(no_store(
        core_api::records::get_with(State(records), request_id, head, SANDBOXES, id, &params).await,
    ))
}

/// `DELETE /{slug}/api/admin/sandboxes/{id}`: a sandbox is archived, never deleted (C13).
pub(crate) async fn delete(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(_): Path<(String, String)>,
) -> Result<Response, ApiError> {
    admitted(&state, &head).await?;
    Err(ApiError::new(
        StatusCode::METHOD_NOT_ALLOWED,
        "METHOD_NOT_ALLOWED",
        "A sandbox is archived, never deleted",
    ))
}

async fn answer_row(state: &AuthzState, tx: &mut TenantTx<'_>, id: Uuid, slug: &str) -> Result<Value, ApiError> {
    let collection = sandboxes_collection(state)?;
    let row = store::find(&mut Tx::Tenant(tx), &collection, id, false)
        .await?
        .ok_or_else(|| ApiError::internal(&"a written sandbox is missing"))?;
    core_metadata::resource::resource(&collection, &row, &LinkBuilder::new(slug)).map_err(|e| ApiError::internal(&e))
}

// ---- Writes of the parent's rows ------------------------------------------------------------

fn writer_request<'a>(client: Option<&'a kn_audit::Client>) -> Request<'a> {
    Request::platform(PlatformWriter::SANDBOXES, None, client)
}

async fn update_row(
    state: &AuthzState,
    tx: &mut TenantTx<'_>,
    id: Uuid,
    body: Record,
    client: Option<&kn_audit::Client>,
) -> Result<Vec<kn_outbox::PendingReceipt>, ApiError> {
    let collection = sandboxes_collection(state)?;
    let written = state
        .pipeline
        .update(&mut Tx::Tenant(tx), &writer_request(client), &collection, id, body)
        .await?;
    Ok(written.pending)
}

/// One `sandbox.*` audit event of the parent (→ Events): actor `actor`, target the sandbox tenant.
async fn audit(
    state: &AuthzState,
    tx: &mut TenantTx<'_>,
    actor: &Actor,
    client: Option<&kn_audit::Client>,
    event_type: &str,
    row: &SandboxRow,
    details: &impl serde::Serialize,
) -> Result<kn_outbox::PendingReceipt, ApiError> {
    let queue = state
        .pipeline
        .emitter()
        .audit()
        .ok_or_else(|| ApiError::internal(&"sandboxes need the audit queue"))?;
    let event = core_metadata::audit::builder(event_type, actor, None, client)
        .target(Some(kn_audit::Target::new(
            "tenant",
            row.sandbox_tenant_id.as_uuid().to_string(),
            Some(row.slug.clone()),
        )))
        .details(details)
        .build()
        .map_err(|e| ApiError::internal(&e))?;
    Ok(core_metadata::audit::record(queue, &mut Tx::Tenant(tx), event).await?)
}

async fn commit(state: &AuthzState, tx: TenantTx<'_>, pending: Vec<kn_outbox::PendingReceipt>) -> Result<(), ApiError> {
    let receipts = state
        .pipeline
        .emitter()
        .outbox()
        .commit(tx, pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    state.echo(&receipts).await;
    Ok(())
}

// ---- Create ---------------------------------------------------------------------------------

/// The create document's attributes (`sandbox.v1.schema.json#/$defs/create`).
#[derive(Debug, PartialEq)]
struct NewSandbox {
    name: String,
    description: Option<String>,
    copy_config: bool,
}

fn data_of(bytes: &[u8], kind: &str) -> Result<Map<String, Value>, ApiError> {
    let document: Value =
        serde_json::from_slice(bytes).map_err(|_| ApiError::invalid("The body is not a JSON:API document"))?;
    let Some(object) = document.as_object() else {
        return Err(ApiError::invalid("The body is not a JSON:API document"));
    };
    if object.keys().any(|k| k != "data" && k != "jsonapi") {
        return Err(ApiError::invalid("The document has an unknown member"));
    }
    let Some(data) = object.get("data").and_then(Value::as_object) else {
        return Err(ApiError::invalid("The document has no resource object"));
    };
    if data.get("type").and_then(Value::as_str) != Some(kind) {
        return Err(ApiError::at(
            StatusCode::CONFLICT,
            "TYPE_MISMATCH",
            format!("The resource type must be {kind}"),
            "/data/type",
        ));
    }
    Ok(data.clone())
}

fn attributes_of(data: &Map<String, Value>) -> Map<String, Value> {
    data.get("attributes")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

fn parse_create(bytes: &[u8]) -> Result<NewSandbox, ApiError> {
    let data = data_of(bytes, SANDBOXES)?;
    if let Some(key) = data.keys().find(|k| *k != "type" && *k != "attributes") {
        return Err(at(
            "INVALID_PAYLOAD",
            format!("A create holds no {key}"),
            &format!("/data/{key}"),
        ));
    }
    let attributes = attributes_of(&data);
    if let Some(key) = attributes
        .keys()
        .find(|k| !matches!(k.as_str(), "name" | "description" | "copyConfig"))
    {
        return Err(at(
            "INVALID_PAYLOAD",
            format!("{key} is not an attribute of a new sandbox"),
            &format!("/data/attributes/{key}"),
        ));
    }
    let name = attributes
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| at("required", "A sandbox needs a name", NAME))?
        .to_owned();
    let description = match attributes.get("description") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if text.chars().count() <= DESCRIPTION_MAX => Some(text.clone()),
        Some(_) => {
            return Err(at(
                "VALIDATION_FAILED",
                "The description is text of at most 500 characters",
                "/data/attributes/description",
            ));
        }
    };
    let copy_config = match attributes.get("copyConfig") {
        None => true,
        Some(Value::Bool(value)) => *value,
        Some(_) => {
            return Err(at(
                "VALIDATION_FAILED",
                "copyConfig is a boolean",
                "/data/attributes/copyConfig",
            ));
        }
    };
    Ok(NewSandbox {
        name,
        description,
        copy_config,
    })
}

/// R5, C3: the name is already a slug suffix, `2` to `61 − len(parent slug)` characters.
fn check_name(name: &str, parent_slug: &str) -> Result<(), ApiError> {
    let max = SLUG_MAX.saturating_sub(parent_slug.len() + SANDBOX_SEPARATOR.len());
    let shaped = name.len() >= 2
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.ends_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.contains(SANDBOX_SEPARATOR);
    if !shaped {
        return Err(at(
            "VALIDATION_FAILED",
            "A sandbox name is lower-case letters, digits and single hyphens, starting with a letter",
            NAME,
        ));
    }
    if name.len() > max {
        return Err(at(
            "VALIDATION_FAILED",
            format!("The name is at most {max} characters, so the sandbox's slug fits"),
            NAME,
        ));
    }
    Ok(())
}

fn status_of(row: &SandboxRow) -> &'static str {
    row.status.as_str()
}

fn name_taken(state: &AuthzState, row: &SandboxRow) -> ApiError {
    ApiError::at(
        StatusCode::CONFLICT,
        "unique",
        "A sandbox of this tenant has this name",
        NAME,
    )
    .with_meta(meta(&[(
        "conflicting",
        json!({"id": state.pipeline.wire_id(SANDBOXES, row.id), "name": row.name, "status": status_of(row)}),
    )]))
}

/// `POST /{slug}/api/admin/sandboxes` (→ Create, the request).
pub(crate) async fn create(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = admitted(&state, &head).await?;
    session(&caller)?;
    let new = parse_create(&bytes)?;
    let parent = caller.tenant.clone();
    // R4.
    if parent.parent_tenant_id().is_some() {
        return Err(conflict(OF_SANDBOX, "A sandbox cannot create a sandbox"));
    }
    check_name(&new.name, &parent.slug)?;
    let sandbox_slug = format!("{}{SANDBOX_SEPARATOR}{}", parent.slug, new.name);
    if state.provisioner.reserved_slugs().contains(&sandbox_slug) {
        return Err(at(
            core_tenancy::provision::RESERVED,
            "The sandbox's slug is reserved",
            NAME,
        ));
    }
    let mut tx = state
        .db
        .begin_tenant(&parent.scope(), kn_db::NodeBinding::root("core-authz:sandboxes"))
        .await?;
    // R7: any status, archived included.
    if let Some(row) = rows::by_name(&mut tx, &new.name).await? {
        tx.rollback().await?;
        return Err(name_taken(&state, &row));
    }
    // R6: a slug another tenant holds, from the registry.
    if state.tenants.by_slug(&sandbox_slug).is_some() {
        tx.rollback().await?;
        return Err(ApiError::at(
            StatusCode::CONFLICT,
            "unique",
            "Another tenant holds this sandbox's slug",
            NAME,
        ));
    }
    let token = RunToken::generate().map_err(|e| ApiError::internal(&e))?;
    let initiator = Initiator::Oidc {
        tenant_id: parent.id.as_uuid(),
        user_id: caller.principal.user_id,
    };
    let mut body = Record::new();
    body.insert("name".into(), json!(new.name));
    body.insert("description".into(), json!(new.description));
    body.insert("copyConfig".into(), json!(new.copy_config));
    body.insert("slug".into(), json!(sandbox_slug));
    body.insert("sandboxTenantId".into(), json!(Uuid::now_v7()));
    body.insert("status".into(), json!(SandboxStatus::Provisioning.as_str()));
    body.insert("requestedBy".into(), json!(caller.principal.user_id));
    body.insert("runToken".into(), json!(token.expose()));
    body.insert(
        "initiator".into(),
        serde_json::to_value(&initiator).map_err(|e| ApiError::internal(&e))?,
    );
    let collection = sandboxes_collection(&state)?;
    let written = match state
        .pipeline
        .create(
            &mut Tx::Tenant(&mut tx),
            &writer_request(caller.client.as_ref()),
            &collection,
            body,
        )
        .await
    {
        Ok(written) => written,
        Err(error) => {
            tx.rollback().await?;
            return Err(match error.unique_violation() {
                Some(_) => ApiError::at(
                    StatusCode::CONFLICT,
                    "unique",
                    "A sandbox of this tenant has this name",
                    NAME,
                ),
                None => error.into(),
            });
        }
    };
    // The pipeline names the row.
    let id = written
        .record
        .get("id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| ApiError::internal(&"a written sandbox has no id"))?;
    let mut pending = written.pending;
    let system = kn_jobs::NodeContext::system(tx.tenant(), "core.sandboxes.provision");
    JobQueue::core()
        .enqueue(
            &mut tx,
            &system,
            NewJob::new(PROVISION_KIND, json!({"sandboxId": id, "runToken": token.expose()})).with_policy(run_policy()),
        )
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let resource = answer_row(&state, &mut tx, id, &slug).await?;
    pending.shrink_to_fit();
    commit(&state, tx, pending).await?;
    Ok(no_store(crate::error::created(json!({"data": resource}))))
}

// ---- Update ---------------------------------------------------------------------------------

/// `PATCH /{slug}/api/admin/sandboxes/{id}`: `description` only.
pub(crate) async fn update(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = admitted(&state, &head).await?;
    session(&caller)?;
    let row = row_id(&state, &id)?;
    let data = data_of(&bytes, SANDBOXES)?;
    if data.get("id").and_then(Value::as_str) != Some(id.as_str()) {
        return Err(ApiError::at(
            StatusCode::CONFLICT,
            "ID_MISMATCH",
            "The resource id is the URL's",
            "/data/id",
        ));
    }
    let attributes = attributes_of(&data);
    if let Some(key) = attributes.keys().find(|k| *k != "description") {
        return Err(at(
            "immutable",
            format!("{key} cannot be changed"),
            &format!("/data/attributes/{key}"),
        ));
    }
    let mut tx = state
        .db
        .begin_tenant(&caller.tenant.scope(), kn_db::NodeBinding::root("core-authz:sandboxes"))
        .await?;
    if rows::read(&mut tx, row, true).await?.is_none() {
        tx.rollback().await?;
        return Err(ApiError::not_found("No such sandbox"));
    }
    let mut body = Record::new();
    if let Some(description) = attributes.get("description") {
        let fits = match description {
            Value::Null => true,
            Value::String(text) => text.chars().count() <= DESCRIPTION_MAX,
            _ => false,
        };
        if !fits {
            tx.rollback().await?;
            return Err(at(
                "VALIDATION_FAILED",
                "The description is text of at most 500 characters",
                "/data/attributes/description",
            ));
        }
        body.insert("description".into(), description.clone());
    }
    let pending = update_row(&state, &mut tx, row, body, caller.client.as_ref()).await?;
    let resource = answer_row(&state, &mut tx, row, &slug).await?;
    commit(&state, tx, pending).await?;
    Ok(no_store(document(StatusCode::OK, json!({"data": resource}))))
}

// ---- Owner ----------------------------------------------------------------------------------

/// The copy's scope (C10), read from the parent's settings, plus the `sandboxInherit` keys (C4):
/// `SANDBOX_LIMITS` writes those, never the copy, so a refresh neither compares nor binds them.
async fn copy_scope(state: &AuthzState, parent: TenantId) -> Result<Scope, ApiError> {
    let settings = state.settings.tenant(parent).await.map_err(|e| ApiError::busy(&e))?;
    let excluded_types: Vec<String> = settings.get_or(EXCLUDED_TYPES, vec!["auth-methods".to_owned()]);
    let excluded_settings: Vec<String> = settings.get_or(EXCLUDED_SETTINGS, vec!["config.managed-by-git".to_owned()]);
    let inherited = inherit_keys(state).await?;
    Ok(Scope {
        excluded_types: excluded_types.into_iter().collect(),
        excluded_settings: excluded_settings
            .into_iter()
            .chain(inherited.keys().iter().cloned())
            .collect(),
    })
}

/// The owner evidence's caller in the sandbox (→ Owner): the sandbox tenant, `adminUserId` read
/// `ACTIVE` and `INTERNAL` in the sandbox's `TenantTx` (else `403 SANDBOX_OWNER_INACTIVE`), `amr`
/// `oidc` (every owner route needs a session, C7, and the provision run's initiator was one), never
/// a platform admin. The permissions are pinned at the apply's admission from the sandbox's bundle
/// (`config_plan::admit`), so a sandbox admin who narrows the owner's profile narrows a refresh.
pub(crate) async fn owner_caller(state: &AuthzState, owner: &SandboxOwner) -> Result<Caller, ApiError> {
    let sandbox = owner.target().tenant().clone();
    let mut tx = state
        .db
        .begin_tenant(&sandbox.scope(), kn_db::NodeBinding::root("core-authz:sandboxes"))
        .await?;
    let principal = principal::read(&mut tx, owner.sandbox_user(), false).await?;
    tx.commit().await?;
    let principal = principal
        .filter(|p| p.status == "ACTIVE" && p.user_type == "INTERNAL")
        .ok_or_else(|| forbidden(OWNER_INACTIVE, "The owner's sandbox user is not active"))?;
    // Kn-dev spec p9/02 R26: the owner's sandbox user acts at the sandbox's root.
    let binding = kn_service::assertion::Binding {
        node: sandbox.id.as_uuid(),
        assignment: principal
            .assignment
            .as_ref()
            .map(|a| a.id)
            .ok_or_else(|| forbidden(OWNER_INACTIVE, "The owner's sandbox user is not active"))?,
    };
    Ok(Caller {
        tenant: sandbox,
        principal,
        amr: Some(Amr::Oidc),
        client: None,
        binding,
    })
}

/// The parent's tree as `user`, without the scope's items (C10).
async fn export_copy(
    state: &AuthzState,
    parent: &kn_db::TenantScope,
    user: Uuid,
    scope: &Scope,
) -> Result<Vec<TreeFile>, ApiError> {
    Ok(crate::config_export::export_scoped(state, parent, user, scope)
        .await?
        .files)
}

/// The owner's sandbox email, which the rebinding names (C11).
fn owner_email(caller: &Caller) -> Result<String, ApiError> {
    caller
        .principal
        .email
        .clone()
        .map(|email| email.to_lowercase())
        .ok_or_else(|| forbidden(OWNER_INACTIVE, "The owner's sandbox user has no email"))
}

/// The row of a refresh route, its status checked (→ Refresh), and its target.
async fn refresh_target(state: &AuthzState, tx: &mut TenantTx<'_>, id: Uuid) -> Result<SandboxTarget, ApiError> {
    let row = rows::read(tx, id, false)
        .await?
        .ok_or_else(|| ApiError::not_found("No such sandbox"))?;
    match row.status {
        SandboxStatus::Provisioning | SandboxStatus::Archiving => {
            return Err(conflict(BUSY, "The sandbox is being provisioned or archived"));
        }
        SandboxStatus::Archived => return Err(conflict(SANDBOX_ARCHIVED, "The sandbox is archived")),
        SandboxStatus::Active | SandboxStatus::Failed => {}
    }
    SandboxTarget::of(tx, &state.tenants, &row)
        .ok_or_else(|| conflict(NOT_PROVISIONED, "The sandbox tenant was never created"))
}

fn owner_of(target: &SandboxTarget, caller: &Caller) -> Result<SandboxOwner, ApiError> {
    if target.row().requested_by != caller.principal.user_id {
        return Err(forbidden(OWNER_REQUIRED, "Only the sandbox's owner may refresh it"));
    }
    target
        .owner(caller.principal.user_id)
        .ok_or_else(|| conflict(NOT_PROVISIONED, "The sandbox tenant was never created"))
}

/// Refresh step 1 and the owner: the row, the owner check, the export (all in the parent).
async fn refresh_inputs(
    state: &AuthzState,
    caller: &Caller,
    id: Uuid,
) -> Result<(SandboxOwner, Vec<TreeFile>, Scope), ApiError> {
    let parent = caller.tenant.scope();
    let mut tx = state
        .db
        .begin_tenant(&parent, kn_db::NodeBinding::root("core-authz:sandboxes"))
        .await?;
    let target = refresh_target(state, &mut tx, id).await;
    tx.commit().await?;
    let owner = owner_of(&target?, caller)?;
    let scope = copy_scope(state, parent.id()).await?;
    let files = export_copy(state, &parent, caller.principal.user_id, &scope).await?;
    Ok((owner, files, scope))
}

/// `POST /{slug}/api/admin/sandboxes/{id}/refresh-plans` (→ Refresh): writes nothing.
pub(crate) async fn refresh_plan(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_slug, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = admitted(&state, &head).await?;
    session(&caller)?;
    let id = row_id(&state, &id)?;
    action(&bytes, config_plan::SANDBOX_REFRESH_PLANS)?;
    let (owner, files, scope) = refresh_inputs(&state, &caller, id).await?;
    let sandbox = owner_caller(&state, &owner).await?;
    let copy = SandboxCopy {
        scope,
        owner_email: owner_email(&sandbox)?,
        create_run: None,
    };
    let body = config_plan::sandbox_plan(&state, &sandbox, files, copy).await?;
    Ok(no_store(document(StatusCode::OK, body)))
}

/// An action document with no attributes (`sandbox.v1.schema.json#/$defs/action`).
fn action(bytes: &[u8], kind: &str) -> Result<(), ApiError> {
    let data = data_of(bytes, kind)?;
    if data.keys().any(|k| k != "type" && k != "attributes") || !attributes_of(&data).is_empty() {
        return Err(ApiError::invalid("The action takes no attributes"));
    }
    Ok(())
}

/// The refresh document's attributes.
fn parse_refresh(bytes: &[u8]) -> Result<(String, bool, bool), ApiError> {
    let data = data_of(bytes, config_plan::SANDBOX_REFRESHES)?;
    let attributes = attributes_of(&data);
    if let Some(key) = attributes
        .keys()
        .find(|k| !matches!(k.as_str(), "planDigest" | "touchesAdministrators" | "allowDestructive"))
    {
        return Err(at(
            "INVALID_PAYLOAD",
            format!("{key} is not an attribute of a refresh"),
            &format!("/data/attributes/{key}"),
        ));
    }
    let digest = attributes
        .get("planDigest")
        .and_then(Value::as_str)
        .filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
        .ok_or_else(|| {
            at(
                "required",
                "A refresh names its plan's digest",
                "/data/attributes/planDigest",
            )
        })?
        .to_owned();
    let flag = |name: &str| -> Result<bool, ApiError> {
        match attributes.get(name) {
            None => Ok(false),
            Some(Value::Bool(value)) => Ok(*value),
            Some(_) => Err(at(
                "VALIDATION_FAILED",
                format!("{name} is a boolean"),
                &format!("/data/attributes/{name}"),
            )),
        }
    };
    Ok((digest, flag("touchesAdministrators")?, flag("allowDestructive")?))
}

/// `POST /{slug}/api/admin/sandboxes/{id}/refreshes` (→ Refresh).
pub(crate) async fn refresh(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = admitted(&state, &head).await?;
    session(&caller)?;
    let id = row_id(&state, &id)?;
    let (digest, touches, allow_destructive) = parse_refresh(&bytes)?;
    let (owner, files, scope) = refresh_inputs(&state, &caller, id).await?;
    // Step 2: the parent's tier and inherited values, committed on their own.
    apply_limits(&state, owner.target()).await?;
    // Step 3.
    let sandbox = owner_caller(&state, &owner).await?;
    let copy = SandboxCopy {
        scope,
        owner_email: owner_email(&sandbox)?,
        create_run: None,
    };
    let request_id = core_settings::api::request_id(&head.headers);
    let applied = config_plan::sandbox_apply(
        &state,
        &sandbox,
        files,
        copy,
        Some(digest),
        touches,
        allow_destructive,
        request_id,
    )
    .await?;
    let apply_id = match applied {
        SandboxApplied::Applied(apply_id) => Some(apply_id),
        SandboxApplied::NoChanges => None,
    };
    // Step 4: only a row still ACTIVE or FAILED (S5). An empty plan applied nothing: a `FAILED`
    // row still becomes `ACTIVE`, with no apply and no event.
    let actor = Actor::User {
        tenant_id: caller.tenant.id,
        user_id: caller.principal.user_id,
        via: None,
        credential: Default::default(),
    };
    let mut tx = state
        .db
        .begin_tenant(&caller.tenant.scope(), kn_db::NodeBinding::root("core-authz:sandboxes"))
        .await?;
    let row = rows::read(&mut tx, id, true).await?;
    match row {
        Some(row) if matches!(row.status, SandboxStatus::Active | SandboxStatus::Failed) => {
            let mut body = Record::new();
            body.insert("status".into(), json!(SandboxStatus::Active.as_str()));
            body.insert("failure".into(), Value::Null);
            if let Some(apply_id) = apply_id {
                body.insert("lastAppliedAt".into(), json!(jiff::Timestamp::now().to_string()));
                body.insert("lastApplyId".into(), json!(apply_id.to_string()));
            }
            let mut pending = update_row(&state, &mut tx, id, body, caller.client.as_ref()).await?;
            if let Some(apply_id) = apply_id {
                pending.push(
                    audit(
                        &state,
                        &mut tx,
                        &actor,
                        caller.client.as_ref(),
                        "sandbox.refreshed",
                        &row,
                        &kn_audit::details::SandboxRefreshed {
                            sandbox_id: row.sandbox_tenant_id.as_uuid(),
                            apply_id,
                        },
                    )
                    .await?,
                );
            }
            commit(&state, tx, pending).await?;
        }
        _ => tx.rollback().await?,
    }
    let Some(apply_id) = apply_id else {
        return Ok(no_store(document(
            StatusCode::OK,
            json!({"data": null, "meta": {"outcome": "no-changes"}}),
        )));
    };
    let resource = config_plan::sandbox_apply_resource(
        &state,
        &owner.target().tenant().scope(),
        apply_id,
        &LinkBuilder::new(&owner.target().tenant().slug),
    )
    .await?;
    let _ = slug;
    Ok(no_store(document(StatusCode::OK, json!({"data": resource}))))
}

// ---- Archive --------------------------------------------------------------------------------

/// `POST /{slug}/api/admin/sandboxes/{id}/archives` (→ Archive): `202` with the row.
pub(crate) async fn archive(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = admitted(&state, &head).await?;
    session(&caller)?;
    let id = row_id(&state, &id)?;
    action(&bytes, SANDBOX_ARCHIVES)?;
    let mut tx = state
        .db
        .begin_tenant(&caller.tenant.scope(), kn_db::NodeBinding::root("core-authz:sandboxes"))
        .await?;
    let Some(row) = rows::read(&mut tx, id, true).await? else {
        tx.rollback().await?;
        return Err(ApiError::not_found("No such sandbox"));
    };
    let refused = match row.status {
        SandboxStatus::Provisioning | SandboxStatus::Archiving => {
            Some(conflict(BUSY, "The sandbox is being provisioned or archived"))
        }
        SandboxStatus::Archived => Some(conflict(SANDBOX_ARCHIVED, "The sandbox is archived")),
        SandboxStatus::Active | SandboxStatus::Failed => None,
    };
    if let Some(error) = refused {
        tx.rollback().await?;
        return Err(error);
    }
    let token = RunToken::generate().map_err(|e| ApiError::internal(&e))?;
    let mut body = Record::new();
    body.insert("status".into(), json!(SandboxStatus::Archiving.as_str()));
    body.insert("runToken".into(), json!(token.expose()));
    body.insert("archivedBy".into(), json!(caller.principal.user_id));
    let pending = update_row(&state, &mut tx, id, body, caller.client.as_ref()).await?;
    let system = kn_jobs::NodeContext::system(tx.tenant(), "core.sandboxes.archive");
    JobQueue::core()
        .enqueue(
            &mut tx,
            &system,
            NewJob::new(ARCHIVE_KIND, json!({"sandboxId": id, "runToken": token.expose()})).with_policy(run_policy()),
        )
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let resource = answer_row(&state, &mut tx, id, &slug).await?;
    commit(&state, tx, pending).await?;
    Ok(no_store(document(StatusCode::ACCEPTED, json!({"data": resource}))))
}

// ---- The typed writers' effects -------------------------------------------------------------

/// Refresh step 2 (C4, R8): in the sandbox's `TenantTx`, as `SANDBOX_LIMITS`, the parent's tier as
/// the sandbox's edition and the parent's tenant-scope values of the flagged definitions as the
/// sandbox's own; a flagged value the parent does not hold is removed. Idempotent; commits alone.
pub(crate) async fn apply_limits(state: &AuthzState, target: &SandboxTarget) -> Result<(), ApiError> {
    let keys = inherit_keys(state).await?;
    let parent = state
        .tenants
        .get(target.parent())
        .ok_or_else(|| ApiError::busy(&"the parent is not in the registry"))?;
    let mut tx = state
        .db
        .begin_tenant(&parent.scope(), kn_db::NodeBinding::root("core-authz:sandboxes"))
        .await?;
    let inherited = Inherited::read(&mut tx, &keys).await?;
    tx.commit().await?;
    let sandbox = target.tenant();
    let actor = Actor::Platform(PlatformWriter::SANDBOX_LIMITS);
    let request = Request::platform(PlatformWriter::SANDBOX_LIMITS, None, None);
    let registry = state.pipeline.registry();
    let values = registry
        .get(kn_settings::SETTING_VALUES)
        .ok_or_else(|| ApiError::internal(&"the setting-values collection is missing"))?;
    let tenants = registry
        .get(core_tenancy::TENANTS)
        .ok_or_else(|| ApiError::internal(&"the tenants collection is missing"))?;
    let mut tx = state
        .db
        .begin_tenant(&sandbox.scope(), kn_db::NodeBinding::root("core-authz:sandboxes"))
        .await?;
    let mut pending = Vec::new();
    let edition: String = sqlx::query_scalar("SELECT edition FROM tenant WHERE id = $1")
        .bind(sandbox.id.as_uuid())
        .fetch_one(tx.conn())
        .await?;
    if edition != inherited.edition() {
        let mut body = Record::new();
        body.insert("edition".into(), json!(inherited.edition()));
        let written = state
            .pipeline
            .update(&mut Tx::Tenant(&mut tx), &request, tenants, sandbox.id.as_uuid(), body)
            .await?;
        pending.extend(written.pending);
    }
    for key in keys.keys() {
        let wanted = inherited.values().iter().find(|(k, _)| k == key).map(|(_, v)| v);
        let held: Option<(Uuid, Value)> = sqlx::query_as(
            "SELECT id, value FROM setting_value WHERE tenant_id = $1 AND scope = 'tenant' AND key = $2",
        )
        .bind(sandbox.id.as_uuid())
        .bind(key)
        .fetch_optional(tx.conn())
        .await?;
        let written = match (held, wanted) {
            (Some((_, held)), Some(wanted)) if &held == wanted => None,
            (Some((id, _)), Some(wanted)) => {
                let mut body = Record::new();
                body.insert("value".into(), wanted.clone());
                Some(
                    state
                        .pipeline
                        .update(&mut Tx::Tenant(&mut tx), &request, values, id, body)
                        .await?,
                )
            }
            (Some((id, _)), None) => Some(
                state
                    .pipeline
                    .delete(&mut Tx::Tenant(&mut tx), &request, values, id, true)
                    .await?,
            ),
            (None, Some(wanted)) => {
                let mut body = Record::new();
                body.insert("scope".into(), json!("tenant"));
                body.insert("key".into(), json!(key));
                body.insert("value".into(), wanted.clone());
                Some(
                    state
                        .pipeline
                        .create(&mut Tx::Tenant(&mut tx), &request, values, body)
                        .await?,
                )
            }
            (None, None) => None,
        };
        if let Some(written) = written {
            pending.extend(written.pending);
        }
    }
    let _ = actor;
    commit(state, tx, pending).await
}

async fn inherit_keys(state: &AuthzState) -> Result<InheritKeys, ApiError> {
    let mut tx = state.db.begin_platform(SANDBOX_INHERIT_TX).await?;
    let keys = InheritKeys::read(&mut tx).await?;
    tx.commit().await?;
    Ok(keys)
}

/// Archive step 2: in the sandbox's `TenantTx`, as `SANDBOX_LIFECYCLE`, holding the sandbox's
/// tenant guard exclusive so an apply in flight finishes first, spec p1/06's status write to
/// `DECOMMISSIONED` with its `ConfigChanged` and `security` line. Already decommissioned: done.
pub(crate) async fn decommission(state: &AuthzState, target: &SandboxTarget) -> Result<(), ApiError> {
    let sandbox = target.tenant();
    let scope = sandbox.scope();
    let authority = state
        .preparation
        .as_ref()
        .ok_or_else(|| ApiError::busy(&"security preparation unavailable"))?;
    let mut prepared = authority
        .begin_with_export_guards(
            &scope,
            None,
            &[ExportWriteTarget::existing(
                scope.clone(),
                ExportGuardMode::AccessExclusive,
            )],
            tokio::time::Instant::now() + Duration::from_secs(30),
        )
        .await?;
    let status: String = sqlx::query_scalar("SELECT status FROM tenant WHERE id = $1")
        .bind(sandbox.id.as_uuid())
        .fetch_one(prepared.conn())
        .await?;
    if status == TenantStatus::Decommissioned.as_str() {
        drop(prepared);
        return Ok(());
    }
    let mut tx = prepared
        .narrow(kn_db::NodeBinding::root("core-authz:sandboxes"))
        .await?;
    let tenants = state
        .pipeline
        .registry()
        .get(core_tenancy::TENANTS)
        .ok_or_else(|| ApiError::internal(&"the tenants collection is missing"))?;
    let mut body = Record::new();
    body.insert("status".into(), json!(TenantStatus::Decommissioned.as_str()));
    let request = Request::platform(PlatformWriter::SANDBOX_LIFECYCLE, None, None);
    let written = match state
        .pipeline
        .update(&mut Tx::Tenant(&mut tx), &request, tenants, sandbox.id.as_uuid(), body)
        .await
    {
        Ok(written) => written,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    commit(state, tx, written.pending).await?;
    tracing::info!(
        target: "security",
        action = "tenant.status.DECOMMISSIONED",
        tenant_id = %sandbox.id,
        parent_tenant_id = %target.parent(),
        actor = "sandbox-lifecycle",
        "sandbox decommissioned"
    );
    Ok(())
}

// ---- The runs -------------------------------------------------------------------------------

/// How a run attempt ended.
#[derive(Debug, PartialEq, Eq)]
pub enum RunEnd {
    /// Done, or nothing to do (B5).
    Done,
    /// A transient failure: the queue retries.
    Retry(String),
}

/// A run's parameters.
fn run_parameters(payload: &Value) -> Option<(Uuid, RunToken)> {
    let id = payload
        .get("sandboxId")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())?;
    let token = payload.get("runToken").and_then(Value::as_str)?;
    Some((id, RunToken::from_parameter(token)))
}

/// A failure the run records on its row (R12): the step's code and a bounded detail.
#[derive(Debug)]
struct Failure {
    code: String,
    detail: String,
    transient: bool,
}

impl From<ApiError> for Failure {
    fn from(error: ApiError) -> Self {
        let transient = error.status() == StatusCode::SERVICE_UNAVAILABLE || error.status().is_server_error();
        let detail = error
            .errors()
            .first()
            .and_then(|e| e.get("detail"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .chars()
            .take(DETAIL_MAX)
            .collect();
        Self {
            code: error.code().to_owned(),
            detail,
            transient,
        }
    }
}

impl From<kn_db::DbError> for Failure {
    fn from(error: kn_db::DbError) -> Self {
        ApiError::from(error).into()
    }
}

impl From<sqlx::Error> for Failure {
    fn from(error: sqlx::Error) -> Self {
        kn_db::DbError::from(error).into()
    }
}

impl From<WriteError> for Failure {
    fn from(error: WriteError) -> Self {
        ApiError::from(error).into()
    }
}

fn failure(code: &str, detail: &str) -> Failure {
    Failure {
        code: code.to_owned(),
        detail: detail.to_owned(),
        transient: false,
    }
}

/// `core.sandboxes.provision` (→ Create, the provision run), one attempt. `job_tenant` is the
/// parent (the run was enqueued in its transaction); `run` is the job's id. A definitive failure
/// writes `FAILED` at once; a transient one retries, and [`give_up`] writes it after the last.
pub async fn provision_run(state: &AuthzState, job_tenant: &kn_db::TenantScope, run: Uuid, payload: &Value) -> RunEnd {
    let Some((id, token)) = run_parameters(payload) else {
        return RunEnd::Done;
    };
    match provision_steps(state, job_tenant, run, id, &token).await {
        Ok(()) => RunEnd::Done,
        Err(failed) if failed.transient => RunEnd::Retry(format!("{}: {}", failed.code, failed.detail)),
        Err(failed) => {
            if let Err(error) = record_failed(state, job_tenant, id, &token, SandboxStatus::Provisioning, &failed).await
            {
                return RunEnd::Retry(format!("{}: {}", error.code(), "the failure was not recorded"));
            }
            RunEnd::Done
        }
    }
}

async fn provision_steps(
    state: &AuthzState,
    parent: &kn_db::TenantScope,
    run: Uuid,
    id: Uuid,
    token: &RunToken,
) -> Result<(), Failure> {
    // Step 1, the parent's TenantTx as the requester.
    let keys = inherit_keys(state).await?;
    let mut tx = state
        .db
        .begin_tenant(parent, kn_db::NodeBinding::root("core-authz:sandboxes"))
        .await?;
    let inherited = Inherited::read(&mut tx, &keys).await?;
    let request = match SandboxRequest::read(&mut tx, id, token, &inherited).await? {
        Ok(request) => request,
        Err(RequestRefusal::NotThisRun) => {
            tx.rollback().await?;
            return Ok(());
        }
        Err(RequestRefusal::ParentIsSandbox) => {
            tx.rollback().await?;
            return Err(failure(OF_SANDBOX, "A sandbox cannot create a sandbox"));
        }
        Err(RequestRefusal::RequesterGone) => {
            tx.rollback().await?;
            return Err(failure(
                REQUESTER_REVOKED,
                "The requester may no longer manage sandboxes",
            ));
        }
    };
    let row = rows::read(&mut tx, id, false)
        .await?
        .ok_or_else(|| failure("INTERNAL_ERROR", "the row is gone"))?;
    let requester = principal::read(&mut tx, request.requested_by(), false)
        .await?
        .filter(|p| p.status == "ACTIVE" && p.user_type == "INTERNAL" && p.has(MANAGE_SANDBOXES));
    tx.commit().await?;
    if requester.is_none() {
        return Err(failure(
            REQUESTER_REVOKED,
            "The requester may no longer manage sandboxes",
        ));
    }
    let scope = copy_scope(state, parent.id()).await?;
    let files = if row.copy_config {
        Some(export_copy(state, parent, request.requested_by(), &scope).await?)
    } else {
        None
    };
    // Step 2, one PlatformTx.
    let admin = provision_tenant(state, &request, row.copy_config.then_some(run)).await?;
    // Step 3, the parent: adminUserId.
    let mut tx = state
        .db
        .begin_tenant(parent, kn_db::NodeBinding::root("core-authz:sandboxes"))
        .await?;
    let Some(row) = rows::read_run(&mut tx, id, SandboxStatus::Provisioning, token).await? else {
        tx.rollback().await?;
        return Ok(());
    };
    if row.admin_user_id.is_none() {
        let mut body = Record::new();
        body.insert("adminUserId".into(), json!(admin.to_string()));
        let pending = update_row(state, &mut tx, id, body, None).await?;
        commit(state, tx, pending).await?;
    } else {
        tx.rollback().await?;
    }
    // Step 4, the sandbox as the owner.
    let mut tx = state
        .db
        .begin_tenant(parent, kn_db::NodeBinding::root("core-authz:sandboxes"))
        .await?;
    let row = rows::read(&mut tx, id, false)
        .await?
        .ok_or_else(|| failure("INTERNAL_ERROR", "the row is gone"))?;
    let target = SandboxTarget::of(&tx, &state.tenants, &row);
    tx.commit().await?;
    let target = target.ok_or_else(|| Failure {
        code: "SERVICE_UNAVAILABLE".to_owned(),
        detail: "the sandbox tenant is not in the registry yet".to_owned(),
        transient: true,
    })?;
    let mut apply_id = None;
    if let Some(files) = files {
        let owner = target
            .owner(request.requested_by())
            .ok_or_else(|| failure("INTERNAL_ERROR", "the owner is not set"))?;
        let sandbox = owner_caller(state, &owner).await?;
        let copy = SandboxCopy {
            scope,
            owner_email: owner_email(&sandbox)?,
            create_run: Some(run),
        };
        match config_plan::sandbox_apply(state, &sandbox, files, copy, None, true, true, run.to_string()).await? {
            SandboxApplied::Applied(id) => apply_id = Some(id),
            SandboxApplied::NoChanges => {}
        }
    }
    // Step 5, the parent: ACTIVE.
    let mut tx = state
        .db
        .begin_tenant(parent, kn_db::NodeBinding::root("core-authz:sandboxes"))
        .await?;
    let Some(row) = rows::read_run(&mut tx, id, SandboxStatus::Provisioning, token).await? else {
        tx.rollback().await?;
        return Ok(());
    };
    let mut body = Record::new();
    body.insert("status".into(), json!(SandboxStatus::Active.as_str()));
    body.insert("failure".into(), Value::Null);
    body.insert("runToken".into(), Value::Null);
    if let Some(apply_id) = apply_id {
        body.insert("lastAppliedAt".into(), json!(jiff::Timestamp::now().to_string()));
        body.insert("lastApplyId".into(), json!(apply_id.to_string()));
    }
    let mut pending = update_row(state, &mut tx, id, body, None).await?;
    let actor = Actor::User {
        tenant_id: parent.id(),
        user_id: request.requested_by(),
        via: None,
        credential: Default::default(),
    };
    pending.push(
        audit(
            state,
            &mut tx,
            &actor,
            None,
            "sandbox.created",
            &row,
            &kn_audit::details::SandboxCreated {
                sandbox_id: row.sandbox_tenant_id.as_uuid(),
            },
        )
        .await?,
    );
    commit(state, tx, pending).await?;
    Ok(())
}

/// Provision step 2: the sandbox tenant, its package, its first admin, the first-admin invitation
/// trigger and the inherited values, in one `PlatformTx`. Answers the first admin; a resumed run
/// finds the tenant made and answers its first admin.
async fn provision_tenant(
    state: &AuthzState,
    request: &SandboxRequest,
    copy_run: Option<Uuid>,
) -> Result<Uuid, Failure> {
    let mut tx = state.db.begin_platform(SANDBOX_PROVISION_TX).await?;
    let done = match state.provisioner.provision_sandbox(&mut tx, request).await {
        Ok(done) => done,
        Err(error) => {
            tx.rollback().await?;
            return Err(ApiError::from(error).into());
        }
    };
    let Some(mut done) = done else {
        tx.rollback().await?;
        // The tenant exists under this parent: its first admin is its first user.
        let sandbox = state.tenants.get(request.sandbox()).ok_or_else(|| Failure {
            code: "SERVICE_UNAVAILABLE".to_owned(),
            detail: "the sandbox tenant is not in the registry yet".to_owned(),
            transient: true,
        })?;
        let mut tx = state
            .db
            .begin_tenant(&sandbox.scope(), kn_db::NodeBinding::root("core-authz:sandboxes"))
            .await?;
        let admin: Uuid =
            sqlx::query_scalar("SELECT id FROM platform_user WHERE tenant_id = $1 ORDER BY created_at, id LIMIT 1")
                .bind(sandbox.id.as_uuid())
                .fetch_one(tx.conn())
                .await
                .map_err(kn_db::DbError::from)?;
        tx.commit().await?;
        return Ok(admin);
    };
    let target = request.sandbox();
    let projection = core_identity_data::security::target_in_platform(&mut tx, target, done.admin_user_id)
        .await
        .map_err(|e| ApiError::from(kn_db::DbError::from(e)))?
        .ok_or_else(|| failure("INTERNAL_ERROR", "first administrator generation unavailable"))?;
    let work = core_events::invitations::WorkReference {
        id: Uuid::now_v7(),
        subject_generation: projection.subject_generation,
    };
    let initiator: Initiator = request
        .initiator()
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .ok_or_else(|| failure("INTERNAL_ERROR", "the create's initiator is missing"))?;
    crate::api::require_unprotected_creation_source(&mut tx, target, done.admin_user_id).await?;
    let context = kn_nats::EventContext {
        correlation_id: None,
        user_id: None,
        org_node: None,
    };
    if let Some(run) = copy_run {
        // The operation and trusted initiating credential are fixed at user creation.
        // Only the first copy's guarded transaction may advance the captured generation.
        sqlx::query("INSERT INTO sandbox_initial_invitation (tenant_id, operation_id, parent_tenant_id, sandbox_row_id, provision_run_id, user_id, subject_generation, initiator) VALUES ($1,$2,$3,$4,$5,$6,$7,$8)")
            .bind(target.as_uuid()).bind(work.id).bind(request.parent().as_uuid()).bind(request.row()).bind(run)
            .bind(done.admin_user_id).bind(&work.subject_generation).bind(serde_json::to_value(&initiator).map_err(|e| ApiError::internal(&e))?)
            .execute(tx.conn()).await?;
    } else {
        done.pending.push(
            core_events::invitations::emit_platform(
                state.pipeline.emitter(),
                &mut tx,
                target,
                &context,
                done.admin_user_id,
                &work,
                &initiator,
            )
            .await
            .map_err(|e| ApiError::internal(&e))?,
        );
    }
    let receipts = state
        .pipeline
        .emitter()
        .outbox()
        .commit_platform(tx, done.pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    state.echo(&receipts).await;
    Ok(done.admin_user_id)
}

// The immutable authority was inserted with the actual first user. The copy transaction
// can finalize it only after observing that initial generation under its exclusive guard.
#[derive(sqlx::FromRow)]
struct InitialInvitation {
    operation_id: Uuid,
    user_id: Uuid,
    subject_generation: String,
    initiator: Value,
}

pub(crate) struct InitialCopyInvitation {
    authority: InitialInvitation,
    before: core_identity_data::security::TargetProjection,
    user_epochs: (i64, i64),
}

fn eligible_initial(subject: &core_identity_data::security::TargetProjection) -> bool {
    subject.tenant_active && subject.status == "ACTIVE" && subject.user_type == "INTERNAL" && subject.email.is_some()
}

async fn user_epochs(tx: &mut TenantTx<'_>, user: Uuid) -> Result<(i64, i64), ApiError> {
    Ok(sqlx::query_as(
        "SELECT user_epoch, grant_epoch FROM identity_user_security WHERE tenant_id = $1 AND user_id = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(user)
    .fetch_one(tx.conn())
    .await?)
}

/// Capture the invitation authority only in the original create-copy admission before any
/// copy writes, while the same exclusive metadata guard protects the entire apply.
pub(crate) async fn initial_copy_invitation(
    tx: &mut TenantTx<'_>,
    run: Uuid,
    user: Uuid,
    platform_admins: &[Uuid],
) -> Result<Option<InitialCopyInvitation>, ApiError> {
    if platform_admins.contains(&user) {
        return Ok(None);
    }
    let authority: Option<InitialInvitation> = sqlx::query_as("SELECT i.operation_id, i.user_id, i.subject_generation, i.initiator FROM sandbox_initial_invitation i JOIN tenant t ON t.id = i.tenant_id AND t.parent_tenant_id = i.parent_tenant_id WHERE i.tenant_id = $1 AND i.provision_run_id = $2 AND i.user_id = $3 AND NOT EXISTS (SELECT 1 FROM identity_creation_receipt r WHERE r.tenant_id = i.tenant_id AND r.user_id = i.user_id)")
        .bind(tx.tenant().as_uuid()).bind(run).bind(user).fetch_optional(tx.conn()).await?;
    let Some(authority) = authority else { return Ok(None) };
    let Some(before) = core_identity_data::security::target(tx, user).await? else {
        return Ok(None);
    };
    if !eligible_initial(&before) || before.subject_generation != authority.subject_generation {
        return Ok(None);
    }
    let user_epochs = user_epochs(tx, user).await?;
    Ok(Some(InitialCopyInvitation {
        authority,
        before,
        user_epochs,
    }))
}

/// Finalize in the same guarded transaction as the initial copy (including an empty plan).
/// Only the copied metadata epochs can differ. A user/grant/profile assignment change refuses
/// the invitation even if its display values look the same again.
pub(crate) async fn finish_initial_copy_invitation(
    state: &AuthzState,
    tx: &mut TenantTx<'_>,
    permit: InitialCopyInvitation,
) -> Result<Option<kn_outbox::PendingReceipt>, ApiError> {
    let InitialCopyInvitation {
        authority,
        before,
        user_epochs: expected_epochs,
    } = permit;
    let Some(after) = core_identity_data::security::target(tx, authority.user_id).await? else {
        return Ok(None);
    };
    if !eligible_initial(&after)
        || after.email != before.email
        || after.profile_id != before.profile_id
        || after.coordination.incarnation != before.coordination.incarnation
        || user_epochs(tx, authority.user_id).await? != expected_epochs
    {
        return Ok(None);
    }
    let initiator: Initiator = serde_json::from_value(authority.initiator).map_err(|e| ApiError::internal(&e))?;
    let work = core_events::invitations::WorkReference {
        id: authority.operation_id,
        subject_generation: after.subject_generation,
    };
    let context = kn_nats::EventContext {
        correlation_id: None,
        user_id: None,
        org_node: None,
    };
    Ok(Some(
        core_events::invitations::emit(
            state.pipeline.emitter(),
            tx,
            &context,
            authority.user_id,
            &work,
            core_events::invitations::Origin::RuntimeFirstAdmin,
            &initiator,
        )
        .await
        .map_err(|e| ApiError::internal(&e))?,
    ))
}

/// Terminal copy failure enqueues this work in the same parent transaction that records FAILED.
/// Read that exact parent row first, then close the parent transaction before opening the
/// labelled target transaction. A failed copy grants no authority to advance the generation.
async fn finalize_failed_invitation(
    state: &AuthzState,
    parent: &kn_db::TenantScope,
    payload: &Value,
) -> Result<(), ApiError> {
    let Some(id) = payload
        .get("sandboxId")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
    else {
        return Ok(());
    };
    let mut tx = state
        .db
        .begin_tenant(parent, kn_db::NodeBinding::root("core-authz:sandboxes"))
        .await?;
    let Some(row) = rows::read(&mut tx, id, false).await? else {
        return Ok(());
    };
    let requester = principal::read(&mut tx, row.requested_by, false).await?;
    tx.commit().await?;
    if row.status != SandboxStatus::Failed
        || !row.copy_config
        || !requester.is_some_and(|p| p.status == "ACTIVE" && p.user_type == "INTERNAL" && p.has(MANAGE_SANDBOXES))
    {
        return Ok(());
    }
    let target = row.sandbox_tenant_id;
    let mut tx = state.db.begin_platform(SANDBOX_PROVISION_TX).await?;
    tx.security_metadata_exclusive(target).await?;
    let authority: Option<InitialInvitation> = sqlx::query_as("SELECT i.operation_id, i.user_id, i.subject_generation, i.initiator FROM sandbox_initial_invitation i JOIN tenant t ON t.id = i.tenant_id AND t.parent_tenant_id = i.parent_tenant_id WHERE i.tenant_id = $1 AND i.parent_tenant_id = $2 AND i.sandbox_row_id = $3 AND NOT EXISTS (SELECT 1 FROM identity_creation_receipt r WHERE r.tenant_id = i.tenant_id AND r.user_id = i.user_id)")
        .bind(target.as_uuid()).bind(parent.id().as_uuid()).bind(id).fetch_optional(tx.conn()).await?;
    let Some(authority) = authority else { return Ok(()) };
    if row.admin_user_id.is_some_and(|id| id != authority.user_id) {
        return Ok(());
    }
    let Some(subject) = core_identity_data::security::target_in_platform(&mut tx, target, authority.user_id).await?
    else {
        return Ok(());
    };
    if !eligible_initial(&subject) || subject.subject_generation != authority.subject_generation {
        return Ok(());
    }
    let initiator: Initiator = serde_json::from_value(authority.initiator).map_err(|e| ApiError::internal(&e))?;
    if !matches!(&initiator, Initiator::Oidc { tenant_id, user_id } if *tenant_id == parent.id().as_uuid() && *user_id == row.requested_by)
    {
        return Ok(());
    }
    crate::api::require_unprotected_creation_source(&mut tx, target, authority.user_id).await?;
    let work = core_events::invitations::WorkReference {
        id: authority.operation_id,
        subject_generation: subject.subject_generation,
    };
    let context = kn_nats::EventContext {
        correlation_id: None,
        user_id: None,
        org_node: None,
    };
    let pending = core_events::invitations::emit_platform(
        state.pipeline.emitter(),
        &mut tx,
        target,
        &context,
        authority.user_id,
        &work,
        &initiator,
    )
    .await
    .map_err(|e| ApiError::internal(&e))?;
    let receipts = state
        .pipeline
        .emitter()
        .outbox()
        .commit_platform(tx, vec![pending])
        .await
        .map_err(|e| ApiError::internal(&e))?;
    state.echo(&receipts).await;
    Ok(())
}

/// `core.sandboxes.archive` (→ Archive, the run), one attempt.
pub async fn archive_run(state: &AuthzState, job_tenant: &kn_db::TenantScope, payload: &Value) -> RunEnd {
    let Some((id, token)) = run_parameters(payload) else {
        return RunEnd::Done;
    };
    match archive_steps(state, job_tenant, id, &token).await {
        Ok(()) => RunEnd::Done,
        Err(failed) => RunEnd::Retry(format!("{}: {}", failed.code, failed.detail)),
    }
}

async fn archive_steps(
    state: &AuthzState,
    parent: &kn_db::TenantScope,
    id: Uuid,
    token: &RunToken,
) -> Result<(), Failure> {
    let mut tx = state
        .db
        .begin_tenant(parent, kn_db::NodeBinding::root("core-authz:sandboxes"))
        .await?;
    let Some(row) = rows::read_run(&mut tx, id, SandboxStatus::Archiving, token).await? else {
        tx.rollback().await?;
        return Ok(());
    };
    let target = SandboxTarget::of(&tx, &state.tenants, &row);
    tx.commit().await?;
    if let Some(target) = &target {
        decommission(state, target).await?;
    }
    let mut tx = state
        .db
        .begin_tenant(parent, kn_db::NodeBinding::root("core-authz:sandboxes"))
        .await?;
    let Some(row) = rows::read_run(&mut tx, id, SandboxStatus::Archiving, token).await? else {
        tx.rollback().await?;
        return Ok(());
    };
    let archived_by: Option<Uuid> =
        sqlx::query_scalar("SELECT archived_by_id FROM sandbox WHERE tenant_id = $1 AND id = $2")
            .bind(parent.id().as_uuid())
            .bind(id)
            .fetch_one(tx.conn())
            .await
            .map_err(kn_db::DbError::from)?;
    let mut body = Record::new();
    body.insert("status".into(), json!(SandboxStatus::Archived.as_str()));
    body.insert("archivedAt".into(), json!(jiff::Timestamp::now().to_string()));
    body.insert("runToken".into(), Value::Null);
    let mut pending = update_row(state, &mut tx, id, body, None).await?;
    let actor = match archived_by {
        Some(user_id) => Actor::User {
            tenant_id: parent.id(),
            user_id,
            via: None,
            credential: Default::default(),
        },
        None => Actor::Platform(PlatformWriter::SANDBOXES),
    };
    pending.push(
        audit(
            state,
            &mut tx,
            &actor,
            None,
            "sandbox.archived",
            &row,
            &kn_audit::details::SandboxArchived {
                sandbox_id: row.sandbox_tenant_id.as_uuid(),
            },
        )
        .await?,
    );
    commit(state, tx, pending).await?;
    Ok(())
}

/// The queue gave up on a run (its retries are spent): a provision run's row becomes `FAILED`
/// with the last error's code, in `tx`, the transaction that removes the job. An archive run's
/// row stays `ARCHIVING` with the failure, and archiving again is refused until an operator acts.
pub async fn give_up(
    state: &AuthzState,
    tx: &mut TenantTx<'_>,
    kind: &str,
    payload: &Value,
    why: &str,
) -> Result<(), ApiError> {
    let Some((id, token)) = run_parameters(payload) else {
        return Ok(());
    };
    let status = if kind == PROVISION_KIND {
        SandboxStatus::Provisioning
    } else {
        SandboxStatus::Archiving
    };
    let Some(row) = rows::read_run(tx, id, status, &token).await? else {
        return Ok(());
    };
    let (code, detail) = why.split_once(": ").unwrap_or(("INTERNAL_ERROR", why));
    let failed = Failure {
        code: code.to_owned(),
        detail: detail.chars().take(DETAIL_MAX).collect(),
        transient: false,
    };
    let mut pending = failed_in(state, tx, &row, &failed, status).await?;
    // The pending receipts commit with `tx`: the worker commits it.
    pending.clear();
    Ok(())
}

async fn failed_in(
    state: &AuthzState,
    tx: &mut TenantTx<'_>,
    row: &SandboxRow,
    failed: &Failure,
    status: SandboxStatus,
) -> Result<Vec<kn_outbox::PendingReceipt>, ApiError> {
    let code = if failed.code.is_empty() {
        "INTERNAL_ERROR"
    } else {
        &failed.code
    };
    let mut body = Record::new();
    if status == SandboxStatus::Provisioning {
        body.insert("status".into(), json!(SandboxStatus::Failed.as_str()));
        body.insert("runToken".into(), Value::Null);
    }
    body.insert("failure".into(), json!({"code": code, "detail": failed.detail}));
    let mut pending = update_row(state, tx, row.id, body, None).await?;
    if status == SandboxStatus::Provisioning {
        if row.copy_config {
            let system = kn_jobs::NodeContext::system(tx.tenant(), FIRST_ADMIN_KIND);
            JobQueue::core()
                .enqueue(
                    tx,
                    &system,
                    NewJob::new(FIRST_ADMIN_KIND, json!({"sandboxId": row.id})).with_policy(run_policy()),
                )
                .await
                .map_err(|e| ApiError::internal(&e))?;
        }
        let actor = Actor::User {
            tenant_id: tx.tenant(),
            user_id: row.requested_by,
            via: None,
            credential: Default::default(),
        };
        pending.push(
            audit(
                state,
                tx,
                &actor,
                None,
                "sandbox.failed",
                row,
                &kn_audit::details::SandboxFailed {
                    sandbox_id: row.sandbox_tenant_id.as_uuid(),
                    failure_code: code.to_owned(),
                },
            )
            .await?,
        );
    }
    Ok(pending)
}

async fn record_failed(
    state: &AuthzState,
    parent: &kn_db::TenantScope,
    id: Uuid,
    token: &RunToken,
    status: SandboxStatus,
    failed: &Failure,
) -> Result<(), ApiError> {
    let mut tx = state
        .db
        .begin_tenant(parent, kn_db::NodeBinding::root("core-authz:sandboxes"))
        .await?;
    let Some(row) = rows::read_run(&mut tx, id, status, token).await? else {
        tx.rollback().await?;
        return Ok(());
    };
    let pending = failed_in(state, &mut tx, &row, failed, status).await?;
    commit(state, tx, pending).await
}

/// The queue handler of both runs ([`PROVISION_KIND`], [`ARCHIVE_KIND`]), wired in kn-core's
/// `service()`.
#[derive(Clone, Debug)]
pub struct SandboxRuns {
    state: AuthzState,
}

impl SandboxRuns {
    /// The runs over `state`.
    pub fn new(state: AuthzState) -> Self {
        Self { state }
    }
}

impl kn_jobs::Handler for SandboxRuns {
    fn run<'a>(&'a self, job: &'a kn_jobs::Job) -> futures::future::BoxFuture<'a, kn_jobs::Outcome> {
        Box::pin(async move {
            let end = match job.kind.as_str() {
                PROVISION_KIND => provision_run(&self.state, &job.tenant, job.id, &job.payload).await,
                FIRST_ADMIN_KIND => match finalize_failed_invitation(&self.state, &job.tenant, &job.payload).await {
                    Ok(()) => RunEnd::Done,
                    Err(error) => RunEnd::Retry(error.code().to_owned()),
                },
                _ => archive_run(&self.state, &job.tenant, &job.payload).await,
            };
            match end {
                RunEnd::Done => kn_jobs::Outcome::Done,
                RunEnd::Retry(why) => kn_jobs::Outcome::Retry(why),
            }
        })
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a kn_jobs::Job,
        tx: &'a mut TenantTx<'db>,
        why: kn_jobs::GiveUp,
    ) -> futures::future::BoxFuture<'a, kn_jobs::Result<()>> {
        Box::pin(async move {
            if job.kind == FIRST_ADMIN_KIND {
                return Ok(());
            }
            let why = match why {
                kn_jobs::GiveUp::Exhausted(error) => error,
                kn_jobs::GiveUp::TimedOut => "SANDBOX_RUN_TIMEOUT: the run passed its timeout".to_owned(),
                kn_jobs::GiveUp::Abandoned => "SANDBOX_RUN_ABANDONED: the run's process stopped".to_owned(),
                kn_jobs::GiveUp::ContextEnded(reason) => format!("ORG_CONTEXT_ENDED: {reason}"),
            };
            give_up(&self.state, tx, &job.kind, &job.payload, &why)
                .await
                .map_err(|error| kn_jobs::JobError::Invalid(error.code().to_owned()))
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_name_is_a_slug_suffix_that_fits() {
        assert!(check_name("dev", "acme").is_ok());
        for bad in ["d", "Dev", "1dev", "dev-", "de--v", "dev_x", "dév"] {
            assert!(check_name(bad, "acme").is_err(), "{bad}");
        }
        // 63 = len("acme") + 2 + 57.
        assert!(check_name(&"a".repeat(57), "acme").is_ok());
        assert!(check_name(&"a".repeat(58), "acme").is_err());
    }

    #[test]
    fn the_create_document_is_closed() {
        let parsed = parse_create(br#"{"data":{"type":"sandboxes","attributes":{"name":"dev"}}}"#).unwrap();
        assert_eq!(
            parsed,
            NewSandbox {
                name: "dev".into(),
                description: None,
                copy_config: true
            }
        );
        assert!(parse_create(br#"{"data":{"type":"sandboxes","attributes":{"name":"dev","slug":"x"}}}"#).is_err());
        assert!(parse_create(br#"{"data":{"type":"sandboxes","attributes":{}}}"#).is_err());
        assert!(parse_create(br#"{"data":{"type":"tenants","attributes":{"name":"dev"}}}"#).is_err());
    }

    #[test]
    fn a_refresh_names_a_lower_case_digest() {
        let digest = "a".repeat(64);
        let body = format!(r#"{{"data":{{"type":"sandbox-refreshes","attributes":{{"planDigest":"{digest}"}}}}}}"#);
        assert_eq!(parse_refresh(body.as_bytes()).unwrap(), (digest, false, false));
        let upper = format!(
            r#"{{"data":{{"type":"sandbox-refreshes","attributes":{{"planDigest":"{}"}}}}}}"#,
            "A".repeat(64)
        );
        assert!(parse_refresh(upper.as_bytes()).is_err());
    }

    #[test]
    fn the_run_parameters_are_the_row_and_its_token() {
        let id = Uuid::now_v7();
        let (read, token) = run_parameters(&json!({"sandboxId": id, "runToken": "t"})).unwrap();
        assert_eq!((read, token.expose()), (id, "t"));
        assert!(run_parameters(&json!({"sandboxId": id})).is_none());
    }
}
