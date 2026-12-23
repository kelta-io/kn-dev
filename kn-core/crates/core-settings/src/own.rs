//! A caller's own setting values (kn-dev spec p2/23 → Own writes; kn-protocol
//! `openapi/core/settings.yaml`, `own-setting-value.v1`): a user reads and writes their values of
//! the settings that are `client`, `userEditable` and allow `user` under `/api/me/setting-values`.
//!
//! A value is a personal row (spec p2/22 P1–P8): the server sets the owner and the scope, another
//! user's id answers `404`, and no admin route reaches it. Any key that may not be written here
//! answers `404` as well, so admin keys cannot be probed.

use axum::body::Bytes;
use axum::extract::{FromRef, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use kn_jsonapi::{Document, QueryParams, Resource};
use kn_service::Routes;
use kn_settings::SETTING_VALUES;
use serde_json::{Value, json};

use crate::api::{
    ApiState, Call, Errors, LIST, NONE, RequestHead, actor, attributes, filters, invalid_payload, keys_of,
    not_found_in_body, self_link, signed_in, tenant_view, value_not_found,
};
use crate::authz;
use crate::service::{StoredValue, Target};

/// The routes on `routes`.
pub(crate) fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ApiState: FromRef<S>,
{
    routes
        .get_api("/{slug}/api/me/setting-values", &LIST, list)
        .post_api("/{slug}/api/me/setting-values", &NONE, create)
        .get_api("/{slug}/api/me/setting-values/{id}", &NONE, get)
        .patch_api("/{slug}/api/me/setting-values/{id}", &NONE, update)
        .delete_api("/{slug}/api/me/setting-values/{id}", &NONE, delete)
}

/// An own value as a `setting-values` resource: no scope and no owner.
fn resource(value: &StoredValue, call: &Call) -> Result<Value, kn_jsonapi::DocumentError> {
    let id = call.wire(SETTING_VALUES, value.id);
    let mut resource = Resource::new(SETTING_VALUES, id.as_str())
        .attribute("key", json!(value.key))
        .attribute("value", value.value.clone());
    for (name, at) in [("createdAt", &value.created_at), ("updatedAt", &value.updated_at)] {
        if let Some(at) = at {
            resource = resource.attribute(name, json!(at));
        }
    }
    resource
        .self_link(call.links().path(&["me", SETTING_VALUES, id.as_str()]))
        .build()
}

/// The caller's own values.
async fn values(state: &ApiState, call: &Call) -> Result<Vec<StoredValue>, Errors> {
    state
        .service
        .own_values(&call.principal.tenant, call.principal.user_id)
        .await
        .map_err(|f| call.failure(f))
}

/// The caller's value `id`, of a setting they may still write: `404` otherwise.
async fn own(state: &ApiState, call: &Call, id: &str) -> Result<StoredValue, Errors> {
    let Some(uuid) = call.stored_id(SETTING_VALUES, id) else {
        return Err(call.fail(value_not_found(id)));
    };
    let found = values(state, call).await?.into_iter().find(|v| v.id == uuid);
    let Some(value) = found else {
        return Err(call.fail(value_not_found(id)));
    };
    if writable(state, call, &value.key).await? {
        Ok(value)
    } else {
        Err(call.fail(value_not_found(id)))
    }
}

/// Whether the caller may store a value of `key` (write check 2).
async fn writable(state: &ApiState, call: &Call, key: &str) -> Result<bool, Errors> {
    let view = tenant_view(state, call).await?;
    Ok(view.definition(key).is_some_and(authz::me_writes))
}

/// The value a body carries. `allowed` names the other attributes it may send.
fn value_of(call: &Call, mut sent: serde_json::Map<String, Value>, allowed: &[&str]) -> Result<Value, Errors> {
    let Some(value) = sent.remove("value") else {
        return Err(call.fail(invalid_payload("value is required", "/data/attributes/value")));
    };
    match sent.keys().find(|name| !allowed.contains(&name.as_str())) {
        Some(name) => Err(call.fail(invalid_payload(
            format!("'{name}' cannot be written here"),
            &format!("/data/attributes/{name}"),
        ))),
        None => Ok(value),
    }
}

async fn list(
    State(state): State<ApiState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, Errors> {
    let call = signed_in(&state, &head, &slug).await?;
    let keys = keys_of(&filters(&call, &query, &[("key", "")])?);
    let view = tenant_view(&state, &call).await?;
    let items = values(&state, &call)
        .await?
        .iter()
        .filter(|v| view.definition(&v.key).is_some_and(authz::me_writes))
        .filter(|v| keys.as_ref().is_none_or(|k| k.contains(&v.key)))
        .map(|v| call.rendered(resource(v, &call)))
        .collect::<Result<Vec<_>, _>>()?;
    let link = call.links().path(&["me", SETTING_VALUES]);
    call.document(
        StatusCode::OK,
        Document::collection(items).links(self_link(&link, &query)),
    )
}

async fn get(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, Errors> {
    let call = signed_in(&state, &head, &slug).await?;
    let value = own(&state, &call, &id).await?;
    let data = call.rendered(resource(&value, &call))?;
    call.document(StatusCode::OK, Document::resource(data))
}

async fn create(
    State(state): State<ApiState>,
    head: RequestHead,
    Path(slug): Path<String>,
    body: Bytes,
) -> Result<Response, Errors> {
    let call = signed_in(&state, &head, &slug).await?;
    let sent = attributes(&call, &body, None)?;
    let key = match sent.get("key") {
        Some(Value::String(key)) => key.clone(),
        Some(_) => return Err(call.fail(invalid_payload("key must be a string", "/data/attributes/key"))),
        None => return Err(call.fail(invalid_payload("key is required", "/data/attributes/key"))),
    };
    let value = value_of(&call, sent, &["key"])?;
    if !writable(&state, &call, &key).await? {
        return Err(call.fail(not_found_in_body(&key)));
    }
    let actor = own_actor(&call);
    let stored = state
        .service
        .with_user_authorization(call.authorization.clone())
        .create_own(
            &actor,
            Some(&call.request.request_id),
            &call.principal.tenant,
            call.principal.user_id,
            &key,
            value,
        )
        .await
        .map_err(|f| call.failure(f))?;
    let data = call.rendered(resource(&stored, &call))?;
    let location = data["links"]["self"].as_str().unwrap_or_default().to_owned();
    let mut response = call.document(StatusCode::CREATED, Document::resource(data))?;
    if let Ok(location) = HeaderValue::from_str(&location) {
        response.headers_mut().insert(header::LOCATION, location);
    }
    Ok(response)
}

async fn update(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    body: Bytes,
) -> Result<Response, Errors> {
    let call = signed_in(&state, &head, &slug).await?;
    let sent = attributes(&call, &body, Some(&id))?;
    let value = value_of(&call, sent, &[])?;
    let stored = own(&state, &call, &id).await?;
    let actor = own_actor(&call);
    let stored = state
        .service
        .with_user_authorization(call.authorization.clone())
        .update_own(
            &actor,
            Some(&call.request.request_id),
            &call.principal.tenant,
            call.principal.user_id,
            stored.id,
            value,
        )
        .await
        .map_err(|f| call.failure(f))?;
    let data = call.rendered(resource(&stored, &call))?;
    call.document(StatusCode::OK, Document::resource(data))
}

async fn delete(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, Errors> {
    let call = signed_in(&state, &head, &slug).await?;
    let stored = own(&state, &call, &id).await?;
    let actor = own_actor(&call);
    state
        .service
        .with_user_authorization(call.authorization.clone())
        .delete_own(
            &actor,
            Some(&call.request.request_id),
            &call.principal.tenant,
            call.principal.user_id,
            stored.id,
        )
        .await
        .map_err(|f| call.failure(f))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn own_actor(call: &Call) -> core_metadata::Actor {
    actor(&call.principal, &Target::Tenant(call.principal.tenant.clone()))
}
