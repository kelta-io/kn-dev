//! `POST /internal/modules/record-access` (kn-dev spec p6/04 C6): core's record-access check for
//! native platform modules. **Security path** (CODEOWNERS; kn-dev CLAUDE.md rule 10).
//!
//! A native platform module (kn-files) has no principal token, so it cannot ask the record API as
//! its caller. It forwards the exact assertion core signed for the call it is serving, and core
//! answers whether that call's principal may read or update named records of one collection.
//! `KN_INTERNAL_TOKEN` opens the route and names no one: **the caller and the tenant come from the
//! assertion, never the body** (a body `tenant` or `user` member is `400`).
//!
//! Checks, in order: the token (`401`, no body); the body (`400 INVALID_PAYLOAD`: exactly
//! `{assertion, collection, records (1–100), action}`); the assertion, against the `module-call`
//! ring's published keys (`next`, `current`, `previous`) with spec p4/02's checks that apply to a
//! forwarded call: `typ`, `alg`, `kid`, the signature, `iss` (`{platform.public-base-url}/api/modules`),
//! `kpv`, `iat` within the 30 s skew, `exp` not passed (no skew: the answer is only ever about a
//! call core made within the last assertion lifetime), the lifetime at most 60 s, `aud`
//! `kn-native://<module>` with `sub` the module itself, and a tenant (`401 UNAUTHORIZED`); the
//! principal by the `htu` path below the native base (`/routes/…`: `caller.sub` of an `INTERNAL`
//! or `PORTAL` user; `/ports/…`: `caller.sub` of the calling install's `SERVICE` principal, signed
//! in the claim, never the unsigned body's `tenantModule`; `/jobs/…`: no principal, `exists` only;
//! any other path, a `SYSTEM` caller and every other combination is `403 RECORD_ACCESS_REFUSED`;
//! a route call's user must come with `caller.nid` and `caller.aid`, the binding of the request
//! it serves, else `403`: kn-dev spec p9/03 R39, p9/06 R43);
//! the module has a non-withdrawn distribution version whose manifest declares
//! `recordAccess: true` (`401`); the tenant is routable (`401`). M12's replay guard is not run
//! (the module consumed the `jti` when it verified the call, and one call may ask twice), nor
//! `htu` against this request.
//!
//! The decision is `record_tools::principal_record_access` (the `GET` or empty-`PATCH` decision,
//! in one rolled-back `TenantTx` bound to the user's node, so a record outside that user's reach
//! answers `allowed: false`) or, for `exists`, `record_tools::records_exist`. A missing record
//! and an unreadable one both answer `allowed: false`. Answers are plain JSON with
//! `Cache-Control: no-store`; nothing in the body is logged.
//!
//! **A purged record answers from the offboarding's ledger** (kn-dev spec p9/12 R36): while its
//! export lives (`exportErasedAt` unset), a record in `org_node_purged_record` `exists`, is `read`
//! only by the offboarding's requester bound to its requesting assignment, and never takes an
//! `update`. So the requester still downloads the record's attachments, nobody else can, and
//! kn-files' sweep never takes the parent for gone.

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use core_authz::error::ApiError;
use core_modules::ring::Purpose;
use kn_db::TenantId;
use kn_jose::KeySet;
use kn_jose::call::{
    self, CALL_TYP, CallClaims, MAX_ASSERTION_BYTES, MAX_LIFETIME_SECONDS, MAX_SKEW_SECONDS, PROTOCOL_VERSION,
};
use kn_jose::jws;
use kn_service::is_internal_caller;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::record_tools::{self, RecordAccess};

/// The route.
pub const PATH: &str = "/internal/modules/record-access";
/// The most records one check names.
pub const MAX_RECORDS: usize = 100;
/// The largest body read: the assertion's cap, the ids and the collection name.
pub const MAX_BODY_BYTES: usize = 32 * 1024;
/// The manifest capability a module needs (kn-dev spec p6/04 C6; only distribution modules).
pub const CAPABILITY: &str = "recordAccess";
/// `400`: the body is not the route's object.
pub const INVALID_PAYLOAD: &str = "INVALID_PAYLOAD";
/// `403`: the assertion's call kind may not ask this.
pub const RECORD_ACCESS_REFUSED: &str = "RECORD_ACCESS_REFUSED";

/// The users a route call may ask for.
const ROUTE_USER_TYPES: [&str; 2] = ["INTERNAL", "PORTAL"];
/// The principal of an install's port call.
const SERVICE_USER_TYPE: &str = "SERVICE";
/// The native base's port and job paths.
const PORTS_PATH: &str = "/ports/";
const JOBS_PATH: &str = "/jobs/";

/// What is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Action {
    Read,
    Update,
    Exists,
}

/// The body. No `Debug`: the assertion is a bearer credential within its lifetime.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Body {
    pub(crate) assertion: String,
    pub(crate) collection: String,
    pub(crate) records: Vec<String>,
    pub(crate) action: Action,
}

/// Whom the forwarded call acts for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Principal {
    /// A route call's user (`caller.sub`, `INTERNAL` or `PORTAL`).
    User(Uuid),
    /// A port call's calling install's service principal.
    Service(Uuid),
    /// A job call: no principal.
    Job,
}

/// A forwarded assertion that verified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Forwarded {
    pub(crate) module_id: String,
    pub(crate) tenant: TenantId,
    pub(crate) principal: Principal,
    /// Kn-dev spec p8/05 C9, p8/06 R7: on a route call a delegated token made, the acting
    /// install's principal from the signed `caller.via`. The decision is then two-sided: the
    /// caller's side and the install's delegation side, as for any delegated record read.
    pub(crate) via: Option<Uuid>,
    /// Kn-dev spec p9/03 R39: on a route call, the org node and assignment the user's request
    /// was bound to (the signed `caller.nid` and `caller.aid`, kn-dev spec p9/06 R43), so the answer
    /// stays within that user's reach. `None` for a port call's install and a job.
    pub(crate) binding: Option<kn_service::assertion::Binding>,
}

/// Why an assertion names no one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// `401`: bad, expired or foreign.
    Unauthorized(&'static str),
    /// `403`: valid, but its call kind may not ask.
    Forbidden(&'static str),
}

/// The body, exactly the route's members.
pub(crate) fn parse(body: &[u8]) -> Result<Body, ApiError> {
    let invalid = |detail: &str, pointer: &str| ApiError::at(StatusCode::BAD_REQUEST, INVALID_PAYLOAD, detail, pointer);
    if body.len() > MAX_BODY_BYTES {
        return Err(invalid("The body is too large", ""));
    }
    let parsed: Body =
        serde_json::from_slice(body).map_err(|_| invalid("The body is not the route's JSON object", ""))?;
    if parsed.collection.is_empty() || parsed.collection.len() > 255 {
        return Err(invalid("collection is not a collection name", "/collection"));
    }
    if parsed.records.is_empty() || parsed.records.len() > MAX_RECORDS {
        return Err(invalid("records names 1 to 100 ids", "/records"));
    }
    if let Some(i) = parsed.records.iter().position(|id| id.is_empty() || id.len() > 64) {
        return Err(invalid("A record id is empty or too long", &format!("/records/{i}")));
    }
    Ok(parsed)
}

/// The forwarded `assertion`, verified with `keys` (the `module-call` ring's published keys) for
/// `issuer` at `now` (Unix seconds): see the module docs. Pure: the distribution check and the
/// tenant follow in [`post`].
/// Signature, lifetime and native distribution subject shared by the forwarded native capability
/// verifiers. Each endpoint separately checks its own closed operation and route authority.
pub(crate) fn verify_native_claims(
    assertion: &str,
    keys: &KeySet,
    issuer: &str,
    now: i64,
) -> Result<CallClaims, Refusal> {
    use Refusal::Unauthorized;
    let decoded = jws::decode(assertion, MAX_ASSERTION_BYTES).map_err(|_| Unauthorized("malformed"))?;
    let kid = jws::check_header(&decoded.header, CALL_TYP).map_err(|_| Unauthorized("header"))?;
    let key = keys.get(kid).ok_or(Unauthorized("kid"))?;
    if !decoded.verifies_with(key) {
        return Err(Unauthorized("signature"));
    }
    let claims: CallClaims =
        serde_json::from_value(Value::Object(decoded.claims.clone())).map_err(|_| Unauthorized("claims"))?;
    if claims.iss != issuer {
        return Err(Unauthorized("iss"));
    }
    if claims.kpv != PROTOCOL_VERSION {
        return Err(Unauthorized("kpv"));
    }
    if claims.iat > now + MAX_SKEW_SECONDS {
        return Err(Unauthorized("iat"));
    }
    if claims.exp <= now {
        return Err(Unauthorized("exp"));
    }
    if claims.exp <= claims.iat || claims.exp.saturating_sub(claims.iat) > MAX_LIFETIME_SECONDS {
        return Err(Unauthorized("lifetime"));
    }
    let module_id = call::native_module_id(&claims.aud).ok_or(Unauthorized("aud"))?;
    // A distribution module's own call: `sub` is the module, never an install.
    if claims.sub != module_id || claims.scope.is_some() {
        return Err(Unauthorized("sub"));
    }
    Ok(claims)
}

pub(crate) fn verify(assertion: &str, keys: &KeySet, issuer: &str, now: i64) -> Result<Forwarded, Refusal> {
    use Refusal::{Forbidden, Unauthorized};
    let claims = verify_native_claims(assertion, keys, issuer, now)?;
    let module_id = call::native_module_id(&claims.aud).ok_or(Unauthorized("aud"))?;
    if claims
        .route
        .as_ref()
        .is_some_and(|route| route.guest_media_admission.is_some())
    {
        return Err(Forbidden(
            "a public-media admission belongs only to its scoped capability",
        ));
    }
    let tenant = claims
        .tenant_id
        .as_deref()
        .and_then(|raw| TenantId::parse(raw).ok())
        .ok_or(Unauthorized("tenant"))?;
    let path = claims
        .htu
        .strip_prefix(&claims.aud)
        .map(|rest| rest.split('?').next().unwrap_or_default())
        .ok_or(Unauthorized("htu"))?;
    let caller = claims.caller.as_ref();
    let principal = if call::is_route_path(path) {
        let caller = caller.ok_or(Forbidden("a route call without a caller"))?;
        if !ROUTE_USER_TYPES.contains(&caller.user_type.as_str()) {
            return Err(Forbidden("a route call's caller is not a user"));
        }
        Principal::User(Uuid::parse_str(&caller.sub).map_err(|_| Forbidden("caller"))?)
    } else if path.starts_with(PORTS_PATH) {
        let caller = caller.ok_or(Forbidden("a port call without a caller"))?;
        if caller.user_type != SERVICE_USER_TYPE {
            return Err(Forbidden("a port call's caller is not an install"));
        }
        Principal::Service(Uuid::parse_str(&caller.sub).map_err(|_| Forbidden("caller"))?)
    } else if path.starts_with(JOBS_PATH) {
        Principal::Job
    } else {
        return Err(Forbidden("another call kind"));
    };
    // Kn-dev spec p8/05 C9, p8/06 R7: a route call a delegated token made carries the acting
    // install in `caller.via`; only a route call's user may have one, and only of kind `module`.
    let via = match caller.and_then(|caller| caller.via.as_ref()) {
        None => None,
        Some(via) if matches!(principal, Principal::User(_)) && via.kind == call::VIA_MODULE => {
            Some(Uuid::parse_str(&via.user_id).map_err(|_| Forbidden("caller.via"))?)
        }
        Some(_) => return Err(Forbidden("caller.via")),
    };
    // Kn-dev spec p9/03 R39: a user's route call names the binding of the request it serves;
    // one without it has no reach to answer within.
    let binding = match principal {
        Principal::User(_) => {
            let caller = caller.ok_or(Forbidden("caller"))?;
            match (caller.node(), caller.assignment()) {
                (Some(node), Some(assignment)) => Some(kn_service::assertion::Binding { node, assignment }),
                _ => return Err(Forbidden("a route call without the caller's org binding")),
            }
        }
        Principal::Service(_) | Principal::Job => None,
    };
    Ok(Forwarded {
        module_id: module_id.to_owned(),
        tenant,
        principal,
        via,
        binding,
    })
}

/// Whether `action` may be asked for `principal` (`exists` by a job only; `read` and `update`
/// never by a job).
pub(crate) fn may_ask(principal: Principal, action: Action) -> bool {
    matches!(
        (principal, action),
        (
            Principal::User(_) | Principal::Service(_),
            Action::Read | Action::Update
        ) | (Principal::Job, Action::Exists)
    )
}

/// Whether a distribution version's manifest declares the capability.
pub(crate) fn declares_record_access(manifest: Option<&Value>) -> bool {
    manifest.and_then(|m| m.get(CAPABILITY)).and_then(Value::as_bool) == Some(true)
}

fn plain(body: Value) -> Response {
    let mut response = (StatusCode::OK, axum::Json(body)).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn refusal(refusal: Refusal) -> Response {
    match refusal {
        Refusal::Unauthorized(why) => {
            tracing::info!(target: "security", refusal = why, "a record-access assertion was refused");
            ApiError::unauthorized().into_response()
        }
        Refusal::Forbidden(why) => {
            tracing::info!(target: "security", refusal = why, "a record-access check was refused");
            ApiError::new(
                StatusCode::FORBIDDEN,
                RECORD_ACCESS_REFUSED,
                "The call this assertion was made for may not ask this",
            )
            .into_response()
        }
    }
}

/// `POST /internal/modules/record-access`.
pub(crate) async fn post(State(calls): State<super::InternalCalls>, headers: HeaderMap, body: Bytes) -> Response {
    if !is_internal_caller(&headers, &calls.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let request = match parse(&body) {
        Ok(request) => request,
        Err(error) => return error.into_response(),
    };
    let Some(ring) = calls
        .modules
        .native()
        .and_then(|native| native.rings().ring(Purpose::ModuleCall))
    else {
        return ApiError::busy(&"the module-call ring is not loaded").into_response();
    };
    let Some(issuer) = core_modules::call::issuer(&calls.settings.platform()) else {
        return refusal(Refusal::Unauthorized("no issuer"));
    };
    let now = jiff::Timestamp::now().as_second();
    let forwarded = match verify(&request.assertion, ring.keys(), &issuer, now) {
        Ok(forwarded) => forwarded,
        Err(refused) => return refusal(refused),
    };
    if !may_ask(forwarded.principal, request.action) {
        return refusal(Refusal::Forbidden("the call kind may not ask this action"));
    }
    match core_modules::native::distribution(&calls.modules, &forwarded.module_id).await {
        Ok(Some(version)) if declares_record_access(version.manifest.as_ref()) => {}
        Ok(_) => return refusal(Refusal::Unauthorized("no distribution version declares recordAccess")),
        Err(why) => {
            tracing::warn!(error = why, "the registry read of a record-access check failed");
            return ApiError::busy(&"the module registry cannot be read").into_response();
        }
    }
    let Some(tenant) = calls.tenants.get(forwarded.tenant).filter(|t| t.is_routable()) else {
        return refusal(Refusal::Unauthorized("tenant"));
    };
    kn_telemetry::tenant::record(&tracing::Span::current(), forwarded.tenant.as_uuid());
    let records = calls.modules.records();
    let ids = &request.records;
    let answered = match (forwarded.principal, request.action) {
        (Principal::User(principal) | Principal::Service(principal), Action::Read | Action::Update) => {
            let access = if request.action == Action::Read {
                RecordAccess::Read
            } else {
                RecordAccess::Update
            };
            record_tools::principal_record_access(
                records,
                forwarded.tenant,
                record_tools::Asker {
                    principal,
                    via: forwarded.via,
                    binding: forwarded.binding,
                },
                &request.collection,
                ids,
                access,
            )
            .await
            .map(|allowed| {
                let records: Vec<Value> = ids
                    .iter()
                    .zip(allowed)
                    .map(|(id, allowed)| json!({"id": id, "allowed": allowed}))
                    .collect();
                json!({ "records": records })
            })
        }
        _ => record_tools::records_exist(records, &tenant.scope(), &request.collection, ids)
            .await
            .map(|(collection_exists, exists)| {
                let records: Vec<Value> = ids
                    .iter()
                    .zip(exists)
                    .map(|(id, exists)| json!({"id": id, "exists": exists}))
                    .collect();
                json!({ "collectionExists": collection_exists, "records": records })
            }),
    };
    let answered = match answered {
        Ok(body) => ledger(records, &tenant.scope(), &forwarded, &request, body).await,
        Err(error) => Err(error),
    };
    match answered {
        Ok(body) => plain(body),
        Err(error) => ApiError::from(error).into_response(),
    }
}

/// The ledger's rows among `ids` of `collection` whose export lives: each id with the
/// offboarding's requester and requesting assignment (R36).
const LEDGER: &str = "SELECT p.record_id, o.requested_by, o.requested_assignment_id \
     FROM org_node_purged_record p \
     JOIN org_node_offboarding o ON o.tenant_id = p.tenant_id AND o.id = p.offboarding_id \
     WHERE p.tenant_id = $1 AND p.collection = $2 AND p.record_id = ANY($3) \
       AND o.export_erased_at IS NULL";

/// R36's answer over `body`: a purged record of the ledger exists, is read by its requester at
/// its assignment only, and is never updated.
async fn ledger(
    records: &core_api::RecordsState<core_authz::RecordGate>,
    scope: &kn_db::TenantScope,
    forwarded: &Forwarded,
    request: &Body,
    mut body: Value,
) -> Result<Value, core_api::ApiError> {
    let ids: Vec<Uuid> = request
        .records
        .iter()
        .filter_map(|id| kn_wire_id::decode(id).ok().map(|(_, uuid)| uuid))
        .collect();
    if ids.is_empty() {
        return Ok(body);
    }
    // No verified caller reads the ledger: the assertion's principal is decided below.
    let mut tx = records
        .db()
        .begin_tenant_read(scope, kn_db::NodeBinding::root("kn-core:internal/record_access"))
        .await
        .map_err(|e| core_api::ApiError::internal(&e))?;
    let held: Vec<(Uuid, Uuid, Uuid)> = sqlx::query_as(LEDGER)
        .bind(scope.id().as_uuid())
        .bind(&request.collection)
        .bind(&ids)
        .fetch_all(tx.conn())
        .await
        .map_err(|e| core_api::ApiError::internal(&e))?;
    tx.commit().await.map_err(|e| core_api::ApiError::internal(&e))?;
    if held.is_empty() {
        return Ok(body);
    }
    apply_ledger(&mut body, &held, request.action, forwarded);
    Ok(body)
}

/// R36 on an answer: each id of `held` (record, requester, requesting assignment) `exists`; it
/// is `read` only by its requester at that assignment with no delegation, and never updated.
fn apply_ledger(body: &mut Value, held: &[(Uuid, Uuid, Uuid)], action: Action, forwarded: &Forwarded) {
    let requester = |user: Uuid, assignment: Uuid| match forwarded.principal {
        Principal::User(principal) => {
            principal == user
                && forwarded.via.is_none()
                && forwarded.binding.is_some_and(|b| b.assignment == assignment)
        }
        Principal::Service(_) | Principal::Job => false,
    };
    if body.get("collectionExists").is_some() {
        body["collectionExists"] = Value::Bool(true);
    }
    if let Some(rows) = body.get_mut("records").and_then(Value::as_array_mut) {
        for row in rows {
            let Some(id) = row
                .get("id")
                .and_then(Value::as_str)
                .and_then(|s| kn_wire_id::decode(s).ok().map(|(_, uuid)| uuid))
            else {
                continue;
            };
            let Some((_, user, assignment)) = held.iter().find(|(record, _, _)| *record == id) else {
                continue;
            };
            if row.get("exists").is_some() {
                row["exists"] = Value::Bool(true);
            } else {
                let allowed = action == Action::Read && requester(*user, *assignment);
                row["allowed"] = Value::Bool(allowed);
            }
        }
    }
}

#[cfg(test)]
mod tests;
