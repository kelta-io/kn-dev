//! Direct module action calls (kn-dev spec p5/16 C3–C7). **Security path** (CODEOWNERS; kn-dev
//! CLAUDE.md rule 10): module-host code.
//!
//! A module may mark an action `direct` (C1): a user who holds the action's permission (always the
//! module's own) may then call it outside any flow. `GET /{slug}/api/module-actions` lists the
//! direct actions the request may call (C3), and `POST /{slug}/api/module-action-calls` calls one
//! (C4, C5): every check runs before the call, in C4's order, so a refused call never reaches the
//! module. The call is signed as a flow's action call is (spec p4/04 C4): the module acts as its
//! install's principal, never as the caller, and the assertion's `caller` names the user, with
//! `via` on a delegated request.
//!
//! **One decision.** Whether a request may call an action is
//! [`core_authz::delegated::may_call_direct`], asked through [`core_authz::AuthzState::may_call_direct`]:
//! both routes ask only it, so the list and the call never disagree. An action the request may not
//! call is absent from the list and `404` by id and on a call, as an unknown one is.
//!
//! **Bodies are the caller's and the module's data.** `parameters`, `output` and `error.cause` are
//! never logged, put in a span, a metric or the audit row, or echoed in an error detail: a refusal
//! or a failure logs the action key, the reason and the status only.
//!
//! Nothing is cached: the installs, their versions and the `flow-tools` rows are read per request
//! (rule 3 without a registry).

use std::ops::RangeInclusive;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_authz::error::{ApiError, document, enveloped, meta};
use core_authz::{Caller as RequestCaller, package_apply};
use core_flow_runs::tools::ModuleEntry;
use core_metadata::Actor;
use core_settings::api::RequestHead;
use http::Method;
use kn_db::TenantTx;
use kn_egress::EgressError;
use kn_jose::call::{Caller, CallerVia, VIA_MODULE};
use kn_jsonapi::{LinkBuilder, Policy, QueryParams, page_meta};
use kn_service::assertion::Amr;
use kn_service::{RequestId, Routes};
use kn_settings::View;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::actions::{self, DirectFailure, DirectOutcome};
use crate::admission::{self, InstallCall, Refusal};
use crate::api::ModulesState;
use crate::call::{self, Body, CallError, CallKind, ModuleRequest};
use crate::contributors::actions::{self as declared, Action};
use crate::health::{self, Breaker, Monitor, Subject};
use crate::installs::store::{self, Budget, Install};
use crate::status::Status;

/// The resource type of a direct action (C3).
pub const MODULE_ACTIONS: &str = "module-actions";
/// The resource type of a direct call (C4, C5).
pub const MODULE_ACTION_CALLS: &str = "module-action-calls";

/// The list route (C3).
pub const LIST_PATH: &str = "/{slug}/api/module-actions";
/// One direct action (C3).
pub const ITEM_PATH: &str = "/{slug}/api/module-actions/{id}";
/// The call route (C4).
pub const CALL_PATH: &str = "/{slug}/api/module-action-calls";

/// `modules.actions.max-direct-calls-per-minute` (C7): one caller's direct calls of one install
/// per minute.
pub const MAX_CALLS_PER_MINUTE: &str = "modules.actions.max-direct-calls-per-minute";
/// `modules.actions.max-direct-calls-per-minute-per-install` (C7): all callers' direct calls of
/// one install per minute.
pub const MAX_CALLS_PER_MINUTE_PER_INSTALL: &str = "modules.actions.max-direct-calls-per-minute-per-install";

/// The UUIDv5 namespace of a call id made from an idempotency key (C4; kn-protocol
/// `schemas/modules/action-call.v1`'s `x-kn-call-id-namespace`).
pub const CALL_ID_NAMESPACE: Uuid = Uuid::from_u128(0xa72e_0767_7d34_40e1_86df_b41e_711c_a2c1);

/// The metric's `caller` label (C5).
pub const DIRECT: &str = "direct";

/// The audit event of a call that reached the module (C5).
pub const CALLED: &str = "module-action.called";

/// `409 MODULE_NOT_ACTIVE`.
pub const NOT_ACTIVE: &str = "MODULE_NOT_ACTIVE";
/// `503 MODULE_UNAVAILABLE`.
pub const UNAVAILABLE: &str = "MODULE_UNAVAILABLE";
/// `504 MODULE_TIMEOUT`.
pub const TIMEOUT: &str = "MODULE_TIMEOUT";
/// `502 MODULE_RESPONSE_INVALID`.
pub const RESPONSE_INVALID: &str = "MODULE_RESPONSE_INVALID";

/// The caller's `timeoutMs` range (C4), and an action's deadline's (spec p4/04 R4).
const TIMEOUT_MS: RangeInclusive<u64> = 100..=120_000;

/// How long past the call's deadline the outer timer waits for the client's own (rule 8).
const GRACE: Duration = Duration::from_secs(1);

/// The list's page size (C3): 100 by default, at most 200.
const PAGE_DEFAULT: u64 = 100;
const PAGE_MAX: u64 = 200;

const LIST: Policy = Policy::new().filter().page();
const NONE: Policy = Policy::NONE;

const BACKTRACK: usize = core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;

/// C7: one caller's direct calls of one install per minute (1–6000, default 60).
pub fn max_calls_per_minute(platform: &View) -> u64 {
    platform.u64_or(MAX_CALLS_PER_MINUTE, 60).clamp(1, 6000)
}

/// C7: all callers' direct calls of one install per minute (1–60000, default 600).
pub fn max_calls_per_minute_per_install(platform: &View) -> u64 {
    platform.u64_or(MAX_CALLS_PER_MINUTE_PER_INSTALL, 600).clamp(1, 60_000)
}

/// C4: the call's id. With `key`, the UUIDv5 in [`CALL_ID_NAMESPACE`] of the install, the caller,
/// the action's tool key and the key, each followed by a newline, so a retried call reaches the
/// module with the same `Idempotency-Key` and two callers' (or two actions') equal keys never
/// meet; without one, a new UUIDv7.
pub fn call_id(install: Uuid, caller: Uuid, action: &str, key: Option<&str>) -> Uuid {
    match key {
        Some(key) => Uuid::new_v5(
            &CALL_ID_NAMESPACE,
            format!("{install}\n{caller}\n{action}\n{key}\n").as_bytes(),
        ),
        None => Uuid::now_v7(),
    }
}

/// C2: the assertion's `caller` on a direct call: the user, with `via` the acting install's
/// principal on a delegated request (spec p5/01 C18's shape). No `source`: no run acts here.
pub fn caller_claim(user_id: Uuid, user_type: &str, via: Option<Uuid>) -> Caller {
    Caller {
        sub: user_id.to_string(),
        user_type: user_type.to_owned(),
        source: None,
        via: via.map(|principal| CallerVia {
            kind: VIA_MODULE.to_owned(),
            user_id: principal.to_string(),
        }),
        nid: None,
        aid: None,
    }
}

/// An idempotency key (C4): `^[A-Za-z0-9_.:-]{1,200}$`.
pub fn is_key(key: &str) -> bool {
    crate::ports::is_key(key)
}

// ---------------------------------------------------------------------------------------------
// The body (C4 (3)).

/// One call as its caller asked for it, once the body passed C4 (3).
#[derive(Clone, Debug, PartialEq)]
pub struct DirectRequest {
    /// `action`, the tool key.
    pub action: String,
    /// `parameters`, an object.
    pub parameters: Value,
    /// `idempotencyKey`.
    pub idempotency_key: Option<String>,
    /// `timeoutMs`.
    pub timeout_ms: Option<u64>,
    /// The `record` relationship: `(type, id)`.
    pub record: Option<(String, String)>,
}

fn invalid(detail: &str, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail, pointer)
}

fn constraint(code: &str, detail: &str, pointer: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, code, detail, pointer)
}

fn token(member: &str) -> String {
    member.replace('~', "~0").replace('/', "~1")
}

fn object<'a>(value: &'a Value, pointer: &str, detail: &str) -> Result<&'a Map<String, Value>, ApiError> {
    value.as_object().ok_or_else(|| invalid(detail, pointer))
}

fn only(members: &Map<String, Value>, allowed: &[&str], pointer: &str, detail: &str) -> Result<(), ApiError> {
    match members.keys().find(|member| !allowed.contains(&member.as_str())) {
        Some(member) => Err(invalid(detail, &format!("{pointer}/{}", token(member)))),
        None => Ok(()),
    }
}

/// The `action` a body names, read leniently for C4 (2)'s rate before the body is checked.
pub fn named_action(bytes: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    value
        .pointer("/data/attributes/action")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// C4 (3): the body, a JSON:API document of one `module-action-calls` resource. A missing,
/// ill-typed or unknown member is `400` at its pointer; `parameters` over `max_bytes` is `400
/// maxBytes`.
///
/// # Errors
/// The first problem.
pub fn parse(bytes: &[u8], max_bytes: usize) -> Result<DirectRequest, ApiError> {
    let not_a_document = || invalid("The body is not a JSON:API document", "");
    let top: Value = serde_json::from_slice(bytes).map_err(|_| not_a_document())?;
    let top = top.as_object().ok_or_else(not_a_document)?;
    only(top, &["data"], "", "A module action call takes data only")?;
    let data = top
        .get("data")
        .ok_or_else(|| invalid("A document needs data", "/data"))?;
    let data = object(data, "/data", "data is a resource object")?;
    if data.get("type").and_then(Value::as_str) != Some(MODULE_ACTION_CALLS) {
        return Err(invalid(
            &format!("The type must be {MODULE_ACTION_CALLS}"),
            "/data/type",
        ));
    }
    only(
        data,
        &["type", "attributes", "relationships"],
        "/data",
        "A module action call takes a type, attributes and relationships only",
    )?;
    let attributes = data
        .get("attributes")
        .ok_or_else(|| invalid("A module action call needs attributes", "/data/attributes"))?;
    let attributes = object(attributes, "/data/attributes", "attributes is an object")?;
    let mut request = checked(attributes, max_bytes)?;
    if let Some(relationships) = data.get("relationships") {
        request.record = record(relationships)?;
    }
    Ok(request)
}

fn checked(members: &Map<String, Value>, max_bytes: usize) -> Result<DirectRequest, ApiError> {
    const AT: &str = "/data/attributes";
    only(
        members,
        &["action", "parameters", "idempotencyKey", "timeoutMs"],
        AT,
        "A module action call takes action, parameters, idempotencyKey and timeoutMs only",
    )?;
    let at = |member: &str| format!("{AT}/{member}");
    let action = members
        .get("action")
        .and_then(Value::as_str)
        .filter(|action| (1..=200).contains(&action.len()))
        .ok_or_else(|| invalid("action is a module action's key", &at("action")))?
        .to_owned();
    let parameters = members
        .get("parameters")
        .filter(|value| value.is_object())
        .ok_or_else(|| invalid("parameters is an object", &at("parameters")))?;
    let size = serde_json::to_vec(parameters).map_or(usize::MAX, |bytes| bytes.len());
    if size > max_bytes {
        return Err(
            constraint("maxBytes", "The parameters are too large", &at("parameters"))
                .with_meta(meta(&[("maxBytes", json!(max_bytes))])),
        );
    }
    let idempotency_key = match members.get("idempotencyKey") {
        None => None,
        Some(value) => {
            let key = value
                .as_str()
                .ok_or_else(|| invalid("idempotencyKey is a string", &at("idempotencyKey")))?;
            if !is_key(key) {
                return Err(constraint(
                    "pattern",
                    "idempotencyKey is 1 to 200 of A-Z, a-z, 0-9, _ . : -",
                    &at("idempotencyKey"),
                ));
            }
            Some(key.to_owned())
        }
    };
    let timeout_ms = match members.get("timeoutMs") {
        None => None,
        Some(value) => {
            let ms = value
                .as_u64()
                .ok_or_else(|| invalid("timeoutMs is an integer", &at("timeoutMs")))?;
            if ms < *TIMEOUT_MS.start() {
                return Err(constraint("minValue", "timeoutMs is at least 100", &at("timeoutMs")));
            }
            if ms > *TIMEOUT_MS.end() {
                return Err(constraint("maxValue", "timeoutMs is at most 120000", &at("timeoutMs")));
            }
            Some(ms)
        }
    };
    Ok(DirectRequest {
        action,
        parameters: parameters.clone(),
        idempotency_key,
        timeout_ms,
        record: None,
    })
}

fn record(relationships: &Value) -> Result<Option<(String, String)>, ApiError> {
    const AT: &str = "/data/relationships";
    let relationships = object(relationships, AT, "relationships is an object")?;
    only(
        relationships,
        &["record"],
        AT,
        "A module action call relates a record only",
    )?;
    let Some(record) = relationships.get("record") else {
        return Ok(None);
    };
    let pointer = "/data/relationships/record";
    let record = object(record, pointer, "record is a relationship object")?;
    only(record, &["data"], pointer, "record takes data only")?;
    let data = record
        .get("data")
        .ok_or_else(|| invalid("record needs data", &format!("{pointer}/data")))?;
    let data = object(
        data,
        &format!("{pointer}/data"),
        "record's data is a resource identifier",
    )?;
    only(
        data,
        &["type", "id"],
        &format!("{pointer}/data"),
        "A resource identifier takes a type and an id only",
    )?;
    let member = |name: &str| {
        data.get(name)
            .and_then(Value::as_str)
            .filter(|value| (1..=100).contains(&value.len()))
            .map(str::to_owned)
            .ok_or_else(|| invalid(&format!("{name} is a string"), &format!("{pointer}/data/{name}")))
    };
    Ok(Some((member("type")?, member("id")?)))
}

// ---------------------------------------------------------------------------------------------
// The direct actions a request may call (C3, C4 (4)).

/// One direct action's `flow-tools` row.
#[derive(Clone, Debug, PartialEq, sqlx::FromRow)]
pub struct Row {
    /// The tool key.
    pub key: String,
    /// `displayName`.
    pub display_name: String,
    /// `description`.
    pub description: Option<String>,
    /// `inputSchema`.
    pub input_schema: Option<Value>,
    /// `outputSchema`.
    pub output_schema: Option<Value>,
    /// `errors`: the error names the action may answer.
    pub errors: Option<Value>,
    /// `idempotent`.
    pub idempotent: bool,
    /// `owner`, `module:<moduleId>`.
    pub owner: Option<String>,
}

impl Row {
    fn error_names(&self) -> Vec<String> {
        self.errors
            .as_ref()
            .and_then(Value::as_array)
            .map(|names| names.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default()
    }

    fn owned_by(&self, module_id: &str) -> bool {
        self.owner.as_deref() == Some(format!("module:{module_id}").as_str())
    }
}

const ROWS: &str = "SELECT key, display_name, description, input_schema, output_schema, errors, idempotent, owner \
     FROM flow_tool WHERE tenant_id = $1 AND kind = 'module' AND key = ANY($2) ORDER BY key";

async fn rows(tx: &mut TenantTx<'_>, keys: &[String]) -> Result<Vec<Row>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    sqlx::query_as(ROWS).bind(tenant).bind(keys).fetch_all(tx.conn()).await
}

/// A direct action the request may call.
#[derive(Clone, Debug)]
pub struct Callable {
    /// The install's module id.
    pub module_id: String,
    /// The action, from the installed version's manifest.
    pub action: Action,
    /// Its `flow-tools` row.
    pub row: Row,
}

impl Callable {
    fn timeout_ms(&self) -> u64 {
        self.action.timeout_ms.clamp(*TIMEOUT_MS.start(), *TIMEOUT_MS.end())
    }

    fn resource(&self, links: &LinkBuilder) -> Value {
        json!({
            "type": MODULE_ACTIONS,
            "id": self.row.key,
            "attributes": {
                "module": self.module_id,
                "key": self.action.key,
                "displayName": self.row.display_name,
                "description": self.row.description,
                "inputSchema": self.row.input_schema.clone().filter(Value::is_object).unwrap_or_else(|| json!({})),
                "outputSchema": self.row.output_schema.clone().filter(Value::is_object).unwrap_or_else(|| json!({})),
                "idempotent": self.row.idempotent,
                "timeoutMs": self.timeout_ms(),
                "permission": self.action.permission,
            },
            "links": { "self": links.path(&[MODULE_ACTIONS, &self.row.key]) },
        })
    }
}

/// The direct actions of `manifest` with a permission, by tool key.
fn direct_of(module_id: &str, manifest: &Value) -> Vec<(String, Action)> {
    declared::declared(manifest)
        .into_iter()
        .filter(|action| action.direct && action.permission.is_some() && action.max_duration_seconds.is_none())
        .map(|action| (action.tool_key(module_id), action))
        .collect()
}

/// The tool keys of `manifest`'s direct actions, the ones a call may name (C1, C4): what the
/// install row records (`tenant_module.direct_actions`) and a package apply carries, so a view's
/// `module` invoke is admitted by the same rule as the call (kn-dev spec p6/06 C15).
pub fn tool_keys(module_id: &str, manifest: &Value) -> std::collections::BTreeSet<String> {
    direct_of(module_id, manifest).into_iter().map(|(key, _)| key).collect()
}

/// C6: whether the request may call an action that needs `permission`; a converging bundle
/// refuses.
fn may_call(state: &ModulesState, caller: &RequestCaller, permission: &str) -> bool {
    state
        .authz
        .may_call_direct(caller.tenant.id, &caller.principal, permission)
        .unwrap_or(false)
}

/// C3: the direct actions of the tenant's `active` installs the request may call, ordered by key,
/// read in `tx`. `module` narrows to one module.
///
/// # Errors
/// A read's.
pub async fn callable(
    state: &ModulesState,
    tx: &mut TenantTx<'_>,
    caller: &RequestCaller,
    module: Option<&str>,
) -> Result<Vec<Callable>, ApiError> {
    let mut found: Vec<(String, String, Action)> = Vec::new();
    for install in store::all(tx).await? {
        if install.status != Status::Active.as_str() || module.is_some_and(|m| m != install.module_id) {
            continue;
        }
        let Some(version) = crate::api::visible(state, tx, install.version_id(), true).await? else {
            continue;
        };
        let manifest = version.manifest.as_ref().unwrap_or(&Value::Null);
        for (key, action) in direct_of(&install.module_id, manifest) {
            let permission = action.permission.as_deref().unwrap_or_default();
            if may_call(state, caller, permission) {
                found.push((key, install.module_id.clone(), action));
            }
        }
    }
    let keys: Vec<String> = found.iter().map(|(key, ..)| key.clone()).collect();
    let rows = rows(tx, &keys).await?;
    let mut listed: Vec<Callable> = found
        .into_iter()
        .filter_map(|(key, module_id, action)| {
            let row = rows
                .iter()
                .find(|row| row.key == key && row.owned_by(&module_id))?
                .clone();
            Some(Callable { module_id, action, row })
        })
        .collect();
    listed.sort_by(|a, b| a.row.key.cmp(&b.row.key));
    Ok(listed)
}

// ---------------------------------------------------------------------------------------------
// The routes.

/// Adds C3's and C4's routes.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ModulesState: FromRef<S>,
{
    routes
        .get_api(LIST_PATH, &LIST, enveloped(list_route))
        .get_api(ITEM_PATH, &NONE, enveloped(get_route))
        .post_api(CALL_PATH, &NONE, enveloped(call_route))
}

/// C4 (1): the caller is a user (`oidc`, `pat` or `delegated`); a service principal or a
/// connected app is `403 FORBIDDEN`.
fn user(caller: &RequestCaller) -> Result<(), ApiError> {
    if matches!(caller.amr, Some(Amr::Service | Amr::App))
        || caller.principal.user_type == core_identity_data::users::SERVICE
    {
        return Err(ApiError::forbidden("Only a user calls a module action directly"));
    }
    Ok(())
}

fn not_found(pointer: Option<&str>) -> ApiError {
    let detail = "No module action with this key";
    match pointer {
        Some(pointer) => ApiError::at(StatusCode::NOT_FOUND, "NOT_FOUND", detail, pointer),
        None => ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", detail),
    }
}

/// `GET /{slug}/api/module-actions` (C3).
async fn list_route(
    State(state): State<ModulesState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let caller = package_apply::signed_in(&state.authz, &head).await?;
    user(&caller)?;
    let mut module = None;
    for (name, value) in query.filters() {
        match name {
            "[module]" | "[module][eq]" => module = Some(value.to_owned()),
            _ => {
                return Err(crate::api::invalid_query(
                    &format!("filter{name}"),
                    "Only filter[module] is supported".to_owned(),
                ));
            }
        }
    }
    let mut tx = state
        .db()
        .begin_tenant_read(&caller.tenant.scope(), kn_db::NodeBinding::root("core-modules:direct"))
        .await?;
    let listed = callable(&state, &mut tx, &caller, module.as_deref()).await?;
    tx.commit().await?;
    let page = core_authz::api::page(&query, PAGE_DEFAULT, PAGE_MAX);
    let total = listed.len() as u64;
    let pages = total.div_ceil(page.size.max(1));
    let offset = usize::try_from(page.number.saturating_sub(1).saturating_mul(page.size)).unwrap_or(usize::MAX);
    let size = usize::try_from(page.size).unwrap_or(usize::MAX);
    let links = LinkBuilder::new(&slug);
    let data: Vec<Value> = listed
        .iter()
        .skip(offset)
        .take(size)
        .map(|callable| callable.resource(&links))
        .collect();
    let path = links.path(&[MODULE_ACTIONS]);
    Ok(document(
        StatusCode::OK,
        json!({
            "data": data,
            "meta": { "page": page_meta(page.number, page.size, total, pages, page.requested) },
            "links": LinkBuilder::page_links(&path, query.pairs(), page.number, page.size, pages),
        }),
    ))
}

/// `GET /{slug}/api/module-actions/{id}` (C3): `404` for an action the request may not call.
async fn get_route(
    State(state): State<ModulesState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let caller = package_apply::signed_in(&state.authz, &head).await?;
    user(&caller)?;
    let Some((module_id, _)) = declared::split_key(&id) else {
        return Err(not_found(None));
    };
    let mut tx = state
        .db()
        .begin_tenant_read(&caller.tenant.scope(), kn_db::NodeBinding::root("core-modules:direct"))
        .await?;
    let listed = callable(&state, &mut tx, &caller, Some(module_id)).await?;
    tx.commit().await?;
    let found = listed
        .into_iter()
        .find(|callable| callable.row.key == id)
        .ok_or_else(|| not_found(None))?;
    let links = LinkBuilder::new(&slug);
    Ok(document(StatusCode::OK, json!({ "data": found.resource(&links) })))
}

/// A refusal before the call: counted as `refused` and logged without the body.
fn refused(action: Option<&str>, reason: &'static str, error: ApiError) -> ApiError {
    crate::metrics::action_call(DIRECT, "refused");
    let status = error.status().as_u16();
    if status >= 500 {
        tracing::warn!(action, reason, status, "a direct module action call failed");
    } else {
        tracing::info!(action, reason, status, "a direct module action call was refused");
    }
    error
}

fn rate_limited(left: u32) -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "RATE_LIMIT_EXCEEDED",
        "The direct module action call rate is spent",
    )
    .with_retry_after(left)
}

/// C4 (2): one call of the caller's and of the install's budgets, when the body names an install
/// of this tenant. A spent rate keeps its count; the install's budget is taken only once the
/// caller's passed, so one caller cannot spend it alone.
async fn take_rate(state: &ModulesState, caller: &RequestCaller, bytes: &[u8]) -> Result<(), ApiError> {
    let Some(action) = named_action(bytes) else {
        return Ok(());
    };
    let Some((module_id, _)) = declared::split_key(&action) else {
        return Ok(());
    };
    let platform = state.settings().platform();
    let mut tx = state
        .db()
        .begin_tenant(&caller.tenant.scope(), kn_db::NodeBinding::root("core-modules:direct"))
        .await?;
    let Some(install) = store::by_module(&mut tx, module_id, false).await? else {
        tx.commit().await?;
        return Ok(());
    };
    let spent = match store::take_caller_budget(
        &mut tx,
        install.id,
        caller.principal.user_id,
        max_calls_per_minute(&platform),
    )
    .await?
    {
        Err(left) => Some(left),
        Ok(()) => store::take_budget(
            &mut tx,
            install.id,
            Budget::DirectCall,
            max_calls_per_minute_per_install(&platform),
        )
        .await?
        .err(),
    };
    tx.commit().await?;
    match spent {
        Some(left) => Err(refused(Some(&action), "rate-limited", rate_limited(left))),
        None => Ok(()),
    }
}

/// C4 (4), (5): the install and the action, when the request may call it.
async fn find(state: &ModulesState, caller: &RequestCaller, key: &str) -> Result<(InstallCall, Action, Row), ApiError> {
    let unknown = || not_found(Some("/data/attributes/action"));
    let (module_id, action_key) = declared::split_key(key).ok_or_else(unknown)?;
    let mut tx = state
        .db()
        .begin_tenant_read(&caller.tenant.scope(), kn_db::NodeBinding::root("core-modules:direct"))
        .await?;
    let loaded = admission::load(state, &mut tx, module_id)
        .await
        .map_err(|e| crate::api::internal(&e))?;
    let Some(loaded) = loaded else {
        tx.commit().await?;
        return Err(unknown());
    };
    let action = declared::find(loaded.manifest(), action_key)
        .filter(|action| action.direct && action.max_duration_seconds.is_none())
        .filter(|action| action.permission.as_deref().is_some_and(|p| may_call(state, caller, p)));
    let Some(action) = action else {
        tx.commit().await?;
        return Err(unknown());
    };
    let row = rows(&mut tx, &[key.to_owned()])
        .await?
        .into_iter()
        .find(|row| row.owned_by(module_id));
    tx.commit().await?;
    let row = row.ok_or_else(unknown)?;
    Ok((loaded, action, row))
}

/// Why [`readable`] stops a call.
enum Unreadable {
    /// The read could not be made: its answer is the call's.
    Answer(Box<Response>),
    /// The caller may not read the record.
    Refused(Box<ApiError>),
}

/// C4 (7): the caller may read the named record (its read gate), else `404` at
/// `/data/relationships/record`. A read that could not be made passes its answer on.
async fn readable(
    state: &ModulesState,
    request_id: &RequestId,
    head: &RequestHead,
    (collection, id): (&str, &str),
) -> Result<(), Unreadable> {
    let mut read = head.clone();
    for precondition in [
        header::IF_MATCH,
        header::IF_NONE_MATCH,
        header::IF_MODIFIED_SINCE,
        header::IF_UNMODIFIED_SINCE,
    ] {
        read.headers.remove(precondition);
    }
    // The method and URI stay the call's: the edge's `Kn-Assertion` signs them, and the record
    // entry reads by its arguments (as `kn_core::flow_runs::launch_record`).
    let answer = core_api::records::get_with(
        State(state.records.clone()),
        request_id.clone(),
        read,
        collection,
        id.to_owned(),
        &[],
    )
    .await;
    match answer.status() {
        StatusCode::OK => Ok(()),
        status if status.is_client_error() => Err(Unreadable::Refused(Box::new(refused(
            None,
            "record",
            ApiError::at(
                StatusCode::NOT_FOUND,
                "NOT_FOUND",
                "No readable record with this type and id",
                "/data/relationships/record",
            ),
        )))),
        _ => Err(Unreadable::Answer(Box::new(answer))),
    }
}

fn unavailable(reason: &'static str, retry_after: u32) -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        UNAVAILABLE,
        "The module could not be called",
    )
    .with_meta(meta(&[("reason", json!(reason))]))
    .with_retry_after(retry_after)
}

fn retry_after(retry_at: Option<jiff::Timestamp>) -> u32 {
    retry_at.map_or(1, |at| {
        let seconds = at.duration_since(jiff::Timestamp::now()).as_secs();
        u32::try_from(seconds.clamp(1, 86_400)).unwrap_or(1)
    })
}

/// C5: a failure as its HTTP answer.
fn failure(failure: DirectFailure) -> ApiError {
    match failure {
        DirectFailure::Timeout => ApiError::new(
            StatusCode::GATEWAY_TIMEOUT,
            TIMEOUT,
            "The module did not answer in time",
        ),
        DirectFailure::Unavailable(reason) => unavailable(reason, 1),
        DirectFailure::Invalid { status, reason } => {
            let mut pairs = Vec::new();
            if let Some(status) = status {
                pairs.push(("status", json!(status)));
            }
            if let Some(reason) = reason {
                pairs.push(("reason", json!(reason)));
            }
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                RESPONSE_INVALID,
                "The module answered outside the protocol",
            )
            .with_meta(meta(&pairs))
        }
    }
}

/// `POST /{slug}/api/module-action-calls` (C4, C5): the checks in order, before any call.
async fn call_route(
    State(state): State<ModulesState>,
    request_id: RequestId,
    head: RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = package_apply::signed_in(&state.authz, &head).await?;

    // (1) A user.
    user(&caller).map_err(|error| refused(None, "forbidden", error))?;

    // (2) The rate, first, so probes cost budget.
    take_rate(&state, &caller, &bytes).await?;

    // (3) The body.
    let platform = state.settings().platform();
    let max_bytes = actions::max_response_bytes(&platform);
    let request = parse(&bytes, max_bytes).map_err(|error| refused(None, "invalid", error))?;
    let key = request.action.as_str();

    // (4) A direct action the request may call; (5) its install is active.
    let (loaded, action, row) = find(&state, &caller, key)
        .await
        .map_err(|error| refused(Some(key), "not-found", error))?;
    if loaded.install.status != Status::Active.as_str() {
        let error = ApiError::new(StatusCode::CONFLICT, NOT_ACTIVE, "The module install is not active");
        return Err(refused(Some(key), "not-active", error));
    }

    // (6) The parameters, against the row's inputSchema.
    if let Some(schema) = row.input_schema.as_ref().filter(|schema| !schema.is_null())
        && let Some(violation) = core_catalogs::json_schema::validate(schema, &request.parameters, BACKTRACK)
            .into_iter()
            .next()
    {
        let error = constraint(
            violation.code,
            "The parameters do not match the action's inputSchema",
            &format!("/data/attributes/parameters{}", violation.path),
        );
        return Err(refused(Some(key), "parameters", error));
    }

    // (7) The named record, read as the caller.
    if let Some((collection, id)) = request.record.as_ref() {
        match readable(&state, &request_id, &head, (collection, id)).await {
            Ok(()) => {}
            Err(Unreadable::Answer(answer)) => return Ok(*answer),
            Err(Unreadable::Refused(error)) => return Err(*error),
        }
    }

    // (8) Admission.
    if let Err(refusal) = admission::admit(&loaded) {
        let error = match refusal {
            Refusal::NotActive => ApiError::new(StatusCode::CONFLICT, NOT_ACTIVE, "The module install is not active"),
            Refusal::Degraded { retry_at } => unavailable("degraded", retry_after(retry_at)),
            Refusal::NotConsented => unavailable("unreachable", 1),
        };
        return Err(refused(Some(key), "admission", error));
    }

    // The call (C2), outside any transaction.
    let call_id = call_id(
        loaded.install.id,
        caller.principal.user_id,
        key,
        request.idempotency_key.as_deref(),
    );
    let timeout = Duration::from_millis(
        request
            .timeout_ms
            .map_or(action.timeout_ms, |ms| ms.min(action.timeout_ms))
            .clamp(1, *TIMEOUT_MS.end()),
    );
    let started = Instant::now();
    let sent = send(&state, &caller, &loaded, &action, &request, call_id, timeout, &head).await;
    let duration = started.elapsed();
    let sent = match sent {
        Sent::NotSent(error) => return Err(refused(Some(key), "not-sent", error)),
        Sent::Sent(sent) => sent,
    };
    if !loaded.is_native() {
        let monitor = Monitor::new(state.clone());
        if let Err(error) = monitor
            .record(
                &caller.tenant.scope(),
                Subject::of(&loaded.install),
                loaded.had_failures(),
                health::count(&sent),
            )
            .await
        {
            tracing::warn!(install = %loaded.install.id, error = %error, "a direct call's outcome was not recorded");
        }
    }
    let entry = ModuleEntry {
        key: row.key.clone(),
        owner: row.owner.clone(),
        output_schema: row.output_schema.clone().filter(|schema| !schema.is_null()),
        errors: row.error_names(),
        step: String::new(),
        attempt: 1,
        visit_id: call_id,
        timeout_seconds: None,
        max_timeout_seconds: None,
    };
    let answered = actions::direct_answer(&entry, &sent);
    let outcome = match &answered {
        Ok(DirectOutcome::Output(_)) => "output",
        Ok(DirectOutcome::Error { .. }) => "error",
        Err(failure) => failure.outcome(),
    };
    crate::metrics::action_call(DIRECT, outcome);
    let error_name = match &answered {
        Ok(DirectOutcome::Error { name, .. }) => Some(name.clone()),
        _ => None,
    };
    audit(
        &state,
        &caller,
        &request_id,
        &loaded.install,
        key,
        outcome,
        error_name,
        duration,
    )
    .await;
    match answered {
        Ok(answer) => Ok(created(call_id, key, &loaded.install.module_id, &answer, duration)),
        Err(why) => {
            let error = failure(why);
            tracing::info!(
                action = key,
                outcome,
                status = error.status().as_u16(),
                "a direct module action call failed"
            );
            Err(error)
        }
    }
}

enum Sent {
    /// The call went out (or its deadline passed): the module's answer or the client's failure.
    Sent(Result<kn_egress::Response, CallError>),
    /// The call could not be made here: never reached the module.
    NotSent(ApiError),
}

/// C2, C4: signs and sends the call, natively for a native install (spec p5/14 C2).
#[allow(clippy::too_many_arguments)]
async fn send(
    state: &ModulesState,
    caller: &RequestCaller,
    loaded: &InstallCall,
    action: &Action,
    request: &DirectRequest,
    call_id: Uuid,
    timeout: Duration,
    head: &RequestHead,
) -> Sent {
    let Some(calls) = state
        .invocation
        .as_deref()
        .and_then(|invocation| invocation.calls.as_ref())
    else {
        return Sent::NotSent(unavailable("unreachable", 1));
    };
    let platform = state.settings().platform();
    let record = request.record.as_ref().map(|(kind, id)| (kind.as_str(), id.as_str()));
    let body = actions::direct_body(call_id, action, record, &request.parameters, &loaded.settings, timeout);
    let Ok(bytes) = serde_json::to_vec(&body) else {
        return Sent::NotSent(crate::api::internal(&"the call's body could not be written"));
    };
    let key = call_id.to_string();
    let path = format!("/actions/{}", action.key);
    let module_request = ModuleRequest {
        kind: CallKind::Action,
        method: Method::POST,
        path: &path,
        query: None,
        body: Some(Body {
            content_type: "application/json",
            bytes: bytes.into(),
        }),
        idempotency_key: Some(&key),
        caller: Some(caller_claim(
            caller.principal.user_id,
            &caller.principal.user_type,
            caller.principal.via(),
        )),
        traceparent: crate::ports::traceparent(&head.headers),
    };
    let limits = kn_egress::Limits {
        connect: Breaker::read(&platform).connect.min(timeout),
        total: timeout,
        max_body: actions::max_response_bytes(&platform),
    };
    let tenant_id = caller.tenant.id.as_uuid();
    let module_id = loaded.install.module_id.as_str();
    let sending = async {
        if loaded.is_native() {
            let Some(client) = state.native() else {
                return Err(None);
            };
            let Some(address) = client.addresses().get(module_id) else {
                return Err(None);
            };
            let http = client.http(limits.connect).map_err(Some)?;
            let target = call::NativeInstall {
                id: loaded.install.id,
                principal: loaded.install.principal_id,
                tenant_id,
                tenant_slug: &caller.tenant.slug,
                module_id,
                address,
            };
            calls
                .send_native(&target, &http, module_request, limits)
                .await
                .map_err(Some)
        } else {
            let Some(base_url) = loaded.install.base_url.as_deref() else {
                return Err(Some(CallError::Invalid));
            };
            let target = call::Install {
                id: loaded.install.id,
                principal: loaded.install.principal_id,
                tenant_id,
                tenant_slug: &caller.tenant.slug,
                base_url,
            };
            calls.send(&target, module_request, limits).await.map_err(Some)
        }
    };
    match tokio::time::timeout(timeout + GRACE, sending).await {
        Err(_) => Sent::Sent(Err(CallError::Egress(EgressError::Timeout))),
        Ok(Ok(response)) => Sent::Sent(Ok(response)),
        Ok(Err(Some(error))) => Sent::Sent(Err(error)),
        // A native install whose module has no address in this process (spec p4/07 C17).
        Ok(Err(None)) => Sent::NotSent(unavailable("not-deployed", 1)),
    }
}

/// C5: `module-action.called`, in one transaction right after the answer. A failed write is
/// logged: the call's own outcome stands (its effect is the module's to record).
#[allow(clippy::too_many_arguments)]
async fn audit(
    state: &ModulesState,
    caller: &RequestCaller,
    request_id: &RequestId,
    install: &Install,
    key: &str,
    outcome: &str,
    error_name: Option<String>,
    duration: Duration,
) {
    let actor = Actor::User {
        tenant_id: caller.tenant.id,
        user_id: caller.principal.user_id,
        via: caller.principal.via(),
        credential: Default::default(),
    };
    let details = kn_audit::details::ModuleActionCalled {
        tenant_module: install.id,
        outcome: outcome.to_owned(),
        error_name,
        duration_ms: u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
    };
    let written = async {
        let mut tx = state
            .db()
            .begin_tenant(&caller.tenant.scope(), kn_db::NodeBinding::root("core-modules:direct"))
            .await?;
        let receipt = crate::api::tenant_audit(
            state,
            &mut tx,
            (&actor, caller.client.as_ref()),
            request_id,
            CALLED,
            Some(kn_audit::Target::new("module-action", key.to_owned(), None)),
            &details,
        )
        .await?;
        crate::api::commit_tenant(state, tx, vec![receipt]).await
    };
    if let Err(error) = written.await {
        tracing::warn!(
            action = key,
            status = error.status().as_u16(),
            "a direct call's audit event was not written"
        );
    }
}

/// C5's `201`: a `module-action-calls` resource whose `id` is the call id; not stored, so no
/// `Location`, and `Cache-Control: no-store`.
fn created(call_id: Uuid, key: &str, module_id: &str, answer: &DirectOutcome, duration: Duration) -> Response {
    let (outcome, output, error) = match answer {
        DirectOutcome::Output(output) => ("output", output.clone(), Value::Null),
        DirectOutcome::Error { name, cause } => {
            let mut error = Map::new();
            error.insert("name".to_owned(), json!(name));
            if let Some(cause) = cause {
                error.insert("cause".to_owned(), json!(cause));
            }
            ("error", Value::Null, Value::Object(error))
        }
    };
    let body = json!({
        "data": {
            "type": MODULE_ACTION_CALLS,
            "id": call_id,
            "attributes": {
                "action": key,
                "module": module_id,
                "outcome": outcome,
                "output": output,
                "error": error,
                "durationMs": u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
            },
        },
        "jsonapi": { "version": kn_jsonapi::VERSION },
    });
    let mut response = Response::new(axum::body::Body::from(body.to_string()));
    *response.status_mut() = StatusCode::CREATED;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kn_jsonapi::MEDIA_TYPE));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests;
