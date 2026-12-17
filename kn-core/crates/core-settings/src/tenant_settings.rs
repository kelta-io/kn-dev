//! Another tenant's settings (kn-dev spec p2/06 → Another tenant's settings, C8; spec p1/04 Q23,
//! spec p1/06 X10; kn-protocol `openapi/core/tenant-settings.yaml`): a platform admin reads and
//! writes a tenant's settings under `/api/admin/tenants/{tenantId}/…`, in that tenant's own
//! `TenantTx`, never the caller's.
//!
//! - The grant is checked before anything else, the body included (`403` `Platform admin
//!   required`); `{tenantId}` names a tenant (`404` `NOT_FOUND`, `source.parameter` `tenantId`);
//!   a `DECOMMISSIONED` tenant is read-only (writes `404`).
//! - Writes take scope `tenant` only (`400` `enum` at `/data/attributes/scope`), run write
//!   checks 2, 3 and 6, go through the write pipeline as `Actor::PlatformAdmin` (`NULL` audit
//!   stamps, history `SYSTEM`) and write one `security` line naming the admin, the target
//!   tenant and the key, never the value.

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_metadata::Actor;
use kn_db::{TenantId, TenantScope};
use kn_jsonapi::{Document, LinkBuilder, QueryParams, Relationship, Rendered, Resource, Source};
use kn_service::{Routes, TenantStatus};
use kn_settings::{Definition, SETTING_VALUES, Scope};
use serde_json::{Value, json};

use crate::api::{
    ApiState, Call, Errors, LIST, NONE, Read, RequestHead, admin_items, attributes, error, errors_of, filters,
    guard_refused, invalid_payload, keys_of, not_found, platform_admin, self_link, unavailable, value_not_found,
};
use crate::service::{StoredValue, Target};

/// The routes on `routes`.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ApiState: FromRef<S>,
{
    routes
        .get_api("/{slug}/api/admin/tenants/{id}/settings", &LIST, list_settings)
        .get_api("/{slug}/api/admin/tenants/{id}/settings/{key}", &NONE, get_setting)
        .get_api("/{slug}/api/admin/tenants/{id}/setting-values", &LIST, list_values)
        .post_api("/{slug}/api/admin/tenants/{id}/setting-values", &NONE, create_value)
        .get_api(
            "/{slug}/api/admin/tenants/{id}/setting-values/{value}",
            &NONE,
            get_value,
        )
        .patch_api(
            "/{slug}/api/admin/tenants/{id}/setting-values/{value}",
            &NONE,
            update_value,
        )
        .delete_api(
            "/{slug}/api/admin/tenants/{id}/setting-values/{value}",
            &NONE,
            delete_value,
        )
}

/// One `security` line per write (spec p1/06 C26): the admin, the target tenant and the key.
fn security(call: &Call, action: &str, tenant: TenantId, key: &str) {
    tracing::info!(
        target: "security",
        action,
        actor_tenant_id = %call.principal.tenant.id().as_uuid(),
        actor_user_id = %call.principal.user_id,
        tenant_id = %tenant.as_uuid(),
        setting = key,
        "platform action"
    );
}

fn tenant_not_found(call: &Call, id: &str) -> Errors {
    call.fail(
        error(StatusCode::NOT_FOUND, "NOT_FOUND", format!("Tenant '{id}' not found"))
            .with_source(Source::Parameter("tenantId".into())),
    )
}

/// The target tenant: its scope, and whether it may be written.
async fn target(state: &ApiState, call: &Call, id: &str, write: bool) -> Result<TenantScope, Errors> {
    let Some(tenants) = &state.tenants else {
        return Err(call.fail(unavailable("Tenants are not available")));
    };
    let tenant = crate::api::stored_id(state, "tenants", id)
        .and_then(|uuid| TenantId::from_uuid(uuid).ok())
        .ok_or_else(|| tenant_not_found(call, id))?;
    match tenants.status(tenant).await {
        Ok(Some((_, TenantStatus::Decommissioned))) if write => Err(tenant_not_found(call, id)),
        Ok(Some((scope, _))) => Ok(scope),
        Ok(None) => Err(tenant_not_found(call, id)),
        Err(error) => {
            tracing::warn!(%error, "read a tenant");
            Err(call.fail(unavailable("The tenant could not be read")))
        }
    }
}

async fn view_of(state: &ApiState, call: &Call, scope: &TenantScope) -> Result<kn_settings::View, Errors> {
    state
        .service
        .settings()
        .tenant(scope.id())
        .await
        .map_err(|e| call.fail(unavailable(format!("settings: {e}"))))
}

async fn list_settings(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    query: QueryParams,
) -> Result<Response, Errors> {
    let call = platform_admin(&state, &head, &slug).await?;
    let scope = target(&state, &call, &id, false).await?;
    let filters = filters(&call, &query, &[("key", "in"), ("category", "eq")])?;
    let keys = keys_of(&filters);
    let categories: Vec<&str> = filters
        .iter()
        .filter(|(f, _, _)| *f == "category")
        .map(|(_, _, v)| *v)
        .collect();
    let view = view_of(&state, &call, &scope).await?;
    let definitions: Vec<&Definition> = view
        .registry()
        .definitions()
        .filter(|d| keys.as_ref().is_none_or(|k| k.contains(&d.key)))
        .filter(|d| categories.iter().all(|c| *c == d.category))
        .collect();
    let items = admin_items(&state, &call, &scope, &view, &definitions, Read::AdminList).await?;
    let link = call.links().path(&["admin", "tenants", id.as_str(), "settings"]);
    call.document(
        StatusCode::OK,
        Document::collection(items).links(self_link(&link, &query)),
    )
}

async fn get_setting(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((slug, id, key)): Path<(String, String, String)>,
) -> Result<Response, Errors> {
    let call = platform_admin(&state, &head, &slug).await?;
    let scope = target(&state, &call, &id, false).await?;
    let view = view_of(&state, &call, &scope).await?;
    let Some(definition) = view.definition(&key) else {
        return Err(call.fail(not_found(&key)));
    };
    let mut items = admin_items(&state, &call, &scope, &view, &[definition], Read::AdminOne).await?;
    call.document(StatusCode::OK, Document::resource(items.pop().unwrap_or(Value::Null)))
}

/// A tenant value as a nested `setting-values` resource, with the relationship `tenant`.
fn value_resource(value: &StoredValue, tenant: &str, links: &LinkBuilder) -> Result<Value, kn_jsonapi::DocumentError> {
    let id = value.id.to_string();
    let mut resource = Resource::new(SETTING_VALUES, id.as_str())
        .attribute("key", json!(value.key))
        .attribute("scope", json!(value.scope.as_str()))
        .attribute("value", value.value.clone());
    for (name, at) in [("createdAt", &value.created_at), ("updatedAt", &value.updated_at)] {
        if let Some(at) = at {
            resource = resource.attribute(name, json!(at));
        }
    }
    resource
        .relationship(
            "tenant",
            Relationship::related(links.path(&["admin", "tenants", tenant])),
        )
        .self_link(links.path(&["admin", "tenants", tenant, SETTING_VALUES, id.as_str()]))
        .build()
}

async fn tenant_values(state: &ApiState, call: &Call, scope: &TenantScope) -> Result<Vec<StoredValue>, Errors> {
    let values = state
        .service
        .values(scope)
        .await
        .map_err(|f| call.fail_all(errors_of(f)))?;
    Ok(values.into_iter().filter(|v| v.scope == Scope::Tenant).collect())
}

async fn list_values(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    query: QueryParams,
) -> Result<Response, Errors> {
    let call = platform_admin(&state, &head, &slug).await?;
    let scope = target(&state, &call, &id, false).await?;
    let keys = keys_of(&filters(&call, &query, &[("key", "")])?);
    let items = tenant_values(&state, &call, &scope)
        .await?
        .iter()
        .filter(|v| keys.as_ref().is_none_or(|k| k.contains(&v.key)))
        .map(|v| call.rendered(value_resource(v, &id, call.links())))
        .collect::<Result<Vec<_>, _>>()?;
    let link = call.links().path(&["admin", "tenants", id.as_str(), SETTING_VALUES]);
    call.document(
        StatusCode::OK,
        Document::collection(items).links(self_link(&link, &query)),
    )
}

/// The target tenant's value `value`; `404` when it is not one of its tenant values.
async fn stored(state: &ApiState, call: &Call, scope: &TenantScope, value: &str) -> Result<StoredValue, Errors> {
    let Some(uuid) = crate::api::stored_id(state, SETTING_VALUES, value) else {
        return Err(call.fail(value_not_found(value)));
    };
    match state.service.value(scope, uuid).await {
        Ok(Some(found)) if found.scope == Scope::Tenant => Ok(found),
        Ok(_) => Err(call.fail(value_not_found(value))),
        Err(failure) => Err(call.fail_all(errors_of(failure))),
    }
}

async fn get_value(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((slug, id, value)): Path<(String, String, String)>,
) -> Result<Response, Errors> {
    let call = platform_admin(&state, &head, &slug).await?;
    let scope = target(&state, &call, &id, false).await?;
    let found = stored(&state, &call, &scope, &value).await?;
    let data = call.rendered(value_resource(&found, &id, call.links()))?;
    call.document(StatusCode::OK, Document::resource(data))
}

/// Write checks 2 (the key exists) and 3 (scope `tenant` is allowed).
fn checks(state: &ApiState, call: &Call, key: &str) -> Result<(), Errors> {
    let view = state.service.settings().platform();
    let Some(definition) = view.definition(key) else {
        return Err(call.fail(not_found(key)));
    };
    crate::service::scope_allowed(definition, Scope::Tenant).map_err(|f| call.fail_all(errors_of(f)))?;
    guard_refused(call, definition)
}

fn actor(call: &Call) -> Actor {
    Actor::PlatformAdmin {
        user_id: call.principal.user_id,
        home_tenant_id: call.principal.tenant.id(),
    }
}

/// The value of `key` the target tenant now stores, as a nested resource.
async fn written(state: &ApiState, call: &Call, scope: &TenantScope, tenant: &str, key: &str) -> Result<Value, Errors> {
    let missing = || call.fail(unavailable("The value was written but could not be read back"));
    let id = state
        .service
        .stored_id(key, &Target::Tenant(scope.clone()))
        .await
        .map_err(|f| call.fail_all(errors_of(f)))?
        .ok_or_else(missing)?;
    let value = state
        .service
        .value(scope, id)
        .await
        .map_err(|f| call.fail_all(errors_of(f)))?
        .ok_or_else(missing)?;
    call.rendered(value_resource(&value, tenant, call.links()))
}

async fn create_value(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    body: Bytes,
) -> Result<Response, Errors> {
    let call = platform_admin(&state, &head, &slug).await?;
    let scope = target(&state, &call, &id, true).await?;
    let mut attributes = attributes(&call, &body, None)?;
    let text = |name: &str| -> Result<Option<String>, Errors> {
        match attributes.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(call.fail(invalid_payload(
                format!("{name} must be a string"),
                &format!("/data/attributes/{name}"),
            ))),
        }
    };
    let key = text("key")?.ok_or_else(|| call.fail(invalid_payload("key is required", "/data/attributes/key")))?;
    let scope_name =
        text("scope")?.ok_or_else(|| call.fail(invalid_payload("scope is required", "/data/attributes/scope")))?;
    if scope_name != Scope::Tenant.as_str() {
        return Err(call.fail(
            error(
                StatusCode::BAD_REQUEST,
                "enum",
                "scope must be tenant: tier and platform values have their own routes",
            )
            .with_source(Source::Pointer("/data/attributes/scope".into())),
        ));
    }
    if let Some(name) = attributes
        .keys()
        .find(|k| !["key", "scope", "value"].contains(&k.as_str()))
    {
        return Err(call.fail(invalid_payload(
            format!("'{name}' is not an attribute of a tenant value"),
            &format!("/data/attributes/{name}"),
        )));
    }
    let Some(value) = attributes.remove("value") else {
        return Err(call.fail(invalid_payload("value is required", "/data/attributes/value")));
    };
    checks(&state, &call, &key)?;
    let target_value = Target::Tenant(scope.clone());
    let existing = state
        .service
        .stored_id(&key, &target_value)
        .await
        .map_err(|f| call.fail_all(errors_of(f)))?;
    if let Some(existing) = existing {
        return Err(call.fail(
            error(
                StatusCode::CONFLICT,
                "CONFLICT",
                format!("Setting '{key}' already has a value at scope 'tenant'; update it instead"),
            )
            .with_meta("id", json!(existing.to_string()))
            .with_meta("setting", json!(key)),
        ));
    }
    state
        .service
        .put(
            &actor(&call),
            Some(&call.request.request_id),
            &key,
            &target_value,
            value,
        )
        .await
        .map_err(|f| call.fail_all(errors_of(f)))?;
    security(&call, "tenant.setting.create", scope.id(), &key);
    let data = written(&state, &call, &scope, &id, &key).await?;
    let location = data["links"]["self"].as_str().unwrap_or_default().to_owned();
    let mut response = call.document(StatusCode::CREATED, Document::resource(data))?;
    if let Ok(location) = HeaderValue::from_str(&location) {
        response.headers_mut().insert(header::LOCATION, location);
    }
    Ok(response)
}

async fn update_value(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((slug, id, value_id)): Path<(String, String, String)>,
    body: Bytes,
) -> Result<Response, Errors> {
    let call = platform_admin(&state, &head, &slug).await?;
    let scope = target(&state, &call, &id, true).await?;
    let mut attributes = attributes(&call, &body, Some(&value_id))?;
    let Some(value) = attributes.remove("value") else {
        return Err(call.fail(invalid_payload("value is required", "/data/attributes/value")));
    };
    if let Some(name) = attributes.keys().next() {
        return Err(call.fail(invalid_payload(
            format!("Only value can change; '{name}' names another value"),
            &format!("/data/attributes/{name}"),
        )));
    }
    let found = stored(&state, &call, &scope, &value_id).await?;
    checks(&state, &call, &found.key)?;
    state
        .service
        .put(
            &actor(&call),
            Some(&call.request.request_id),
            &found.key,
            &Target::Tenant(scope.clone()),
            value,
        )
        .await
        .map_err(|f| call.fail_all(errors_of(f)))?;
    security(&call, "tenant.setting.update", scope.id(), &found.key);
    let data = written(&state, &call, &scope, &id, &found.key).await?;
    call.document(StatusCode::OK, Document::resource(data))
}

async fn delete_value(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((slug, id, value_id)): Path<(String, String, String)>,
) -> Result<Response, Errors> {
    let call = platform_admin(&state, &head, &slug).await?;
    let scope = target(&state, &call, &id, true).await?;
    let found = stored(&state, &call, &scope, &value_id).await?;
    if let Some(definition) = state.service.settings().platform().definition(&found.key) {
        guard_refused(&call, definition)?;
    }
    state
        .service
        .delete(
            &actor(&call),
            Some(&call.request.request_id),
            &found.key,
            &Target::Tenant(scope.clone()),
        )
        .await
        .map_err(|f| call.fail_all(errors_of(f)))?;
    security(&call, "tenant.setting.delete", scope.id(), &found.key);
    Ok(Rendered::no_content().into_response())
}
