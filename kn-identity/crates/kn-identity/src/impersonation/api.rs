//! `POST`, `GET` and `DELETE I/impersonations` (kn-dev spec p10/14 R39 to R44, R55 to R57),
//! JSON:API like `I/device-sessions`. **Security path.**
//!
//! - `POST`: the caller is a user's code-flow access token (`amr` `oidc`, no `act`; a PAT, an app,
//!   a delegated or an impersonation token is `403 FORBIDDEN`) of a first-party client whose grant
//!   signed in within `identity.impersonation.max-auth-age-seconds` (else `403
//!   REAUTHENTICATION_REQUIRED`, the shell signs in again). Core decides ([`crate::core_client::
//!   impersonation`]): its refusals are re-emitted with their status and code, so a target outside
//!   the staff user's reach is `404`. Then the mint under both users' locks. `201` answers the
//!   resource with `meta.token`, shown once, `Cache-Control: no-store`.
//! - `GET`: the caller's own live impersonations, or with `filter[user]=<id>` the live ones made as
//!   that user, for a caller core admits on that user (`MANAGE_USERS` with reach, else `404`).
//! - `DELETE {id}`: the staff user ends their own; a caller core admits on the target ends the
//!   target's. The grant is revoked with its marker; `204`.
//!
//! The routes are tagged `credential-issuance`, so the edge signs the caller's token `jti`.

#![allow(clippy::result_large_err)]

use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use kn_jsonapi::{Document, ErrorObject, Identifier, QueryParams, Relationship, Resource, Source};
use kn_service::RequestId;
use kn_service::assertion::Credential;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{MAX_LIST, MIN_TTL_SECONDS, READ_ONLY, READ_WRITE, TYPE, refusal_outcome};
use crate::assignments::{Bound, Pick};
use crate::audit::{Staged, events};
use crate::core_client::CoreError;
use crate::core_client::impersonation::{Actor, Check, CheckError, Target};
use crate::core_client::security::Action;
use crate::delivery::commands::{Failure, code_flow_caller};
use crate::oidc::claims::{self, ImpersonationIssue, Subject};
use crate::service_token::Refusal;
use crate::store::revoke::{Reason, Revocations, Selector};
use crate::store::sql::impersonation::{self as store, Impersonation, NewImpersonation};
use crate::store::sql::{self, NewServiceToken};
use crate::web::{AppState, Identity, TenantCtx, api_created, api_error, cors, create_attributes, resolve};

fn error(status: StatusCode, code: &str, detail: &str) -> ErrorObject {
    ErrorObject::new(status, code, detail)
}

fn unavailable() -> ErrorObject {
    Failure::Unavailable.object()
}

fn storage<E>(_: E) -> ErrorObject {
    unavailable()
}

fn forbidden() -> ErrorObject {
    Failure::Forbidden.object()
}

fn not_found() -> ErrorObject {
    error(StatusCode::NOT_FOUND, "NOT_FOUND", "Not found")
}

fn invalid(pointer: &str, detail: &str) -> ErrorObject {
    error(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail).with_source(Source::Pointer(pointer.to_owned()))
}

/// `403` `REAUTHENTICATION_REQUIRED` with `meta.maxAuthAge` (R39).
fn reauthenticate(max_age: i64) -> ErrorObject {
    error(
        StatusCode::FORBIDDEN,
        "REAUTHENTICATION_REQUIRED",
        "Sign in again to open a support session",
    )
    .with_meta("maxAuthAge", json!(max_age))
}

/// The detail of a refusal core decided: the contract's, not core's text.
fn refusal_detail(code: &str) -> &'static str {
    match code {
        "IMPERSONATION_DISABLED" => "Support sessions are not turned on for this tenant",
        "IMPERSONATION_NOT_PERMITTED" => "You may not open this kind of support session",
        "IMPERSONATION_MODE_NOT_ALLOWED" => "This tenant does not allow that kind of support session",
        "IMPERSONATION_TARGET_INVALID" => "This user cannot be impersonated",
        "PROFILE_NOT_ASSIGNABLE" => "The user holds more than you could grant",
        "NOT_FOUND" => "No such user",
        _ => "The request was refused",
    }
}

/// Core's refusal as this route's error: the status and code stay core's.
fn core_refusal(status: u16, code: &str, meta: Option<&Value>) -> ErrorObject {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::FORBIDDEN);
    let object = error(status, code, refusal_detail(code));
    match meta {
        Some(Value::Object(meta)) => object.with_meta_map(meta.clone()),
        _ => object,
    }
}

/// The caller: a user's code-flow token, its `jti` where the edge signed it, and its binding.
#[derive(Clone, Copy, Debug)]
struct Caller {
    user: Uuid,
    jti: Option<Uuid>,
    node: Option<Uuid>,
    assignment: Option<Uuid>,
}

fn caller(ctx: &TenantCtx) -> Result<Caller, ErrorObject> {
    code_flow_caller(&ctx.assertion).map_err(Failure::object)?;
    let user = ctx.assertion.subject.ok_or_else(|| Failure::Unauthorized.object())?;
    let jti = match ctx.assertion.credential.as_ref() {
        Some(Credential::AccessToken { jti, .. }) => Uuid::parse_str(jti).ok(),
        _ => None,
    };
    Ok(Caller {
        user,
        jti,
        node: ctx.assertion.binding.map(|b| b.node),
        assignment: ctx.assertion.binding.map(|b| b.assignment),
    })
}

fn finish(state: &Identity, headers: &HeaderMap, mut response: Response) -> Response {
    crate::pages::security_headers(response.headers_mut());
    cors(headers, &state.settings.platform().cors_origins(), false, &mut response);
    response
}

/// What a request asks for.
#[derive(Debug, PartialEq, Eq)]
struct Request {
    reason: String,
    mode: &'static str,
    ttl: Option<u64>,
    target: Uuid,
    assignment: Option<Uuid>,
}

fn relationship(data: &Map<String, Value>, name: &str, kind: &str) -> Result<Option<Uuid>, ErrorObject> {
    let pointer = format!("/data/relationships/{name}");
    let Some(found) = data.get("relationships").and_then(|r| r.get(name)) else {
        return Ok(None);
    };
    let linkage = found
        .get("data")
        .ok_or_else(|| invalid(&pointer, "The relationship has no data"))?;
    if linkage.is_null() {
        return Ok(None);
    }
    let right_type = linkage.get("type").and_then(Value::as_str) == Some(kind);
    let id = linkage
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok());
    match (right_type, id) {
        (true, Some(id)) => Ok(Some(id)),
        _ => Err(invalid(
            &pointer,
            "The relationship is not a resource identifier of the right type",
        )),
    }
}

/// R39: the body. `reason` 10 to 500 characters of plain text, `mode`, `ttlSeconds` from
/// [`MIN_TTL_SECONDS`], the `user` relationship, the optional `assignment`; nothing else.
fn parse(body: &str) -> Result<Request, ErrorObject> {
    let attributes = create_attributes(body, TYPE)?;
    if let Some(name) = attributes
        .keys()
        .find(|name| !matches!(name.as_str(), "reason" | "mode" | "ttlSeconds"))
    {
        return Err(invalid(&format!("/data/attributes/{name}"), "Unknown attribute"));
    }
    let reason = match attributes.get("reason") {
        Some(Value::String(reason)) => reason.trim().to_owned(),
        _ => {
            return Err(invalid(
                "/data/attributes/reason",
                "reason is a text of 10 to 500 characters",
            ));
        }
    };
    let length = reason.chars().count();
    if !(10..=500).contains(&length) || reason.chars().any(char::is_control) {
        return Err(invalid(
            "/data/attributes/reason",
            "reason is a plain text of 10 to 500 characters",
        ));
    }
    let mode = match attributes.get("mode") {
        None => READ_ONLY,
        Some(Value::String(mode)) if mode == READ_ONLY => READ_ONLY,
        Some(Value::String(mode)) if mode == READ_WRITE => READ_WRITE,
        Some(_) => return Err(invalid("/data/attributes/mode", "mode is read-only or read-write")),
    };
    let ttl = match attributes.get("ttlSeconds") {
        None | Some(Value::Null) => None,
        Some(value) => match value.as_u64() {
            Some(seconds) if seconds >= MIN_TTL_SECONDS => Some(seconds),
            _ => {
                return Err(invalid(
                    "/data/attributes/ttlSeconds",
                    "ttlSeconds is a whole number of seconds, at least 60",
                ));
            }
        },
    };
    let document: Value = serde_json::from_str(body).map_err(|_| invalid("/data", "Not JSON"))?;
    let data = document
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("/data", "data is an object"))?;
    let target = relationship(data, "user", "users")?
        .ok_or_else(|| invalid("/data/relationships/user", "The user relationship is required"))?;
    let assignment = relationship(data, "assignment", "org-assignments")?;
    Ok(Request {
        reason,
        mode,
        ttl,
        target,
        assignment,
    })
}

fn resource(row: &Impersonation) -> Resource {
    Resource::new(TYPE, row.id.to_string())
        .attribute("reason", row.reason.clone())
        .attribute("mode", row.mode.clone())
        .attribute("createdAt", row.created_at.to_string())
        .attribute("expiresAt", row.expires_at.to_string())
        .relationship(
            "user",
            Relationship::to_one(Some(Identifier::new("users", row.user_id.to_string()))),
        )
        .relationship(
            "actor",
            Relationship::to_one(Some(Identifier::new("users", row.actor_user_id.to_string()))),
        )
}

/// Writes `impersonation.refused` for a refusal (R49) in its own transaction and counts it (R58).
/// A failure to write never changes the answer.
async fn record_refusal(state: &Identity, ctx: &TenantCtx, actor: Uuid, target: Option<Uuid>, error: &ErrorObject) {
    let code = error.code();
    crate::metrics::impersonation(refusal_outcome(code));
    let Some(scope) = ctx.scope() else {
        return;
    };
    let Ok(mut tx) = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:impersonation"))
        .await
    else {
        return;
    };
    let Ok(event) = events::impersonation_refused(actor, target, code)
        .client(Some(kn_audit::Client::new(ctx.assertion.client_ip, None)))
        .build()
    else {
        return;
    };
    let mut staged = Staged::new();
    if staged.enqueue(&state.audit, &mut tx, event).await.is_err() {
        return;
    }
    let _ = staged.commit(&state.audit, tx).await;
}

/// `POST I/impersonations`.
pub async fn create(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    body: String,
) -> Response {
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let path = uri.path().to_owned();
    let response = match open(&state, &ctx, &body).await {
        Ok(resource) => api_created(&request_id, &path, resource),
        Err(error) => api_error(&request_id, &path, error),
    };
    finish(&state, &headers, response)
}

/// Whether the grant signed in recently enough (R39).
fn fresh(now: jiff::Timestamp, auth_time: Option<jiff::Timestamp>, max_age: i64) -> bool {
    auth_time.is_some_and(|t| now.as_second() - t.as_second() <= max_age)
}

async fn open(state: &Identity, ctx: &TenantCtx, body: &str) -> Result<Resource, ErrorObject> {
    let caller = caller(ctx)?;
    let (Some(jti), Some(node), Some(assignment)) = (caller.jti, caller.node, caller.assignment) else {
        return Err(forbidden());
    };
    let request = parse(body)?;
    let scope = ctx.scope().ok_or_else(unavailable)?;
    let values = state
        .settings
        .tenant(ctx.tenant_id().ok_or_else(unavailable)?)
        .await
        .map_err(storage)?;
    let settings = values.impersonation();
    if request.ttl.is_some_and(|ttl| ttl > settings.max_ttl.as_secs()) {
        return Err(invalid(
            "/data/attributes/ttlSeconds",
            "ttlSeconds is more than this tenant allows",
        ));
    }
    // The step-up, before core is asked (re-checked under the locks, on the grant read there).
    let auth_time = {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:impersonation"))
            .await
            .map_err(storage)?;
        let found = crate::mfa::store::grant_auth_time(&mut tx, caller.user, jti)
            .await
            .map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        found
    };
    if !fresh(state.clock.now(), auth_time, settings.max_auth_age) {
        let refused = reauthenticate(settings.max_auth_age);
        record_refusal(state, ctx, caller.user, Some(request.target), &refused).await;
        return Err(refused);
    }
    // R40: the decision is core's.
    let check = Check {
        actor: Actor {
            user_id: caller.user,
            node,
            assignment,
        },
        target: Target {
            user_id: request.target,
            assignment: request.assignment,
        },
        mode: request.mode,
    };
    let allowed = match state.core.impersonation_check(ctx.id(), &check).await {
        Ok(allowed) if allowed.mode == request.mode => allowed,
        Ok(_) => return Err(unavailable()),
        Err(CheckError::Refused { status, code, meta }) => {
            let refused = core_refusal(status, &code, meta.as_ref());
            record_refusal(state, ctx, caller.user, Some(request.target), &refused).await;
            return Err(refused);
        }
        Err(CheckError::Unavailable(_)) => return Err(unavailable()),
    };
    match mint(state, ctx, &caller, jti, &request, &settings, &allowed).await {
        Err(refused) if refused.code() == "REAUTHENTICATION_REQUIRED" => {
            record_refusal(state, ctx, caller.user, Some(request.target), &refused).await;
            Err(refused)
        }
        other => other,
    }
}

/// The mint (R41 to R43), one `TenantTx` under both users' locks, the lower id first.
async fn mint(
    state: &Identity,
    ctx: &TenantCtx,
    caller: &Caller,
    jti: Uuid,
    request: &Request,
    settings: &crate::settings::Impersonation,
    allowed: &crate::core_client::impersonation::Allowed,
) -> Result<Resource, ErrorObject> {
    let tenant = ctx.id();
    let (actor, target) = (caller.user, allowed.target.user_id);
    if actor == target {
        return Err(error(
            StatusCode::FORBIDDEN,
            "IMPERSONATION_TARGET_INVALID",
            refusal_detail("IMPERSONATION_TARGET_INVALID"),
        ));
    }
    let scope = ctx.scope().ok_or_else(unavailable)?;
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:impersonation"))
        .await
        .map_err(storage)?;
    let (first, second) = if actor < target {
        (actor, target)
    } else {
        (target, actor)
    };
    let one = sql::lock_user(&mut tx, first).await.map_err(storage)?;
    let two = sql::lock_user(&mut tx, second).await.map_err(storage)?;
    let (actor_lock, target_lock) = if first == actor { (one, two) } else { (two, one) };
    // Both users again, now that no revoke of either can run.
    let actor_principal = match crate::authority::bound(state.core.as_ref(), &ctx.assertion, tenant, actor).await {
        Ok(p) if p.tenant_id == tenant && p.user_id == actor && p.is_active_internal() => p,
        Ok(_) | Err(CoreError::NotFound) => return Err(forbidden()),
        Err(CoreError::Unavailable(_)) => return Err(unavailable()),
    };
    let at = sql::fresh_now(&mut tx).await.map_err(storage)?;
    let target_principal = match crate::delegation::subject(state, tenant, target, allowed.target.assignment, at).await
    {
        Ok(p) => p,
        Err(Refusal::Unavailable(_)) => return Err(unavailable()),
        Err(_) => {
            return Err(error(
                StatusCode::FORBIDDEN,
                "IMPERSONATION_TARGET_INVALID",
                refusal_detail("IMPERSONATION_TARGET_INVALID"),
            ));
        }
    };
    if at < actor_principal.status_changed_at || at < target_principal.status_changed_at {
        return Err(unavailable());
    }
    // The staff user's own grant, live under their lock: first-party, unnarrowed, a person's own.
    let source = store::actor_source(&mut tx, &actor_lock, jti)
        .await
        .map_err(storage)?
        .ok_or_else(|| Failure::Unauthorized.object())?;
    let client = state.settings.platform().client(&source.client_id);
    if source.acting
        || Some(source.assignment) != caller.assignment
        || crate::delegation::first_party_source(client.as_ref(), &source.scope).is_err()
    {
        return Err(forbidden());
    }
    if !fresh(at, Some(source.auth_time), settings.max_auth_age) {
        return Err(reauthenticate(settings.max_auth_age));
    }
    let remaining = u64::try_from(source.expires_at.as_second() - at.as_second()).unwrap_or(0);
    if remaining == 0 {
        return Err(Failure::Unauthorized.object());
    }
    let ttl = Duration::from_secs(
        request
            .ttl
            .unwrap_or(settings.max_ttl.as_secs())
            .min(settings.max_ttl.as_secs())
            .min(remaining),
    );
    // R43: opening one beyond `max-concurrent-per-actor` ends the oldest.
    let mut revocations = Revocations::new();
    let mut staged = Staged::new();
    let live = store::live_of_actor(&mut tx, &actor_lock).await.map_err(storage)?;
    let keep = settings.max_concurrent.saturating_sub(1);
    let surplus = live.len().saturating_sub(keep);
    for old in live.iter().take(surplus) {
        revocations
            .revoke(
                &state.outbox,
                &mut tx,
                &actor_lock,
                Selector::Impersonation(old.id),
                Reason::ImpersonationSuperseded,
            )
            .await
            .map_err(storage)?;
        if store::mark_audited(&mut tx, old.id).await.map_err(storage)? {
            let event = events::impersonation_ended(Some(actor), old.user_id, old.id, "superseded")
                .build()
                .map_err(storage)?;
            staged.enqueue(&state.audit, &mut tx, event).await.map_err(storage)?;
        }
    }
    // R41: the token. The target's claims, `act` the staff user only, no refresh token.
    let read = target_principal.assignment.clone().ok_or_else(forbidden)?;
    let subject = Subject {
        user_id: target,
        email: None,
        profile_id: target_principal.profile_id,
        profile_name: target_principal.profile_name.clone(),
        user_type: target_principal.user_type.clone(),
        display_name: target_principal.name().to_owned(),
        email_verified: target_principal.email_verified,
        binding: Some(Pick::of_state(&read, at)),
    };
    let issued = claims::issue_impersonation(
        &state.keys,
        &ImpersonationIssue {
            issuer: &ctx.issuer,
            tenant_id: tenant,
            subject: &subject,
            actor,
            mode: request.mode,
            issued_at: at,
            ttl,
        },
    );
    // R42: one grant, one token row.
    let grant = Uuid::now_v7();
    store::insert(
        &mut tx,
        &target_lock,
        &NewImpersonation {
            id: grant,
            actor,
            source_grant: source.grant,
            mode: request.mode,
            reason: &request.reason,
            binding: Bound {
                assignment: read.id,
                node: read.org_node_id,
            },
            at,
            expires_at: issued.access_expires_at,
        },
    )
    .await
    .map_err(storage)?;
    sql::insert_service_token(
        &mut tx,
        &target_lock,
        &NewServiceToken {
            grant,
            access_jti: issued.access_jti,
            access_expires_at: issued.access_expires_at,
            created_at: at,
            assertion_jti: Uuid::now_v7(),
        },
    )
    .await
    .map_err(storage)?;
    // R49: never coalesced, never a token or its `jti`.
    let event = events::impersonation_started(&events::ImpersonationOpened {
        actor,
        user: target,
        grant,
        reason: request.reason.clone(),
        mode: request.mode.to_owned(),
        assignment: read.id,
        expires_at: issued.access_expires_at.to_string(),
        ttl_seconds: u32::try_from(ttl.as_secs()).unwrap_or(u32::MAX),
    })
    .client(Some(kn_audit::Client::new(ctx.assertion.client_ip, None)))
    .build()
    .map_err(storage)?;
    staged.enqueue(&state.audit, &mut tx, event).await.map_err(storage)?;
    revocations
        .commit_audited(&state.outbox, tx, Vec::new(), staged, &state.audit)
        .await
        .map_err(storage)?;
    crate::metrics::impersonation("opened");
    if settings.notify_user {
        super::notice::send(
            state,
            tenant,
            target,
            super::notice::Opened {
                at,
                until: issued.access_expires_at,
                mode: request.mode,
            },
        )
        .await;
    }
    tracing::info!(
        target: "security",
        action = "impersonation.opened",
        tenant_id = %tenant,
        actor_id = %actor,
        user_id = %target,
        grant_id = %grant,
        mode = request.mode,
        "impersonation opened"
    );
    Ok(Resource::new(TYPE, grant.to_string())
        .attribute("reason", request.reason.clone())
        .attribute("mode", request.mode)
        .attribute("createdAt", at.to_string())
        .attribute("expiresAt", issued.access_expires_at.to_string())
        .relationship(
            "user",
            Relationship::to_one(Some(Identifier::new("users", target.to_string()))),
        )
        .relationship(
            "actor",
            Relationship::to_one(Some(Identifier::new("users", actor.to_string()))),
        )
        .meta("token", Value::String(issued.access_token.expose().clone()))
        .meta("expiresAt", Value::String(issued.access_expires_at.to_string())))
}

/// Core's admission of the caller on another user: `MANAGE_USERS` with reach over them (R44, R42).
async fn admit(state: &Identity, ctx: &TenantCtx, target: Uuid) -> Result<(), ErrorObject> {
    match crate::authority::other_user(state, ctx, Action::DeviceSessions, target).await {
        Ok(()) => Ok(()),
        Err(crate::core_client::security::Error::Unavailable) => Err(unavailable()),
        Err(_) => Err(not_found()),
    }
}

/// `filter[user]`: one user id; another filter is `400`.
fn user_filter(params: &QueryParams) -> Result<Option<Uuid>, ErrorObject> {
    let mut user = None;
    for (raw, value) in params.filters() {
        let parameter = format!("filter{raw}");
        if raw != "[user]" && raw != "[user][eq]" {
            return Err(error(StatusCode::BAD_REQUEST, "INVALID_QUERY", "Unknown filter")
                .with_source(Source::Parameter(parameter)));
        }
        if user.is_some() {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "INVALID_QUERY",
                "The filter is given more than once",
            )
            .with_source(Source::Parameter(parameter)));
        }
        user = Some(Uuid::parse_str(value).map_err(|_| {
            error(StatusCode::BAD_REQUEST, "INVALID_QUERY", "filter[user] is a user id")
                .with_source(Source::Parameter(parameter))
        })?);
    }
    Ok(user)
}

/// `GET I/impersonations`.
pub async fn list(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
    params: QueryParams,
) -> Response {
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let answer = async {
        let caller = caller(&ctx)?;
        let filter = user_filter(&params)?;
        let as_target = match filter {
            Some(user) if user != caller.user => {
                admit(&state, &ctx, user).await?;
                Some(user)
            }
            _ => None,
        };
        let scope = ctx.scope().ok_or_else(unavailable)?;
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:impersonation"))
            .await
            .map_err(storage)?;
        let rows = match as_target {
            Some(user) => store::list_of_target(&mut tx, user, MAX_LIST).await,
            None => store::list_of_actor(&mut tx, caller.user, MAX_LIST).await,
        }
        .map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        let built: Result<Vec<Value>, _> = rows.iter().map(|row| resource(row).build()).collect();
        built
            .map(Document::collection)
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR", "Internal error"))
    }
    .await;
    let response = match answer {
        Ok(document) => document.render(StatusCode::OK).into_response(),
        Err(error) => api_error(&request_id, uri.path(), error),
    };
    finish(&state, &headers, response)
}

/// `DELETE I/impersonations/{id}`.
pub async fn delete(
    State(state): State<AppState>,
    Path((slug, id)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    request_id: RequestId,
    headers: HeaderMap,
) -> Response {
    let ctx = match resolve(&state, &headers, &method, &uri, &slug) {
        Ok(ctx) => ctx,
        Err(refusal) => return refusal.into_response(),
    };
    let response = match end(&state, &ctx, &id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => api_error(&request_id, uri.path(), error),
    };
    finish(&state, &headers, response)
}

/// R44: the staff user ends their own (their lock, the actor-keyed selector), or a caller core
/// admits on the target ends the target's (the target's lock).
async fn end(state: &Identity, ctx: &TenantCtx, id: &str) -> Result<(), ErrorObject> {
    let caller = caller(ctx)?;
    let id = Uuid::parse_str(id).map_err(|_| not_found())?;
    let scope = ctx.scope().ok_or_else(unavailable)?;
    let row = {
        let mut tx = state
            .db
            .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:impersonation"))
            .await
            .map_err(storage)?;
        let row = store::by_id(&mut tx, id).await.map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        row
    };
    let now = state.clock.now();
    let row = row
        .filter(|row| row.revoked_at.is_none() && row.expires_at > now)
        .ok_or_else(not_found)?;
    let own = row.actor_user_id == caller.user;
    if !own {
        admit(state, ctx, row.user_id).await?;
    }
    let mut tx = state
        .db
        .begin_tenant(&scope, kn_db::NodeBinding::root("kn-identity:impersonation"))
        .await
        .map_err(storage)?;
    let lock = sql::lock_user(&mut tx, if own { caller.user } else { row.user_id })
        .await
        .map_err(storage)?;
    let mut revocations = Revocations::new();
    let selector = if own {
        Selector::Impersonation(id)
    } else {
        Selector::Grant(id)
    };
    let ended = revocations
        .revoke(&state.outbox, &mut tx, &lock, selector, Reason::ImpersonationEnded)
        .await
        .map_err(storage)?;
    let mut staged = Staged::new();
    if ended > 0 && store::mark_audited(&mut tx, id).await.map_err(storage)? {
        let reason = if own { "actor-ended" } else { "ended" };
        let event = events::impersonation_ended(Some(caller.user), row.user_id, id, reason)
            .client(Some(kn_audit::Client::new(ctx.assertion.client_ip, None)))
            .build()
            .map_err(storage)?;
        staged.enqueue(&state.audit, &mut tx, event).await.map_err(storage)?;
    }
    revocations
        .commit_audited(&state.outbox, tx, Vec::new(), staged, &state.audit)
        .await
        .map_err(storage)?;
    if ended > 0 {
        crate::metrics::impersonation("ended");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
