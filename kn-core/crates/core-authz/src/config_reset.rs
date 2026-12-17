//! `POST /{slug}/api/admin/config/item-resets` and the cross-tenant
//! `POST /{slug}/api/admin/tenants/{tenantId}/config/item-resets` (spec p2/41 → Reset, R21, R26,
//! R27; kn-protocol `config-item-reset.v1`): package rows back to the content embedded in this
//! binary, through [`core_metadata::reset`], the one reset engine.
//!
//! - The tenant route runs as the caller (`Actor::User`, every stage, field admissions): one row
//!   needs the collection's `writePermission`, the admin set `CUSTOMIZE_APPLICATION`. Its session
//!   is a `ui-views` write's ([`crate::views::Views::begin_write`]): the tenant fence before any row
//!   lock, and the view ceilings as the evidence the view validator needs.
//! - The cross-tenant route is a platform admin's (`MANAGE_TENANTS`, current), as
//!   `Actor::PlatformAdmin`, limited to the seven `ui-*` types, in a labelled platform transaction
//!   for that one tenant. Validators run; API-caller guards do not.
//! - Both answer `201` with `config-item-resets` (no `Location`: nothing is stored), `no-store`.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_api::body::{Target, resource_object};
use core_api::etag;
use core_metadata::config::ConfigTypes;
use core_metadata::reset::{self, Outcome, ResetError, Scope};
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, Request, WriteError};
use core_settings::api::RequestHead;
use kn_jsonapi::{Policy, Resource};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::api::AuthzState;
use crate::caller::Caller;
use crate::error::{ApiError, document};

/// The resource type.
pub const CONFIG_ITEM_RESETS: &str = "config-item-resets";
/// The admin set's permission (R21).
pub const CUSTOMIZE_APPLICATION: &str = "CUSTOMIZE_APPLICATION";
/// Neither route takes a query parameter.
pub(crate) const NONE: Policy = Policy::NONE;

/// The request, parsed.
struct Asked {
    scope: Scope,
}

fn invalid(pointer: &str, detail: &str) -> ApiError {
    ApiError::at(StatusCode::BAD_REQUEST, "VALIDATION_FAILED", detail, pointer)
}

fn parse(bytes: &Bytes) -> Result<Asked, ApiError> {
    let data = resource_object(bytes, Target::Create(CONFIG_ITEM_RESETS))?;
    let attributes = match data.get("attributes") {
        Some(Value::Object(a)) => a.clone(),
        _ => return Err(invalid("/data/attributes", "data.attributes must be an object")),
    };
    let text = |name: &str| attributes.get(name).and_then(Value::as_str).map(str::to_owned);
    let known = |allowed: &[&str]| {
        attributes
            .keys()
            .find(|k| !allowed.contains(&k.as_str()))
            .map_or(Ok(()), |k| {
                Err(invalid(&format!("/data/attributes/{k}"), "unknown attribute"))
            })
    };
    if attributes.contains_key("scope") {
        known(&["scope", "disableColliding"])?;
        if text("scope").as_deref() != Some("admin-ui") {
            return Err(invalid("/data/attributes/scope", "scope must be admin-ui"));
        }
        let disable_colliding = match attributes.get("disableColliding") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(invalid("/data/attributes/disableColliding", "must be a boolean")),
        };
        return Ok(Asked {
            scope: Scope::AdminUi { disable_colliding },
        });
    }
    known(&["configType", "key"])?;
    let (Some(config_type), Some(key)) = (text("configType"), text("key")) else {
        let missing = if text("configType").is_none() {
            "configType"
        } else {
            "key"
        };
        return Err(invalid(
            &format!("/data/attributes/{missing}"),
            &format!("{missing} is required"),
        ));
    };
    Ok(Asked {
        scope: Scope::One { config_type, key },
    })
}

fn stale(if_match: Option<&str>, stored: &Record) -> Result<(), WriteError> {
    match if_match {
        Some(tag) if core_query::etag(stored).as_deref() != Some(tag) => Err(WriteError::Conflict {
            code: "STALE_WRITE",
            detail: core_query::engine::STALE_WRITE.to_owned(),
            meta: Map::new(),
        }),
        _ => Ok(()),
    }
}

/// The engine's refusal as the answer: `409`, `404`, `422` with pointers, or the stage's own.
fn refused(error: ResetError) -> ApiError {
    match error {
        ResetError::NotAvailable { config_type, key } => ApiError::new(
            StatusCode::CONFLICT,
            reset::RESET_NOT_AVAILABLE,
            format!("This binary holds no packaged content for {config_type} '{key}'"),
        ),
        ResetError::NotFound { config_type, key } => {
            ApiError::not_found(format!("Config item '{config_type}/{key}' not found"))
        }
        ResetError::Invalid { row, errors } => {
            let errors = errors
                .into_iter()
                .map(|e| {
                    let mut meta = e.meta.clone();
                    meta.entry("configType").or_insert_with(|| json!(row.kind));
                    meta.entry("key").or_insert_with(|| json!(row.key));
                    e.with_meta(meta)
                })
                .collect();
            ApiError::from(WriteError::Rule(errors))
        }
        ResetError::Write(error) => ApiError::from(error),
    }
}

/// The `201` answer (`x-kn-no-location`).
fn answer(scope: &Scope, outcome: &Outcome, ignored_git: bool) -> Result<Response, ApiError> {
    let mut resource = Resource::new(CONFIG_ITEM_RESETS, Uuid::now_v7().to_string());
    match scope {
        Scope::One { config_type, key } => {
            resource = resource
                .attribute("configType", json!(config_type))
                .attribute("key", json!(key));
        }
        Scope::AdminUi { disable_colliding } => {
            resource = resource
                .attribute("scope", json!("admin-ui"))
                .attribute("disableColliding", json!(disable_colliding));
        }
    }
    let data = resource
        .attribute("changed", json!(outcome.changed()))
        .attribute("items", json!(outcome.items))
        .build()
        .map_err(|e| ApiError::internal(&e))?;
    let mut body = json!({ "data": data });
    if ignored_git {
        body["meta"] = json!({ "managedByGit": "ignored" });
    }
    Ok(crate::views::no_store(document(StatusCode::CREATED, body), "no-store"))
}

fn ui_type(name: &str) -> bool {
    reset::UI_TYPES.contains(&name)
}

/// The caller's right to `asked` (R21): `writePermission` on one row's collection (`403`), or
/// `CUSTOMIZE_APPLICATION` for the admin set.
fn admitted(state: &AuthzState, caller: &Caller, types: &ConfigTypes, asked: &Asked) -> Result<(), ApiError> {
    if caller.principal.user_type == "PORTAL" {
        return Err(ApiError::forbidden("This action needs an internal user"));
    }
    match &asked.scope {
        Scope::AdminUi { .. } => {
            if caller.principal.has(CUSTOMIZE_APPLICATION) {
                Ok(())
            } else {
                Err(ApiError::forbidden(
                    "Resetting the admin screens needs CUSTOMIZE_APPLICATION",
                ))
            }
        }
        Scope::One { config_type, .. } => {
            let Some(collection) = types.collection(config_type) else {
                return Err(ApiError::not_found(format!("Config type '{config_type}' not found")));
            };
            let Some(authorization) = &state.authorization else {
                return Ok(());
            };
            let evidence = crate::records::verified_evidence(authorization, &caller.principal, caller.amr)
                .ok_or_else(|| ApiError::busy(&"authorization snapshot unavailable"))?;
            match authorization.decision(
                &caller.principal,
                evidence.authorization_version(),
                collection,
                crate::access::Action::Edit,
            ) {
                Some(true) => Ok(()),
                Some(false) => Err(ApiError::forbidden(&crate::records::forbidden_detail(
                    "update",
                    config_type,
                ))),
                None => Err(ApiError::busy(&"authorization is converging")),
            }
        }
    }
}

/// `POST /{slug}/api/admin/config/item-resets`.
pub(crate) async fn reset_tenant(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(_slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = state.auth.signed_in(&head).await?;
    let asked = parse(&bytes)?;
    let types = state.config_types.get(&state);
    admitted(&state, &caller, &types, &asked)?;
    let if_match = match asked.scope {
        Scope::One { .. } => etag::if_match(&head.headers),
        Scope::AdminUi { .. } => None,
    };
    let actor = Actor::User {
        tenant_id: caller.tenant.id,
        user_id: caller.principal.user_id,
        via: None,
        credential: Default::default(),
    };
    let registry = state.pipeline.registry();
    let collections: Vec<&core_model::Collection> = match &asked.scope {
        Scope::One { config_type, .. } => registry.get(config_type).into_iter().collect(),
        Scope::AdminUi { .. } => reset::UI_TYPES.iter().filter_map(|t| registry.get(t)).collect(),
    };
    let (mut tx, pipeline, admissions, deadline) = match (&state.views, &state.authorization) {
        (Some(views), Some(authorization)) => {
            let subject = crate::views::Subject {
                tenant: caller.tenant.id,
                scope: caller.tenant.scope(),
                slug: caller.tenant.slug.clone(),
                user: caller.principal.user_id,
                assignment: Some(caller.binding.assignment),
                at_root: caller.binding.is_root(caller.tenant.id.as_uuid()),
            };
            let session = views.begin_write(&subject).await?;
            let evidence = crate::records::reset_evidence(
                caller.tenant.id,
                caller.principal.user_id,
                session.granted,
                session.version,
                caller.amr,
                session.ceilings,
            );
            let admissions = authorization
                .admissions_of(&caller.principal, session.version, &collections)
                .ok_or_else(|| ApiError::busy(&"authorization snapshot unavailable"))?;
            (
                session.tx,
                state.pipeline.with_user_authorization(Some(evidence)),
                admissions,
                Some(session.deadline),
            )
        }
        _ => {
            // No Cedar bundle wired (unit wiring): the access stage's open default.
            let tx = state
                .db
                .begin_tenant(
                    &caller.tenant.scope(),
                    kn_db::NodeBinding::root("core-authz:config_reset"),
                )
                .await?;
            let admissions = collections.iter().fold(
                core_metadata::Admissions::from_access_stage(None, None),
                |admissions, collection| {
                    admissions.with(
                        collection.name(),
                        crate::field_access::FieldAccess::default().admission(true),
                    )
                },
            );
            (tx, state.pipeline.clone(), admissions, None)
        }
    };
    // Past the session's deadline kn-db refuses every statement, so whatever failed then ran
    // out of time: a retryable `503`, never a `500` (kn-dev gate run 42942791189).
    let expired = || deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline);
    let request = Request::caller(&actor, &admissions, None, caller.client.as_ref());
    let platform = core_settings::definitions::DefinitionRows::new(state.settings.clone());
    let allowed = |_: &str| true;
    let inputs = reset::Inputs {
        types: &types,
        platform: &platform,
        allowed: &allowed,
    };
    let precondition = |stored: &Record| stale(if_match.as_deref(), stored);
    let run = reset::reset(
        &pipeline,
        &mut Tx::Tenant(&mut tx),
        &request,
        &inputs,
        &asked.scope,
        &precondition,
    )
    .await;
    let mut outcome = match run {
        Ok(outcome) => outcome,
        Err(error) => {
            let rolled_back = tx.rollback().await;
            if expired() {
                return Err(out_of_time(&error));
            }
            rolled_back?;
            return Err(refused(error));
        }
    };
    let pending = std::mem::take(&mut outcome.pending);
    let receipts = match pipeline.emitter().outbox().commit(tx, pending).await {
        Ok(receipts) => receipts,
        Err(error) if expired() => return Err(out_of_time(&error)),
        Err(error) => return Err(ApiError::internal(&error)),
    };
    state.echo(&receipts).await;
    answer(&asked.scope, &outcome, false)
}

/// A reset whose write session's deadline passed: `503 DATABASE_BUSY` with `Retry-After`, as
/// every other busy answer; the cause is logged, never sent.
fn out_of_time(cause: &dyn std::fmt::Display) -> ApiError {
    ApiError::busy(&format!("the reset's write session ran out of time: {cause}"))
}

/// `POST /{slug}/api/admin/tenants/{tenantId}/config/item-resets`: a platform admin rescuing
/// another tenant (R26).
pub(crate) async fn reset_other(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_slug, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = state.platform_admin(&head).await?;
    let not_found = || ApiError::not_found(format!("Tenant '{id}' not found"));
    let tenant = state
        .pipeline
        .stored_id("tenants", &id)
        .or_else(|| Uuid::try_parse(&id).ok())
        .and_then(|uuid| kn_db::TenantId::from_uuid(uuid).ok())
        .ok_or_else(not_found)?;
    let asked = parse(&bytes)?;
    if let Scope::One { config_type, key } = &asked.scope
        && !ui_type(config_type)
    {
        return Err(ApiError::not_found(format!(
            "Config item '{config_type}/{key}' not found"
        )));
    }
    let if_match = match asked.scope {
        Scope::One { .. } => etag::if_match(&head.headers),
        Scope::AdminUi { .. } => None,
    };
    let actor = Actor::PlatformAdmin {
        user_id: caller.principal.user_id,
        home_tenant_id: caller.tenant.id,
    };
    let types = state.config_types.get(&state);
    let mut tx = match reset::begin_platform(&state.db, tenant).await {
        Ok(tx) => tx,
        Err(WriteError::NotFound) => return Err(not_found()),
        Err(error) => return Err(error.into()),
    };
    let request = Request::platform_admin(&actor, None, caller.client.as_ref());
    let platform = core_settings::definitions::DefinitionRows::new(state.settings.clone());
    let allowed = ui_type;
    let inputs = reset::Inputs {
        types: &types,
        platform: &platform,
        allowed: &allowed,
    };
    let precondition = |stored: &Record| stale(if_match.as_deref(), stored);
    let run = reset::reset(
        &state.pipeline,
        &mut Tx::PlatformFor(&mut tx, tenant),
        &request,
        &inputs,
        &asked.scope,
        &precondition,
    )
    .await;
    let mut outcome = match run {
        Ok(outcome) => outcome,
        Err(error) => {
            tx.rollback().await?;
            return Err(refused(error));
        }
    };
    let pending = std::mem::take(&mut outcome.pending);
    let receipts = state
        .pipeline
        .emitter()
        .outbox()
        .commit_platform(tx, pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    state.echo(&receipts).await;
    // A platform admin rescuing a tenant outranks "managed by git" (R22), and says so.
    answer(&asked.scope, &outcome, true)
}
