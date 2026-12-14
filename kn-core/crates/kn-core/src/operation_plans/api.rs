//! The plan routes (R9, R10). Every handler verifies its caller first (`Authenticator::signed_in`).
//!
//! The create checks, in the contract's order: the body (`400` at its pointer); the operation is
//! plannable (`422 OPERATION_NOT_PLANNABLE`); each parameter and the body against their schemas, the
//! body at most `operations.plans.max-body-bytes` (`400`); `slug` or a foreign `tenantId`
//! (`422 CROSS_TENANT_PLAN`); the basis (`400`); the gate under R9's union (`403`); the pending
//! count (`429 TOO_MANY_PENDING_PLANS`). Then the row and `operation-plan.created` in one
//! `TenantTx`.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::body::{Target, resource_object_value};
use core_authz::Caller;
use core_authz::error::{ApiError, created, document, meta};
use core_settings::api::RequestHead;
use kn_jsonapi::{LinkBuilder, QueryParams, page_meta};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::audit::{Event, Who, record};
use super::catalog::{self, CATALOG, NotPlannable, ParameterProblem};
use super::store::{self, Listing, NewPlan, Plan};
use super::{
    CROSS_TENANT_PLAN, OPERATION_NOT_PLANNABLE, OPERATION_PLANS, OperationPlans, PlanSettings, TOO_MANY_PENDING_PLANS,
    resource,
};

/// The permission that lets a session caller read every plan of the tenant (R10).
const VIEW_SETUP: &str = "VIEW_SETUP";
/// The attributes a create document may hold.
const CREATE_ATTRIBUTES: [&str; 5] = ["operation", "parameters", "body", "basis", "note"];
/// A note's longest length, in characters.
const NOTE_MAX: usize = 2000;
/// An operation id's longest length.
const OPERATION_MAX: usize = 128;
/// The states `filter[state]` takes.
const STATES: [&str; 7] = [
    "pending",
    "reserved",
    "applied",
    "failed",
    "unknown",
    "withdrawn",
    "expired",
];

/// A `400 INVALID_PAYLOAD` at `pointer`.
pub(crate) fn invalid_at(detail: &str, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail, pointer)
}

fn not_plannable(operation: &str, why: NotPlannable) -> ApiError {
    let detail = match why {
        NotPlannable::Unknown => "No operation of the contract has this operationId",
        NotPlannable::Tier => "Only a plan-tier operation is drafted as a plan; call this one directly or not at all",
        NotPlannable::Collection => "A records write is planned only for a system collection an agent writes by plan",
    };
    ApiError::at(
        StatusCode::UNPROCESSABLE_ENTITY,
        OPERATION_NOT_PLANNABLE,
        detail,
        "/data/attributes/operation",
    )
    .with_meta(meta(&[("operation", json!(operation))]))
}

fn cross_tenant(pointer: &str) -> ApiError {
    ApiError::at(
        StatusCode::UNPROCESSABLE_ENTITY,
        CROSS_TENANT_PLAN,
        "A plan acts only on the tenant of its URL",
        pointer,
    )
}

/// The draft as parsed from a create document.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Draft {
    pub(crate) operation: String,
    pub(crate) parameters: Map<String, Value>,
    pub(crate) body: Value,
    pub(crate) basis: Option<(String, String)>,
    pub(crate) note: String,
}

/// The create document's shape (`operation-plan.v1#/$defs/create`).
pub(crate) fn parse_create(bytes: &[u8]) -> Result<Draft, ApiError> {
    let body: Value =
        serde_json::from_slice(bytes).map_err(|_| ApiError::invalid("The body is not a JSON:API document"))?;
    let data = resource_object_value(body, Target::Create(OPERATION_PLANS))?;
    if let Some(name) = data.keys().find(|name| !matches!(name.as_str(), "type" | "attributes")) {
        return Err(invalid_at("A plan takes attributes only", &format!("/data/{name}")));
    }
    let attributes = data
        .get("attributes")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid_at("The attributes are an object", "/data/attributes"))?;
    if let Some(name) = attributes
        .keys()
        .find(|name| !CREATE_ATTRIBUTES.contains(&name.as_str()))
    {
        return Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            core_metadata::pipeline::UNKNOWN_ATTRIBUTE,
            "A plan takes operation, parameters, body, basis and note",
            &format!("/data/attributes/{name}"),
        ));
    }
    let operation = match attributes.get("operation") {
        Some(Value::String(op)) if !op.is_empty() && op.chars().count() <= OPERATION_MAX => op.clone(),
        _ => {
            return Err(invalid_at(
                "operation is an operationId of 1 to 128 characters",
                "/data/attributes/operation",
            ));
        }
    };
    let parameters = match attributes.get("parameters") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(parameters)) => {
            for (name, value) in parameters {
                if !matches!(value, Value::String(_) | Value::Number(_) | Value::Bool(_)) {
                    return Err(invalid_at(
                        "A parameter is a string, number or boolean",
                        &format!("/data/attributes/parameters/{}", escape(name)),
                    ));
                }
            }
            parameters.clone()
        }
        Some(_) => return Err(invalid_at("parameters is an object", "/data/attributes/parameters")),
    };
    let body = match attributes.get("body") {
        None | Some(Value::Null) => Value::Null,
        Some(Value::Object(body)) => Value::Object(body.clone()),
        Some(_) => return Err(invalid_at("body is an object or null", "/data/attributes/body")),
    };
    let basis = match attributes.get("basis") {
        None | Some(Value::Null) => None,
        Some(Value::Object(basis)) => {
            if let Some(name) = basis.keys().find(|n| !matches!(n.as_str(), "kind" | "digest")) {
                return Err(invalid_at(
                    "A basis takes kind and digest",
                    &format!("/data/attributes/basis/{}", escape(name)),
                ));
            }
            let kind = match basis.get("kind").and_then(Value::as_str) {
                Some(kind @ ("config" | "tenant-module")) => kind.to_owned(),
                _ => {
                    return Err(invalid_at(
                        "A basis kind is config or tenant-module",
                        "/data/attributes/basis/kind",
                    ));
                }
            };
            let digest = match basis.get("digest").and_then(Value::as_str) {
                Some(digest) if is_hex64(digest) => digest.to_owned(),
                _ => {
                    return Err(invalid_at(
                        "A basis digest is 64 lower-case hex characters",
                        "/data/attributes/basis/digest",
                    ));
                }
            };
            Some((kind, digest))
        }
        Some(_) => return Err(invalid_at("basis is an object or null", "/data/attributes/basis")),
    };
    let note = match attributes.get("note") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(note)) if note.chars().count() <= NOTE_MAX => note.clone(),
        Some(_) => {
            return Err(invalid_at(
                "note is a string of at most 2000 characters",
                "/data/attributes/note",
            ));
        }
    };
    Ok(Draft {
        operation,
        parameters,
        body,
        basis,
        note,
    })
}

/// RFC 6901's escape of one reference token.
fn escape(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}

/// Whether `value` is 64 lower-case hex characters.
pub(crate) fn is_hex64(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The checks of a draft that need no database (steps 2 to 5 of the create), in order, and its
/// operation's method, path template and gate permissions.
pub(crate) fn check_draft(
    draft: &Draft,
    tenant_id: Uuid,
    max_body_bytes: usize,
) -> Result<&'static catalog::Operation, ApiError> {
    let operation = catalog::plannable(&CATALOG, &draft.operation, &draft.parameters)
        .map_err(|why| not_plannable(&draft.operation, why))?;
    match catalog::check_parameters(&CATALOG, operation, &draft.parameters) {
        Ok(()) => {}
        Err(ParameterProblem::Tenant(name)) => {
            return Err(cross_tenant(&format!("/data/attributes/parameters/{}", escape(&name))));
        }
        Err(ParameterProblem::Undeclared(name)) => {
            return Err(invalid_at(
                "The operation has no such path or query parameter",
                &format!("/data/attributes/parameters/{}", escape(&name)),
            ));
        }
        Err(ParameterProblem::Missing(name)) => {
            return Err(invalid_at(
                "The operation requires this parameter",
                &format!("/data/attributes/parameters/{}", escape(&name)),
            ));
        }
        Err(ParameterProblem::Invalid(name)) => {
            return Err(invalid_at(
                "The value does not match the parameter's schema",
                &format!("/data/attributes/parameters/{}", escape(&name)),
            ));
        }
    }
    let size = serde_json::to_vec(&draft.body).map_or(usize::MAX, |bytes| bytes.len());
    if size > max_body_bytes {
        return Err(invalid_at(
            "The body is over operations.plans.max-body-bytes",
            "/data/attributes/body",
        )
        .with_meta(meta(&[("limit", json!(max_body_bytes))])));
    }
    match catalog::check_body(&CATALOG, operation, &draft.body) {
        Ok(()) => {}
        Err(None) if draft.body.is_null() => {
            return Err(invalid_at("The operation requires a body", "/data/attributes/body"));
        }
        Err(None) => return Err(invalid_at("The operation takes no body", "/data/attributes/body")),
        Err(Some(pointer)) => {
            return Err(invalid_at(
                "The body does not match the operation's request schema",
                &format!("/data/attributes/body{pointer}"),
            ));
        }
    }
    let tenant = tenant_id.to_string();
    if let Some(value) = draft.parameters.get("tenantId")
        && catalog::parameter_text(value) != tenant
    {
        return Err(cross_tenant("/data/attributes/parameters/tenantId"));
    }
    if let Some(value) = draft.body.pointer("/data/attributes/tenantId")
        && value.as_str() != Some(tenant.as_str())
    {
        return Err(cross_tenant("/data/attributes/body/data/attributes/tenantId"));
    }
    match (catalog::basis_kind(&draft.operation), &draft.basis) {
        (None, None) => {}
        (None, Some(_)) => {
            return Err(invalid_at(
                "Only applyConfigTree and applyTenantModulePlan take a basis",
                "/data/attributes/basis",
            ));
        }
        (Some(_), None) => {
            return Err(invalid_at(
                "This operation applies a plan: its basis is required",
                "/data/attributes/basis",
            ));
        }
        (Some(kind), Some((sent, digest))) => {
            if kind != sent {
                return Err(invalid_at(
                    &format!("This operation's basis kind is {kind}"),
                    "/data/attributes/basis/kind",
                ));
            }
            let member = format!("/data/attributes/{}", kn_service::operation_plan::DIGEST_MEMBER);
            if draft.body.pointer(&member).and_then(Value::as_str) != Some(digest.as_str()) {
                return Err(invalid_at(
                    "The basis digest is the body's planDigest",
                    "/data/attributes/basis/digest",
                ));
            }
        }
    }
    Ok(operation)
}

/// The permissions any one of which lets a caller draft `draft`'s operation (empty: no gate).
pub(crate) fn gate_of(draft: &Draft, operation: &catalog::Operation) -> Vec<String> {
    if catalog::RECORD_OPERATIONS.contains(&draft.operation.as_str()) {
        let collection = draft.parameters.get("collection").and_then(Value::as_str).unwrap_or("");
        return core_authz::agent_tier::plan_collection_write_permission(collection)
            .map(<[String]>::to_vec)
            .unwrap_or_default();
    }
    catalog::gate_permission(operation)
        .map(str::to_owned)
        .into_iter()
        .collect()
}

/// The request digest of `draft` for `tenant_id` (R9).
pub(crate) fn digest_of(draft: &Draft, tenant_id: Uuid, operation: &catalog::Operation) -> String {
    kn_service::operation_plan::request_digest(
        &tenant_id.to_string(),
        &draft.operation,
        &operation.method,
        &operation.path,
        &draft.parameters,
        &draft.body,
    )
}

fn who(caller: &Caller) -> Who {
    Who::User {
        user: caller.principal.user_id,
        via: caller.principal.via(),
    }
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `POST /{slug}/api/operation-plans` (R9).
pub(crate) async fn create(
    State(state): State<OperationPlans>,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = state.auth.signed_in(&head).await?;
    let limits = PlanSettings::of(&state.settings, caller.tenant.id).await;
    let draft = parse_create(&bytes)?;
    let tenant_id = caller.tenant.id.as_uuid();
    let operation = check_draft(&draft, tenant_id, limits.max_body_bytes)?;
    if !super::gate::may_draft(&caller.principal, &gate_of(&draft, operation)) {
        return Err(ApiError::forbidden("The caller may not draft this operation"));
    }
    let digest = digest_of(&draft, tenant_id, operation);
    let user = caller.principal.user_id;
    let audit = state.audit()?;
    let mut tx = state
        .db
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("kn-core:operation_plans/api"),
        )
        .await?;
    store::lock_requester(&mut tx, user).await?;
    if store::pending_of(&mut tx, user).await? >= limits.max_pending {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            TOO_MANY_PENDING_PLANS,
            "Too many plans are waiting for their person: withdraw one or wait for one to be decided",
        )
        .with_meta(meta(&[("limit", json!(limits.max_pending))])));
    }
    let method = operation.method.to_ascii_uppercase();
    let plan = store::insert(
        &mut tx,
        &NewPlan {
            id: Uuid::now_v7(),
            operation: &draft.operation,
            method: &method,
            path_template: &operation.path,
            parameters: &Value::Object(draft.parameters.clone()),
            body: &draft.body,
            basis: draft.basis.as_ref().map(|(k, d)| (k.as_str(), d.as_str())),
            note: &draft.note,
            request_digest: &digest,
            requested_by: user,
            via: caller.principal.via(),
            org_assignment: Some(caller.binding.assignment),
            ttl_seconds: limits.ttl_seconds,
        },
    )
    .await?;
    let pending = record(
        audit,
        &mut tx,
        Event::Created,
        &plan,
        who(&caller),
        caller.client.clone(),
        None,
    )
    .await?;
    state
        .emitter
        .outbox()
        .commit(tx, vec![pending])
        .await
        .map_err(|e| ApiError::internal(&e))?;
    let links = LinkBuilder::new(&slug);
    Ok(no_store(created(json!({ "data": resource(&plan, &links) }))))
}

/// Whose plans `caller` reads (R10): `None` for every plan of the tenant. Below the root only the
/// caller's own (kn-dev spec p9/06 R33: `VIEW_SETUP`'s branch is the root's).
pub(crate) fn readable_requester(caller: &Caller) -> Option<Uuid> {
    let delegated = caller.principal.via().is_some();
    let root = caller.binding.is_root(caller.tenant.id.as_uuid());
    if root && !delegated && caller.principal.has_write(VIEW_SETUP) {
        None
    } else {
        Some(caller.principal.user_id)
    }
}

/// The assignment whose plans `caller` reads (kn-dev spec p9/06 R33): below the root, only plans
/// drafted at the caller's own assignment; `None` at the root.
pub(crate) fn readable_assignment(caller: &Caller) -> Option<Uuid> {
    (!caller.binding.is_root(caller.tenant.id.as_uuid())).then_some(caller.binding.assignment)
}

/// Whether `caller` reads `plan` (R10, kn-dev spec p9/06 R33).
pub(crate) fn readable(caller: &Caller, plan: &Plan) -> bool {
    readable_requester(caller).is_none_or(|user| user == plan.requested_by)
        && readable_assignment(caller).is_none_or(|assignment| plan.org_assignment == Some(assignment))
}

fn state_filter(query: &QueryParams) -> Result<Option<String>, ApiError> {
    let mut state = None;
    for (name, value) in query.filters() {
        let refused = |detail: &str| {
            ApiError::from(
                kn_jsonapi::ErrorObject::new(StatusCode::BAD_REQUEST, kn_jsonapi::INVALID_QUERY, detail)
                    .with_source(kn_jsonapi::Source::Parameter(format!("filter{name}"))),
            )
        };
        match name {
            "[state]" | "[state][eq]" if STATES.contains(&value) => state = Some(value.to_owned()),
            "[state]" | "[state][eq]" => return Err(refused("filter[state] is one of the plan states")),
            _ => return Err(refused("Only filter[state] is supported")),
        }
    }
    Ok(state)
}

/// `GET /{slug}/api/operation-plans` (R10): newest first.
pub(crate) async fn list(
    State(state): State<OperationPlans>,
    head: RequestHead,
    query: QueryParams,
    Path(slug): Path<String>,
) -> Result<Response, ApiError> {
    let caller = state.auth.signed_in(&head).await?;
    let filter = state_filter(&query)?;
    let view = state
        .settings
        .tenant(caller.tenant.id)
        .await
        .unwrap_or_else(|_| state.settings.platform());
    let max = view.u64_or(core_authz::api::PAGE_SIZE_MAX, 200).max(1);
    let default = view.u64_or(core_authz::api::PAGE_SIZE_DEFAULT, 20);
    let page = core_authz::api::page(&query, default, max);
    let offset = (page.number - 1).saturating_mul(page.size);
    let mut tx = state
        .db
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("kn-core:operation_plans/api"),
        )
        .await?;
    let (plans, total) = store::page(
        &mut tx,
        Listing {
            requester: readable_requester(&caller),
            assignment: readable_assignment(&caller),
            state: filter.as_deref(),
            limit: i64::try_from(page.size).unwrap_or(i64::MAX),
            offset: i64::try_from(offset).unwrap_or(i64::MAX),
        },
    )
    .await?;
    tx.commit().await?;
    let total = u64::try_from(total).unwrap_or(0);
    let pages = total.div_ceil(page.size);
    let builder = LinkBuilder::new(&slug);
    let path = builder.path(&[OPERATION_PLANS]);
    let links = LinkBuilder::page_links(&path, query.pairs(), page.number, page.size, pages);
    let data: Vec<Value> = plans.iter().map(|plan| resource(plan, &builder)).collect();
    Ok(no_store(document(
        StatusCode::OK,
        json!({
            "data": data,
            "meta": { "page": page_meta(page.number, page.size, total, pages, page.requested) },
            "links": links,
        }),
    )))
}

fn plan_not_found() -> ApiError {
    ApiError::not_found("No such operation plan")
}

/// `GET /{slug}/api/operation-plans/{id}` (R10): another's (outside the list's visibility) or an
/// unknown id is `404`.
pub(crate) async fn get(
    State(state): State<OperationPlans>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let caller = state.auth.signed_in(&head).await?;
    let id = Uuid::parse_str(&id).map_err(|_| plan_not_found())?;
    let mut tx = state
        .db
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("kn-core:operation_plans/api"),
        )
        .await?;
    let plan = store::get(&mut tx, id, false).await?;
    tx.commit().await?;
    let plan = plan.filter(|plan| readable(&caller, plan)).ok_or_else(plan_not_found)?;
    Ok(no_store(document(
        StatusCode::OK,
        json!({ "data": resource(&plan, &LinkBuilder::new(&slug)) }),
    )))
}

/// The update document's shape (`operation-plan.v1#/$defs/update`): `{state: "withdrawn"}` only.
pub(crate) fn parse_withdraw(bytes: &[u8], id: &str) -> Result<(), ApiError> {
    let body: Value =
        serde_json::from_slice(bytes).map_err(|_| ApiError::invalid("The body is not a JSON:API document"))?;
    let data = resource_object_value(body, Target::Update(OPERATION_PLANS, id))?;
    if let Some(name) = data
        .keys()
        .find(|name| !matches!(name.as_str(), "type" | "id" | "attributes"))
    {
        return Err(invalid_at(
            "A plan update takes attributes only",
            &format!("/data/{name}"),
        ));
    }
    let attributes = data
        .get("attributes")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid_at("The attributes are an object", "/data/attributes"))?;
    if let Some(name) = attributes.keys().find(|name| name.as_str() != "state") {
        return Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            core_metadata::pipeline::UNKNOWN_ATTRIBUTE,
            "A plan update takes only state",
            &format!("/data/attributes/{name}"),
        ));
    }
    match attributes.get("state").and_then(Value::as_str) {
        Some("withdrawn") => Ok(()),
        _ => Err(invalid_at(
            "A plan's requester only withdraws it: state is withdrawn",
            "/data/attributes/state",
        )),
    }
}

/// `PATCH /{slug}/api/operation-plans/{id}` (R10): the requester withdraws a `pending` plan, by any
/// `amr`.
pub(crate) async fn withdraw(
    State(state): State<OperationPlans>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = state.auth.signed_in(&head).await?;
    parse_withdraw(&bytes, &id)?;
    let id = Uuid::parse_str(&id).map_err(|_| plan_not_found())?;
    let user = caller.principal.user_id;
    let audit = state.audit()?;
    let mut tx = state
        .db
        .begin_tenant(
            &caller.tenant.scope(),
            kn_db::NodeBinding::root("kn-core:operation_plans/api"),
        )
        .await?;
    let current = store::get(&mut tx, id, true)
        .await?
        .filter(|plan| plan.requested_by == user)
        .ok_or_else(plan_not_found)?;
    let Some(plan) = store::withdraw(&mut tx, id, user).await? else {
        return Err(
            ApiError::new(StatusCode::CONFLICT, "CONFLICT", "Only a pending plan is withdrawn")
                .with_meta(meta(&[("state", json!(current.state))])),
        );
    };
    let pending = record(
        audit,
        &mut tx,
        Event::Withdrawn,
        &plan,
        who(&caller),
        caller.client.clone(),
        None,
    )
    .await?;
    state
        .emitter
        .outbox()
        .commit(tx, vec![pending])
        .await
        .map_err(|e| ApiError::internal(&e))?;
    Ok(no_store(document(
        StatusCode::OK,
        json!({ "data": resource(&plan, &LinkBuilder::new(&slug)) }),
    )))
}
