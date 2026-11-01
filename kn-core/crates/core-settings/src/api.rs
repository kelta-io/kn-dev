//! The settings read and write API (spec p1/04 → Read and write API contract; kn-protocol
//! `openapi/core/settings.yaml`). The caller comes from a [`PrincipalSource`] (core-authz's, spec
//! p1/06). The routes sit under the edge's `/{slug}` prefix, which the assertion binds.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{FromRef, FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use core_metadata::{Actor, FieldError};
use futures::future::BoxFuture;
use kn_service::Routes;
use kn_settings::{Definition, Scope, SourceDoc, View};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::authz::{self, Level, Principal, VIEW_SETUP};
use crate::service::{SettingsFailure, SettingsService, Target};

/// The JSON:API media type.
pub const JSON_API: &str = "application/vnd.api+json";

/// The request id header a caller may send; otherwise one is made.
pub const REQUEST_ID_HEADER: &str = "x-request-id";

/// Who is calling. Core's implementation (core-authz, spec p1/06 → Caller identity contract)
/// verifies the request's assertion and reads the principal.
pub trait PrincipalSource: Send + Sync + 'static {
    /// The signed-in caller of a request, or why it is refused.
    fn principal<'a>(&'a self, head: &'a RequestHead) -> BoxFuture<'a, Result<Principal, Refusal>>;
}

/// The parts of a request a [`PrincipalSource`] reads: the assertion binds the method and the
/// path and query as the edge forwarded them (`/<slug>/api/…`).
#[derive(Clone, Debug)]
pub struct RequestHead {
    /// The method.
    pub method: Method,
    /// The target, before any prefix is removed.
    pub uri: Uri,
    /// The headers.
    pub headers: HeaderMap,
}

impl<S: Send + Sync> FromRequestParts<S> for RequestHead {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(Self {
            method: parts.method.clone(),
            uri: parts.uri.clone(),
            headers: parts.headers.clone(),
        })
    }
}

/// Why a request has no caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// `401 UNAUTHORIZED`: no valid assertion, a `tid` of another tenant, no signed-in user, or a
    /// user who is missing or not `ACTIVE`.
    Unauthorized,
    /// `404 TENANT_NOT_FOUND`: the URL's slug names no routable tenant.
    TenantNotFound(String),
    /// `503`: the caller could not be read (the cause is logged, never sent).
    Unavailable(String),
}

/// The handlers' state.
#[derive(Clone)]
pub struct ApiState {
    service: SettingsService,
    principals: Arc<dyn PrincipalSource>,
}

impl ApiState {
    /// Serves `service` to the callers `principals` resolves.
    pub fn new(service: SettingsService, principals: Arc<dyn PrincipalSource>) -> Self {
        Self { service, principals }
    }
}

/// The settings routes on `routes` (core's router state gives an [`ApiState`]).
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ApiState: FromRef<S>,
{
    routes
        .get("/{slug}/api/me/settings", list_me)
        .get("/{slug}/api/me/settings/{key}", get_me)
        .get("/{slug}/api/admin/settings", list_admin)
        .get("/{slug}/api/admin/settings/{key}", get_admin)
        .put("/{slug}/api/admin/settings/{key}/tenant", put_tenant)
        .delete("/{slug}/api/admin/settings/{key}/tenant", delete_tenant)
        .put("/{slug}/api/admin/settings/{key}/tiers/{tier}", put_tier)
        .delete("/{slug}/api/admin/settings/{key}/tiers/{tier}", delete_tier)
        .put("/{slug}/api/admin/settings/{key}/platform", put_platform)
        .delete("/{slug}/api/admin/settings/{key}/platform", delete_platform)
}

/// The settings routes alone, with `state`.
pub fn routes(state: ApiState) -> Routes {
    add(Routes::<ApiState>::new()).with_state(state)
}

/// One JSON:API error.
#[derive(Clone, Debug)]
pub struct ApiError {
    status: StatusCode,
    code: String,
    title: &'static str,
    detail: String,
    source: Option<(&'static str, String)>,
    setting: Option<String>,
}

impl ApiError {
    fn new(status: StatusCode, code: &str, title: &'static str, detail: impl Into<String>) -> Self {
        Self {
            status,
            code: code.to_owned(),
            title,
            detail: detail.into(),
            source: None,
            setting: None,
        }
    }

    fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "Unauthorized",
            "Sign in first",
        )
    }

    fn tenant_not_found(slug: &str) -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "TENANT_NOT_FOUND",
            "Not Found",
            format!("Tenant not found: {slug}"),
        )
    }

    fn forbidden() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "Forbidden",
            "You do not have permission for this setting",
        )
    }

    fn not_found(key: &str) -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "Not Found",
            format!("Setting '{key}' not found"),
        )
        .parameter("key", key)
    }

    fn invalid_payload(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", "Bad Request", detail)
    }

    fn unavailable(detail: impl Into<String>) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "SERVICE_UNAVAILABLE",
            "Service Unavailable",
            detail,
        )
    }

    fn parameter(mut self, name: &'static str, _value: &str) -> Self {
        self.source = Some(("parameter", name.to_owned()));
        self
    }

    fn pointer(mut self, pointer: String) -> Self {
        self.source = Some(("pointer", pointer));
        self
    }

    fn setting(mut self, key: &str) -> Self {
        self.setting = Some(key.to_owned());
        self
    }

    fn to_json(&self, request_id: &str) -> Value {
        let mut meta = Map::new();
        meta.insert("requestId".into(), json!(request_id));
        if let Some(key) = &self.setting {
            meta.insert("setting".into(), json!(key));
        }
        let mut error = json!({
            "status": self.status.as_u16().to_string(),
            "code": self.code,
            "title": self.title,
            "detail": self.detail,
            "meta": meta,
        });
        if let Some((kind, value)) = &self.source {
            error["source"] = json!({ *kind: value });
        }
        error
    }
}

/// The errors of a request, rendered once with its request id.
#[derive(Debug)]
pub struct Errors(Vec<ApiError>, String);

impl IntoResponse for Errors {
    fn into_response(self) -> Response {
        let Errors(errors, request_id) = self;
        let status = errors.first().map_or(StatusCode::INTERNAL_SERVER_ERROR, |e| e.status);
        let body = json!({ "errors": errors.iter().map(|e| e.to_json(&request_id)).collect::<Vec<_>>() });
        document(status, &body)
    }
}

fn document(status: StatusCode, body: &Value) -> Response {
    let mut response = (status, body.to_string()).into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(JSON_API));
    response
}

/// The API errors of a refused write.
pub fn errors_of(failure: SettingsFailure) -> Vec<ApiError> {
    match failure {
        SettingsFailure::NotFound(key) => vec![ApiError::not_found(&key)],
        SettingsFailure::ScopeNotAllowed { key, scope } => vec![
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "SCOPE_NOT_ALLOWED",
                "Bad Request",
                format!("Setting '{key}' cannot hold a value at scope '{scope}'"),
            )
            .parameter("scope", scope)
            .setting(&key),
        ],
        SettingsFailure::UnknownTier { key, code } => vec![
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "enum",
                "Validation Error",
                format!("{code} names no tier"),
            )
            .parameter("tier", &code)
            .setting(&key),
        ],
        SettingsFailure::Invalid { key, violations } => violations
            .into_iter()
            .map(|v| {
                ApiError::new(StatusCode::BAD_REQUEST, v.code, "Validation Error", v.message)
                    .pointer(format!("/data/attributes/value{}", v.path))
                    .setting(&key)
            })
            .collect(),
        SettingsFailure::Refused(errors) => errors.iter().map(field_error).collect(),
        SettingsFailure::Forbidden(detail) => {
            vec![ApiError::new(StatusCode::FORBIDDEN, "FORBIDDEN", "Forbidden", detail)]
        }
        SettingsFailure::Unavailable(message) => {
            tracing::warn!(%message, "settings unavailable");
            vec![ApiError::unavailable("Settings are not available; try again")]
        }
    }
}

fn field_error(error: &FieldError) -> ApiError {
    let mut api = ApiError::new(
        StatusCode::BAD_REQUEST,
        error.code(),
        "Validation Error",
        error.message.clone(),
    )
    .pointer(error.pointer());
    if let Some(key) = error.meta.get("setting").and_then(Value::as_str) {
        api = api.setting(key);
    }
    api
}

struct Call {
    request_id: String,
    principal: Principal,
}

impl Call {
    fn fail(&self, error: ApiError) -> Errors {
        Errors(vec![error], self.request_id.clone())
    }

    fn fail_all(&self, errors: Vec<ApiError>) -> Errors {
        Errors(errors, self.request_id.clone())
    }
}

fn request_id(headers: &HeaderMap) -> String {
    headers
        .get(REQUEST_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.is_empty() && v.len() <= 200)
        .map_or_else(|| Uuid::now_v7().to_string(), str::to_owned)
}

/// Check 1: signed in.
async fn signed_in(state: &ApiState, head: &RequestHead) -> Result<Call, Errors> {
    let request_id = request_id(&head.headers);
    match state.principals.principal(head).await {
        Ok(principal) => Ok(Call { request_id, principal }),
        Err(Refusal::Unauthorized) => Err(Errors(vec![ApiError::unauthorized()], request_id)),
        Err(Refusal::TenantNotFound(slug)) => Err(Errors(vec![ApiError::tenant_not_found(&slug)], request_id)),
        Err(Refusal::Unavailable(cause)) => {
            tracing::error!(%cause, "read the caller");
            Err(Errors(
                vec![ApiError::unavailable("The caller could not be read")],
                request_id,
            ))
        }
    }
}

/// `/api/admin/**`: never a portal user (R13).
async fn admin(state: &ApiState, head: &RequestHead) -> Result<Call, Errors> {
    let call = signed_in(state, head).await?;
    if call.principal.portal {
        return Err(call.fail(ApiError::forbidden()));
    }
    Ok(call)
}

async fn tenant_view(state: &ApiState, call: &Call) -> Result<View, Errors> {
    state
        .service
        .settings()
        .tenant(call.principal.tenant.id())
        .await
        .map_err(|e| call.fail(ApiError::unavailable(format!("settings: {e}"))))
}

fn definition_doc(definition: &Definition) -> Value {
    let mut doc = serde_json::to_value(definition).unwrap_or(Value::Null);
    if let Some(object) = doc.as_object_mut() {
        object.remove("key");
    }
    doc
}

/// What an item carries besides `key`, `value` and `source`.
#[derive(Clone, Copy)]
struct Shape {
    definition: bool,
    chain: bool,
}

fn item(view: &View, definition: &Definition, shape: Shape) -> Value {
    let key = &definition.key;
    let (value, source) = match view.effective(key) {
        Ok(effective) => (effective.value.clone(), SourceDoc::from(effective.source)),
        Err(_) => (
            definition.default.clone(),
            SourceDoc {
                scope: "default",
                scope_id: None,
            },
        ),
    };
    let mut attributes = json!({ "key": key, "value": value, "source": source });
    if shape.chain
        && let Ok(chain) = view.chain(key)
    {
        attributes["chain"] = json!(chain);
    }
    if shape.definition {
        attributes["definition"] = definition_doc(definition);
    }
    json!({ "type": "effective-settings", "id": key, "attributes": attributes })
}

fn one(call: &Call, data: Value) -> Response {
    document(
        StatusCode::OK,
        &json!({ "data": data, "meta": { "requestId": call.request_id } }),
    )
}

fn keys_filter(query: &HashMap<String, String>) -> Option<BTreeSet<String>> {
    query.get("filter[key][in]").map(|keys| {
        keys.split(',')
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(str::to_owned)
            .collect()
    })
}

async fn list_me(
    State(state): State<ApiState>,
    head: RequestHead,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, Errors> {
    let call = signed_in(&state, &head).await?;
    let view = tenant_view(&state, &call).await?;
    let keys = keys_filter(&query);
    let shape = Shape {
        definition: false,
        chain: false,
    };
    let items: Vec<Value> = view
        .registry()
        .definitions()
        .filter(|d| authz::me_sees(d))
        .filter(|d| keys.as_ref().is_none_or(|k| k.contains(&d.key)))
        .map(|d| item(&view, d, shape))
        .collect();
    Ok(one(&call, Value::Array(items)))
}

async fn get_me(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((_, key)): Path<(String, String)>,
) -> Result<Response, Errors> {
    let call = signed_in(&state, &head).await?;
    let view = tenant_view(&state, &call).await?;
    match view.definition(&key).filter(|d| authz::me_sees(d)) {
        Some(definition) => {
            let shape = Shape {
                definition: false,
                chain: false,
            };
            Ok(one(&call, item(&view, definition, shape)))
        }
        None => Err(call.fail(ApiError::not_found(&key))),
    }
}

async fn list_admin(
    State(state): State<ApiState>,
    head: RequestHead,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, Errors> {
    let call = admin(&state, &head).await?;
    if !call.principal.has(VIEW_SETUP) {
        return Err(call.fail(ApiError::forbidden()));
    }
    let view = tenant_view(&state, &call).await?;
    let keys = keys_filter(&query);
    let category = query.get("filter[category][eq]");
    let shape = Shape {
        definition: true,
        chain: false,
    };
    let items: Vec<Value> = view
        .registry()
        .definitions()
        .filter(|d| authz::admin_sees(&call.principal, d))
        .filter(|d| keys.as_ref().is_none_or(|k| k.contains(&d.key)))
        .filter(|d| category.is_none_or(|c| *c == d.category))
        .map(|d| item(&view, d, shape))
        .collect();
    Ok(one(&call, Value::Array(items)))
}

/// The admin read of `key`: the setting with its chain and definition.
async fn admin_read(state: &ApiState, call: &Call, key: &str) -> Result<Response, Errors> {
    let view = tenant_view(state, call).await?;
    match view.definition(key).filter(|d| authz::admin_sees(&call.principal, d)) {
        Some(definition) => {
            let shape = Shape {
                definition: true,
                chain: true,
            };
            Ok(one(call, item(&view, definition, shape)))
        }
        None => Err(call.fail(ApiError::not_found(key))),
    }
}

async fn get_admin(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((_, key)): Path<(String, String)>,
) -> Result<Response, Errors> {
    let call = admin(&state, &head).await?;
    if !call.principal.has(VIEW_SETUP) {
        return Err(call.fail(ApiError::forbidden()));
    }
    admin_read(&state, &call, &key).await
}

/// Write checks 1 to 5, in order; then the body is read.
async fn write_checks(
    state: &ApiState,
    head: &RequestHead,
    key: &str,
    level: Level,
    tier: Option<&str>,
) -> Result<(Call, Target), Errors> {
    let call = admin(state, head).await?;
    let view = state.service.settings().platform();
    // 2. The key exists (and the caller may see it).
    let Some(definition) = view.definition(key).filter(|d| authz::admin_sees(&call.principal, d)) else {
        return Err(call.fail(ApiError::not_found(key)));
    };
    // 3. The scope is allowed.
    let scope = match level {
        Level::Tenant => Scope::Tenant,
        Level::Tier => Scope::Tier,
        Level::Platform => Scope::Platform,
    };
    if let Err(failure) = crate::service::scope_allowed(definition, scope) {
        return Err(call.fail_all(errors_of(failure)));
    }
    // 4. The permission.
    if !authz::may_write(&call.principal, definition, level) {
        return Err(call.fail(ApiError::forbidden()));
    }
    // 5. The scope id exists.
    let target = match (level, tier) {
        (Level::Tier, Some(code)) => match state.service.tier(key, code) {
            Ok(tier) => Target::Tier(tier.code),
            Err(failure) => return Err(call.fail_all(errors_of(failure))),
        },
        (Level::Tenant, _) => Target::Tenant(call.principal.tenant.clone()),
        _ => Target::Platform,
    };
    Ok((call, target))
}

fn actor(principal: &Principal, target: &Target) -> Actor {
    match target {
        Target::Tenant(_) => Actor::User {
            tenant_id: principal.tenant.id(),
            user_id: principal.user_id,
        },
        _ => Actor::PlatformAdmin {
            user_id: principal.user_id,
            home_tenant_id: principal.tenant.id(),
        },
    }
}

/// The value of a write body `{"data": {"type": "setting-values", "attributes": {"value": …}}}`,
/// or what is wrong with it.
fn body_value(body: &Bytes) -> Result<Value, String> {
    let document: Value = serde_json::from_slice(body).map_err(|e| format!("not JSON: {e}"))?;
    let data = document.get("data").ok_or("the body needs data")?;
    if data.get("type").and_then(Value::as_str) != Some(kn_settings::SETTING_VALUES) {
        return Err("data.type must be setting-values".to_owned());
    }
    data.get("attributes")
        .and_then(|a| a.get("value"))
        .cloned()
        .ok_or_else(|| "the body needs data.attributes.value".to_owned())
}

async fn put(
    state: ApiState,
    head: RequestHead,
    key: String,
    level: Level,
    tier: Option<String>,
    body: Bytes,
) -> Result<Response, Errors> {
    let (call, target) = write_checks(&state, &head, &key, level, tier.as_deref()).await?;
    let value = body_value(&body).map_err(|e| call.fail(ApiError::invalid_payload(e)))?;
    let actor = actor(&call.principal, &target);
    state
        .service
        .put(&actor, Some(&call.request_id), &key, &target, value)
        .await
        .map_err(|f| call.fail_all(errors_of(f)))?;
    admin_read(&state, &call, &key).await
}

async fn delete(
    state: ApiState,
    head: RequestHead,
    key: String,
    level: Level,
    tier: Option<String>,
) -> Result<Response, Errors> {
    let (call, target) = write_checks(&state, &head, &key, level, tier.as_deref()).await?;
    let actor = actor(&call.principal, &target);
    state
        .service
        .delete(&actor, Some(&call.request_id), &key, &target)
        .await
        .map_err(|f| call.fail_all(errors_of(f)))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn put_tenant(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((_, key)): Path<(String, String)>,
    body: Bytes,
) -> Result<Response, Errors> {
    put(state, head, key, Level::Tenant, None, body).await
}

async fn delete_tenant(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((_, key)): Path<(String, String)>,
) -> Result<Response, Errors> {
    delete(state, head, key, Level::Tenant, None).await
}

async fn put_tier(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((_, key, tier)): Path<(String, String, String)>,
    body: Bytes,
) -> Result<Response, Errors> {
    put(state, head, key, Level::Tier, Some(tier), body).await
}

async fn delete_tier(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((_, key, tier)): Path<(String, String, String)>,
) -> Result<Response, Errors> {
    delete(state, head, key, Level::Tier, Some(tier)).await
}

async fn put_platform(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((_, key)): Path<(String, String)>,
    body: Bytes,
) -> Result<Response, Errors> {
    put(state, head, key, Level::Platform, None, body).await
}

async fn delete_platform(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((_, key)): Path<(String, String)>,
) -> Result<Response, Errors> {
    delete(state, head, key, Level::Platform, None).await
}
