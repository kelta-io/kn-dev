//! The settings read and write API (spec p1/04 → Read and write API contract; spec p2/40 →
//! Settings; kn-protocol `openapi/core/settings.yaml`). Reads serve `effective-settings`; writes
//! are the `setting-values` resource API under `/api/admin/setting-values`, and a caller's own
//! values under `/api/me/setting-values` ([`crate::own`]). Every route is
//! negotiated by kn-jsonapi (`406`, `415`, query admission) before its handler runs. The caller
//! comes from a [`PrincipalSource`] (core-authz's, spec p1/06). The routes sit under the edge's
//! `/{slug}` prefix, which the assertion binds.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{FromRef, FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use core_metadata::{Actor, FieldError};
use core_model::{Prefixes, SystemCollectionRegistry};
use futures::future::BoxFuture;
use kn_jsonapi::{
    Document, ErrorMeta, ErrorObject, INVALID_QUERY, Identifier, LinkBuilder, Policy, QueryParams, Relationship,
    Rendered, Resource, Source,
};
use kn_service::Routes;
use kn_service::assertion::Amr;
use kn_settings::{Definition, SETTING_VALUES, Scope, SourceDoc, View};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use kn_db::TenantScope;

use crate::authz::{self, Level, Principal, VIEW_SETUP};
use crate::hooks::{NODE_FIELD, PROFILE_FIELD};
use crate::layers::TenantScopes;
use crate::node_admin::NodeAdmin;
use crate::quota::Quotas;
use crate::service::{SettingsFailure, SettingsService, StoredValue, Target};

/// The resource type of a value's profile.
pub(crate) const PROFILES: &str = "profiles";

/// The resource type of a value's org node (kn-dev spec p9/08 R3).
pub(crate) const ORG_NODES: &str = "org-nodes";

/// Where a write names a value's org node (kn-dev spec p9/08 R3).
const NODE_POINTER: &str = "/data/relationships/orgNodeId";

/// Where a write names a value's profile (spec p2/40 D6).
const PROFILE_POINTER: &str = "/data/relationships/profileId";

/// The code of a change that needs a signed-in session (spec p2/31 R49).
pub const DESTRUCTIVE_NEEDS_SESSION: &str = "DESTRUCTIVE_NEEDS_SESSION";

/// The JSON:API media type.
pub const JSON_API: &str = kn_jsonapi::MEDIA_TYPE;

/// The request id header a caller may send; otherwise one is made.
pub const REQUEST_ID_HEADER: &str = "x-request-id";

/// Who is calling. Core's implementation (core-authz, spec p1/06 → Caller identity contract)
/// verifies the request's assertion and reads the principal.
pub trait PrincipalSource: Send + Sync + 'static {
    /// The signed-in caller of a request, or why it is refused.
    fn principal<'a>(&'a self, head: &'a RequestHead) -> BoxFuture<'a, Result<Principal, Refusal>>;

    /// Verified caller plus request-local write evidence. Existing framework sources retain
    /// their explicit principal contract; production core supplies evidence at its gate.
    fn authenticated<'a>(&'a self, head: &'a RequestHead) -> BoxFuture<'a, Result<Authenticated, Refusal>> {
        Box::pin(async move {
            Ok(Authenticated {
                principal: self.principal(head).await?,
                authorization: None,
                amr: None,
            })
        })
    }
}

/// Typed authentication result; evidence is neither serialized nor supplied by a request body.
pub struct Authenticated {
    /// The settings API's verified principal.
    pub principal: Principal,
    /// Immutable authorization evidence for this request's pipeline clone.
    pub authorization: Option<Arc<dyn core_metadata::UserAuthorization>>,
    /// How the caller signed in, from the verified assertion.
    pub amr: Option<Amr>,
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
    /// `401 UNAUTHORIZED` of an assertion with no user: the edge's body (spec p2/25 C11).
    NoCredential,
    /// `404 TENANT_NOT_FOUND`: the URL's slug names no routable tenant.
    TenantNotFound(String),
    /// `503`: the caller could not be read (the cause is logged, never sent).
    Unavailable(String),
    /// `403 FORBIDDEN`: a delegated request whose install, principal or delegation profile does
    /// not hold (kn-dev spec p5/01 C11): it fails closed.
    Forbidden,
    /// `403 ORG_NODE_NOT_ENFORCED`: a caller bound to a node other than the tenant's root on a
    /// route that does not scope to a node yet (kn-dev spec p9/03 R35).
    OrgNodeNotEnforced,
}

/// The handlers' state.
#[derive(Clone)]
pub struct ApiState {
    pub(crate) service: SettingsService,
    pub(crate) principals: Arc<dyn PrincipalSource>,
    pub(crate) quotas: Option<Quotas>,
    pub(crate) tenants: Option<Arc<dyn TenantScopes>>,
}

impl ApiState {
    /// Serves `service` to the callers `principals` resolves.
    pub fn new(service: SettingsService, principals: Arc<dyn PrincipalSource>) -> Self {
        Self {
            service,
            principals,
            quotas: None,
            tenants: None,
        }
    }

    /// Adds `meta.usage` to the quotas of admin reads (spec p2/06 → Reads with usage).
    #[must_use]
    pub fn with_quotas(mut self, quotas: Quotas) -> Self {
        self.quotas = Some(quotas);
        self
    }

    /// The tenants the platform tenant settings routes find (spec p2/06 → Another tenant's
    /// settings); without it they answer `503`.
    #[must_use]
    pub fn with_tenants(mut self, tenants: Arc<dyn TenantScopes>) -> Self {
        self.tenants = Some(tenants);
        self
    }

    /// The usage of each quota among `keys` for `tenant`, by key (spec p2/06 → Reads with
    /// usage): one count per quota, in one `TenantTx`. A failing count leaves its quota out.
    pub(crate) async fn usages<'k>(
        &self,
        tenant: &TenantScope,
        keys: impl Iterator<Item = &'k str>,
    ) -> HashMap<String, Value> {
        let mut found = HashMap::new();
        let Some(quotas) = &self.quotas else {
            return found;
        };
        let catalog = quotas.catalog();
        let wanted: Vec<&crate::quota::Quota> = keys.filter_map(|k| catalog.get(k)).collect();
        if wanted.is_empty() {
            return found;
        }
        let mut tx = match self
            .service
            .db()
            .begin_tenant(tenant, kn_db::NodeBinding::root("core-settings:api"))
            .await
        {
            Ok(tx) => tx,
            Err(error) => {
                tracing::warn!(%error, "quota usage unreadable");
                return found;
            }
        };
        let now = jiff::Timestamp::now();
        for quota in wanted {
            match crate::quota::usage(&mut tx, self.service.pipeline().registry(), quotas.owned(), quota, now).await {
                Ok(usage) => {
                    found.insert(quota.key.clone(), usage);
                }
                Err(error) => tracing::warn!(%error, key = quota.key, "quota usage unreadable"),
            }
        }
        if let Err(error) = tx.rollback().await {
            tracing::warn!(%error, "quota usage read");
        }
        found
    }
}

/// `GET` lists: `filter[…]` only (each list names the filters it reads).
pub(crate) const LIST: Policy = Policy::new().filter();
/// One resource, and every write: no query parameter.
pub(crate) const NONE: Policy = Policy::NONE;
/// `/api/admin/settings/{key}`: `profileId` previews a profile (spec p2/23).
const PREVIEW: Policy = Policy::new().params(&[PROFILE_FIELD, NODE_FIELD]);

/// The settings routes on `routes` (core's router state gives an [`ApiState`]).
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    ApiState: FromRef<S>,
{
    let routes = routes
        .get_api("/{slug}/api/me/settings", &LIST, list_me)
        .get_api("/{slug}/api/me/settings/{key}", &NONE, get_me)
        .get_api("/{slug}/api/admin/settings", &LIST, list_admin)
        .get_api("/{slug}/api/admin/settings/{key}", &PREVIEW, get_admin)
        .get_api("/{slug}/api/admin/setting-values", &LIST, list_values)
        .post_api("/{slug}/api/admin/setting-values", &NONE, create_value)
        .get_api("/{slug}/api/admin/setting-values/{id}", &NONE, get_value)
        .patch_api("/{slug}/api/admin/setting-values/{id}", &NONE, update_value)
        .delete_api("/{slug}/api/admin/setting-values/{id}", &NONE, delete_value);
    let routes = crate::node_admin::add(crate::own::add(crate::tiers::add(routes)));
    crate::tenant_settings::add(routes)
}

/// The settings routes alone, with `state`.
pub fn routes(state: ApiState) -> Routes {
    add(Routes::<ApiState>::new()).with_state(state)
}

pub(crate) fn error(status: StatusCode, code: &str, detail: impl Into<String>) -> ErrorObject {
    ErrorObject::new(status, code, detail)
}

pub(crate) fn unauthorized() -> ErrorObject {
    error(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "Sign in first")
}

pub(crate) fn forbidden() -> ErrorObject {
    error(StatusCode::FORBIDDEN, "FORBIDDEN", authz::FORBIDDEN_DETAIL)
}

/// A guard setting written by a platform admin on anything but a signed-in session (spec p2/31
/// R49; a PAT, a service principal's token (spec p4/02 C18) or a caller whose method is unknown):
/// break-glass needs a session. The routes that write as `Actor::PlatformAdmin` run this
/// themselves, since that actor passes the access hook.
pub(crate) fn guard_refused(call: &Call, definition: &Definition) -> Result<(), Errors> {
    if definition.guard && call.amr != Some(Amr::Oidc) {
        return Err(call.fail(error(
            StatusCode::FORBIDDEN,
            DESTRUCTIVE_NEEDS_SESSION,
            format!("Setting '{}' needs a signed-in session", definition.key),
        )));
    }
    Ok(())
}

/// The title of a constraint a value breaks (spec p1/04 → Errors: one renderer with the records').
const VALIDATION_ERROR: &str = "Validation Error";

/// A key in the request path that names no setting (spec p1/04 C3: `source.parameter` is `key`).
pub(crate) fn not_found(key: &str) -> ErrorObject {
    error(StatusCode::NOT_FOUND, "NOT_FOUND", format!("Setting '{key}' not found"))
        .with_source(Source::Parameter("key".into()))
}

/// A key in a write's body that names no setting (spec p2/40 → Settings: the body's pointer).
pub(crate) fn not_found_in_body(key: &str) -> ErrorObject {
    error(StatusCode::NOT_FOUND, "NOT_FOUND", format!("Setting '{key}' not found"))
        .with_source(Source::Pointer("/data/attributes/key".into()))
}

pub(crate) fn value_not_found(id: &str) -> ErrorObject {
    error(
        StatusCode::NOT_FOUND,
        "NOT_FOUND",
        format!("Setting value '{id}' not found"),
    )
}

pub(crate) fn invalid_payload(detail: impl Into<String>, pointer: &str) -> ErrorObject {
    error(StatusCode::BAD_REQUEST, "INVALID_PAYLOAD", detail).with_source(Source::Pointer(pointer.to_owned()))
}

pub(crate) fn unavailable(detail: impl Into<String>) -> ErrorObject {
    error(StatusCode::SERVICE_UNAVAILABLE, "SERVICE_UNAVAILABLE", detail)
}

pub(crate) fn internal() -> ErrorObject {
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "INTERNAL_ERROR",
        "An unexpected error occurred",
    )
}

/// The errors of a refused write.
fn errors_of(prefixes: &Prefixes, failure: SettingsFailure) -> Vec<ErrorObject> {
    let wire = |collection: &str, id: Uuid| prefixes.wire(collection, &id.to_string());
    let setting = |e: ErrorObject, key: &str| e.with_meta("setting", json!(key));
    match failure {
        SettingsFailure::NotFound(key) => vec![not_found_in_body(&key)],
        SettingsFailure::ScopeNotAllowed { key, scope } => vec![setting(
            error(
                StatusCode::BAD_REQUEST,
                "SCOPE_NOT_ALLOWED",
                format!("Setting '{key}' cannot hold a value at scope '{scope}'"),
            )
            .with_source(Source::Pointer("/data/attributes/scope".into())),
            &key,
        )],
        SettingsFailure::UnknownTier { key, code } => vec![setting(
            error(StatusCode::BAD_REQUEST, "enum", format!("{code} names no tier"))
                .with_title(VALIDATION_ERROR)
                .with_source(Source::Pointer("/data/attributes/tier".into())),
            &key,
        )],
        SettingsFailure::UnknownOrgNode { key, id } => vec![setting(
            error(
                StatusCode::BAD_REQUEST,
                "enum",
                format!("{} names no org node", wire(ORG_NODES, id)),
            )
            .with_title(VALIDATION_ERROR)
            .with_source(Source::Pointer(NODE_POINTER.into())),
            &key,
        )],
        SettingsFailure::OrgNodeIsRoot { key } => vec![setting(
            error(
                StatusCode::BAD_REQUEST,
                crate::hooks::ORG_NODE_IS_ROOT,
                "The root's values are the tenant values: write it at scope tenant",
            )
            .with_title(VALIDATION_ERROR)
            .with_source(Source::Pointer(NODE_POINTER.into())),
            &key,
        )],
        SettingsFailure::UnknownProfile { key, id } => vec![setting(
            error(
                StatusCode::BAD_REQUEST,
                "enum",
                format!("{} names no profile", wire(PROFILES, id)),
            )
            .with_title(VALIDATION_ERROR)
            .with_source(Source::Pointer(PROFILE_POINTER.into())),
            &key,
        )],
        SettingsFailure::Stored { key, id } => vec![setting(
            error(
                StatusCode::CONFLICT,
                "CONFLICT",
                format!("Setting '{key}' already has a value; update it instead"),
            )
            .with_meta("id", json!(wire(SETTING_VALUES, id))),
            &key,
        )],
        SettingsFailure::Invalid { key, violations } => violations
            .into_iter()
            .map(|v| {
                setting(
                    error(StatusCode::BAD_REQUEST, v.code, v.message)
                        .with_title(VALIDATION_ERROR)
                        .with_source(Source::Pointer(format!("/data/attributes/value{}", v.path))),
                    &key,
                )
            })
            .collect(),
        SettingsFailure::Refused(errors) => errors.iter().map(field_error).collect(),
        SettingsFailure::Forbidden(detail) => vec![error(StatusCode::FORBIDDEN, "FORBIDDEN", detail)],
        SettingsFailure::Denied { code, detail } => vec![error(StatusCode::FORBIDDEN, code, detail)],
        SettingsFailure::Conflict { code, detail } => vec![error(StatusCode::CONFLICT, code, detail)],
        SettingsFailure::Unavailable(message) => {
            tracing::warn!(%message, "settings unavailable");
            vec![unavailable("Settings are not available; try again")]
        }
    }
}

pub(crate) fn field_error(field: &FieldError) -> ErrorObject {
    let mut api = error(StatusCode::BAD_REQUEST, field.code(), field.message.clone())
        .with_title(VALIDATION_ERROR)
        .with_source(Source::Pointer(field.pointer()));
    if let Some(key) = field.meta.get("setting").and_then(Value::as_str) {
        api = api.with_meta("setting", json!(key));
    }
    api
}

/// The errors of a request, rendered once with its request id and path.
#[derive(Debug)]
pub struct Errors {
    errors: Vec<ErrorObject>,
    request_id: String,
    path: String,
}

impl IntoResponse for Errors {
    fn into_response(self) -> Response {
        let status = self
            .errors
            .first()
            .map_or(StatusCode::INTERNAL_SERVER_ERROR, ErrorObject::status);
        let meta = ErrorMeta {
            request_id: Some(&self.request_id),
            path: Some(&self.path),
        };
        kn_jsonapi::errors(status, &self.errors, &meta).into_response()
    }
}

/// One request: its id, path and links, before the caller is known.
pub(crate) struct Request {
    pub(crate) request_id: String,
    path: String,
    pub(crate) links: LinkBuilder,
}

impl Request {
    pub(crate) fn of(head: &RequestHead, slug: &str) -> Self {
        Self {
            request_id: request_id(&head.headers),
            path: head.uri.path().to_owned(),
            links: LinkBuilder::new(slug),
        }
    }

    pub(crate) fn fail_all(&self, errors: Vec<ErrorObject>) -> Errors {
        Errors {
            errors,
            request_id: self.request_id.clone(),
            path: self.path.clone(),
        }
    }

    pub(crate) fn fail(&self, error: ErrorObject) -> Errors {
        self.fail_all(vec![error])
    }
}

pub(crate) struct Call {
    pub(crate) request: Request,
    pub(crate) principal: Principal,
    pub(crate) authorization: Option<Arc<dyn core_metadata::UserAuthorization>>,
    pub(crate) amr: Option<Amr>,
    registry: Arc<SystemCollectionRegistry>,
}

impl Call {
    /// The refusal `failure` answers, its ids as wire ids.
    pub(crate) fn failure(&self, failure: SettingsFailure) -> Errors {
        self.fail_all(errors_of(self.registry.prefixes(), failure))
    }

    /// The wire id of `collection`'s record `id` (kn-dev spec p10/09 R14, R33).
    pub(crate) fn wire(&self, collection: &str, id: Uuid) -> String {
        self.registry.prefixes().wire(collection, &id.to_string())
    }

    /// The record of `collection` a request's wire id names (kn-dev spec p10/09 R21): `None` for a
    /// malformed, wrong-prefix or bare id, which the caller answers as an unknown record.
    pub(crate) fn stored_id(&self, collection: &str, id: &str) -> Option<Uuid> {
        self.registry.prefixes().stored(collection, id).ok()
    }

    pub(crate) fn fail(&self, error: ErrorObject) -> Errors {
        self.request.fail(error)
    }

    pub(crate) fn fail_all(&self, errors: Vec<ErrorObject>) -> Errors {
        self.request.fail_all(errors)
    }

    pub(crate) fn links(&self) -> &LinkBuilder {
        &self.request.links
    }

    /// `200` (or `status`) with `document`, `meta.requestId` added.
    pub(crate) fn document(&self, status: StatusCode, document: Document) -> Result<Response, Errors> {
        Ok(document
            .meta("requestId", json!(self.request.request_id))
            .render(status)
            .into_response())
    }

    pub(crate) fn rendered(&self, built: Result<Value, kn_jsonapi::DocumentError>) -> Result<Value, Errors> {
        built.map_err(|e| {
            tracing::error!(error = %e, "render a settings resource");
            self.fail(internal())
        })
    }
}

/// The request's id: the header's, or a new one.
pub fn request_id(headers: &HeaderMap) -> String {
    headers
        .get(REQUEST_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.is_empty() && v.len() <= 200)
        .map_or_else(|| Uuid::now_v7().to_string(), str::to_owned)
}

/// Check 1: signed in. A binding below the root comes this far only where core's tree gate
/// admitted it (kn-dev spec p9/04 R14, R15).
pub(crate) async fn signed_in(state: &ApiState, head: &RequestHead, slug: &str) -> Result<Call, Errors> {
    let request = Request::of(head, slug);
    let registry = state.service.pipeline().registry_arc();
    called(request, registry, state.principals.authenticated(head).await)
}

fn called(
    request: Request,
    registry: Arc<SystemCollectionRegistry>,
    authenticated: Result<Authenticated, Refusal>,
) -> Result<Call, Errors> {
    match authenticated {
        Ok(authenticated) => Ok(Call {
            request,
            principal: authenticated.principal,
            authorization: authenticated.authorization,
            amr: authenticated.amr,
            registry,
        }),
        Err(Refusal::Unauthorized) => Err(request.fail(unauthorized())),
        Err(Refusal::NoCredential) => Err(request.fail(error(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "Missing Authorization header",
        ))),
        Err(Refusal::TenantNotFound(slug)) => Err(request.fail(error(
            StatusCode::NOT_FOUND,
            "TENANT_NOT_FOUND",
            format!("Tenant not found: {slug}"),
        ))),
        Err(Refusal::Unavailable(cause)) => {
            tracing::error!(%cause, "read the caller");
            Err(request.fail(unavailable("The caller could not be read")))
        }
        Err(Refusal::Forbidden) => Err(request.fail(forbidden())),
        Err(Refusal::OrgNodeNotEnforced) => Err(request.fail(error(
            StatusCode::FORBIDDEN,
            ORG_NODE_NOT_ENFORCED,
            ORG_NODE_NOT_ENFORCED_DETAIL,
        ))),
    }
}

/// The code of an operation the contract keeps at the root for a non-root binding (kn-dev spec
/// p9/04 R14, R17).
pub const ORG_NODE_NOT_ENFORCED: &str = "ORG_NODE_NOT_ENFORCED";

/// Its detail, the same on every route that refuses a node binding.
pub const ORG_NODE_NOT_ENFORCED_DETAIL: &str = "This route is not available at the org node your sign-in is bound to";

/// `/api/admin/**`: never a portal user (R13).
pub(crate) async fn admin(state: &ApiState, head: &RequestHead, slug: &str) -> Result<Call, Errors> {
    let call = signed_in(state, head, slug).await?;
    if call.principal.portal {
        return Err(call.fail(forbidden()));
    }
    Ok(call)
}

/// A settings write, before its body is read (spec p2/06 R9): `/api/admin/**` and `VIEW_SETUP`,
/// or the platform-admin grant. Write check 4 still decides per key once the body is read.
async fn admin_writer(state: &ApiState, head: &RequestHead, slug: &str) -> Result<Call, Errors> {
    let call = admin(state, head, slug).await?;
    if !(call.principal.has(VIEW_SETUP) || call.principal.platform_admin) {
        return Err(call.fail(forbidden()));
    }
    Ok(call)
}

/// A platform-admin route (spec p2/06 → Tier admin API, Another tenant's settings): `403`
/// `Platform admin required` before the body is read.
pub(crate) async fn platform_admin(state: &ApiState, head: &RequestHead, slug: &str) -> Result<Call, Errors> {
    let call = admin(state, head, slug).await?;
    if !call.principal.platform_admin {
        return Err(call.fail(error(StatusCode::FORBIDDEN, "FORBIDDEN", "Platform admin required")));
    }
    Ok(call)
}

/// An admin read: `/api/admin/**` and `VIEW_SETUP`.
pub(crate) async fn admin_reader(state: &ApiState, head: &RequestHead, slug: &str) -> Result<Call, Errors> {
    let call = admin(state, head, slug).await?;
    if !call.principal.has(VIEW_SETUP) {
        return Err(call.fail(forbidden()));
    }
    Ok(call)
}

pub(crate) async fn tenant_view(state: &ApiState, call: &Call) -> Result<View, Errors> {
    state
        .service
        .settings()
        .tenant(call.principal.tenant.id())
        .await
        .map_err(|e| call.fail(unavailable(format!("settings: {e}"))))
}

/// The caller's own view (spec p2/23): the tenant's, their profile's values, their user values
/// read now, and the path of their bound node read now (kn-dev spec p9/08 R10, C4). An effective
/// read of `/api/me/settings` is the only place a user value is resolved.
async fn me_view(state: &ApiState, call: &Call) -> Result<View, Errors> {
    let principal = &call.principal;
    let own = state
        .service
        .own_values(&principal.tenant, principal.user_id)
        .await
        .map_err(|f| call.failure(f))?;
    let values = own.into_iter().map(|v| (v.key, v.value)).collect();
    let path = caller_path(state, call).await?;
    Ok(tenant_view(state, call)
        .await?
        .with_profile(principal.profile_id)
        .with_nodes(path)
        .with_user(principal.user_id, values))
}

/// The path of the caller's bound node, read only when it is below the root (kn-dev spec p9/08
/// C4); a node deleted since the binding was checked resolves as the root.
pub(crate) async fn caller_path(state: &ApiState, call: &Call) -> Result<Vec<Uuid>, Errors> {
    let Some(node) = call.principal.org_node else {
        return Ok(Vec::new());
    };
    Ok(state
        .service
        .node_path(&call.principal.tenant, node)
        .await
        .map_err(|f| call.failure(f))?
        .unwrap_or_default())
}

/// The filters a list reads: `filter[<field>][<op>]` for each `(field, op)` of `allowed`
/// (`filter[<field>]` for op `""`), or the `400` of the first other one.
pub(crate) fn filters<'q>(
    call: &Call,
    query: &'q QueryParams,
    allowed: &[(&str, &str)],
) -> Result<Vec<(&'q str, &'q str, &'q str)>, Errors> {
    let mut found = Vec::new();
    for (name, value) in query.filters() {
        // `[field][op]`, or `[field]` alone (op `""`): the names kn-protocol declares per route.
        let parsed = name
            .strip_prefix('[')
            .and_then(|r| r.strip_suffix(']'))
            .map(|r| r.split_once("][").unwrap_or((r, "")))
            .filter(|(field, op)| allowed.contains(&(*field, *op)));
        match parsed {
            Some((field, op)) => found.push((field, op, value)),
            None => {
                let parameter = format!("filter{name}");
                return Err(call.fail(
                    error(
                        StatusCode::BAD_REQUEST,
                        INVALID_QUERY,
                        format!("Query parameter '{parameter}' is not supported by this endpoint"),
                    )
                    .with_source(Source::Parameter(parameter)),
                ));
            }
        }
    }
    Ok(found)
}

/// The keys of `filter[key][in]` (comma-separated) or `filter[key]`, when given.
pub(crate) fn keys_of(filters: &[(&str, &str, &str)]) -> Option<BTreeSet<String>> {
    let mut keys: Option<BTreeSet<String>> = None;
    for (field, op, value) in filters {
        if *field != "key" {
            continue;
        }
        let named: BTreeSet<String> = match *op {
            "in" => value
                .split(',')
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(str::to_owned)
                .collect(),
            _ => [(*value).to_owned()].into(),
        };
        keys = Some(match keys {
            Some(before) => before.intersection(&named).cloned().collect(),
            None => named,
        });
    }
    keys
}

pub(crate) fn definition_doc(definition: &Definition, quota: Option<&crate::quota::QuotaSpec>) -> Value {
    let mut doc = serde_json::to_value(definition).unwrap_or(Value::Null);
    if let Some(object) = doc.as_object_mut() {
        object.remove("key");
        if let Some(quota) = quota.and_then(|q| serde_json::to_value(q).ok()) {
            object.insert("quota".into(), quota);
        }
    }
    doc
}

/// Which read an `effective-settings` resource comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Read {
    /// `/api/me/settings`: key, value and source.
    Me,
    /// `/api/admin/settings`: with the definition, and the relationship `values`.
    AdminList,
    /// `/api/admin/settings/{key}`: the list's, and the chain.
    AdminOne,
}

/// The scope id a source or a chain entry shows (kn-dev spec p10/09 R33): a user's, a profile's, a
/// node's or a tenant's as its wire id; a tier's code and `platform` as they are.
fn wire_scope_id(call: &Call, scope: &str, id: Option<String>) -> Option<String> {
    let collection = [
        (Scope::User, "users"),
        (Scope::Profile, PROFILES),
        (Scope::OrgNode, ORG_NODES),
        (Scope::Tenant, "tenants"),
    ]
    .into_iter()
    .find(|(named, _)| named.as_str() == scope)
    .map(|(_, collection)| collection);
    match collection {
        Some(collection) => id.map(|id| call.registry.prefixes().wire(collection, &id)),
        None => id,
    }
}

pub(crate) fn effective(
    view: &View,
    definition: &Definition,
    read: Read,
    call: &Call,
    quota: Option<(&crate::quota::QuotaSpec, Option<&Value>)>,
) -> Result<Value, kn_jsonapi::DocumentError> {
    let links = call.links();
    let key = &definition.key;
    let (value, mut source) = match view.effective(key) {
        // Kn-dev spec p9/08 R10: on `/api/me/**` a node's value names no node.
        Ok(effective) if read == Read::Me => (effective.value.clone(), SourceDoc::own(effective.source)),
        Ok(effective) => (effective.value.clone(), SourceDoc::from(effective.source)),
        Err(_) => (
            definition.default.clone(),
            SourceDoc {
                scope: "default",
                scope_id: None,
            },
        ),
    };
    source.scope_id = wire_scope_id(call, source.scope, source.scope_id);
    let mut resource = Resource::new(EFFECTIVE_SETTINGS, key.as_str())
        .attribute("key", json!(key))
        .attribute("value", value)
        .attribute("source", json!(source));
    if read == Read::AdminOne
        && let Ok(mut chain) = view.chain(key)
    {
        for entry in &mut chain {
            entry.scope_id = wire_scope_id(call, entry.scope, entry.scope_id.take());
        }
        resource = resource.attribute("chain", json!(chain));
    }
    let self_link = if read == Read::Me {
        links.path(&["me", "settings", key.as_str()])
    } else {
        resource = resource
            .attribute("definition", definition_doc(definition, quota.map(|(spec, _)| spec)))
            .relationship(
                "values",
                Relationship::related(LinkBuilder::with_query(
                    &links.path(&["admin", SETTING_VALUES]),
                    &[("filter[key]", key.as_str())],
                )),
            );
        if let Some((_, Some(usage))) = quota {
            resource = resource.meta("usage", usage.clone());
        }
        links.path(&["admin", "settings", key.as_str()])
    };
    resource.self_link(self_link).build()
}

/// The type of a setting's effective value.
pub const EFFECTIVE_SETTINGS: &str = "effective-settings";

async fn list_me(
    State(state): State<ApiState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, Errors> {
    let call = signed_in(&state, &head, &slug).await?;
    let keys = keys_of(&filters(&call, &query, &[("key", "in")])?);
    let view = me_view(&state, &call).await?;
    let items = view
        .registry()
        .definitions()
        .filter(|d| authz::me_sees(d))
        .filter(|d| keys.as_ref().is_none_or(|k| k.contains(&d.key)))
        .map(|d| call.rendered(effective(&view, d, Read::Me, &call, None)))
        .collect::<Result<Vec<_>, _>>()?;
    let link = call.links().path(&["me", "settings"]);
    call.document(
        StatusCode::OK,
        Document::collection(items).links(self_link(&link, &query)),
    )
}

async fn get_me(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((slug, key)): Path<(String, String)>,
) -> Result<Response, Errors> {
    let call = signed_in(&state, &head, &slug).await?;
    let view = me_view(&state, &call).await?;
    match view.definition(&key).filter(|d| authz::me_sees(d)) {
        Some(definition) => {
            let data = call.rendered(effective(&view, definition, Read::Me, &call, None))?;
            call.document(StatusCode::OK, Document::resource(data))
        }
        None => Err(call.fail(not_found(&key))),
    }
}

async fn list_admin(
    State(state): State<ApiState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, Errors> {
    let call = admin_reader(&state, &head, &slug).await?;
    let filters = filters(&call, &query, &[("key", "in"), ("category", "eq")])?;
    let keys = keys_of(&filters);
    let categories: Vec<&str> = filters
        .iter()
        .filter(|(f, _, _)| *f == "category")
        .map(|(_, _, v)| *v)
        .collect();
    let view = tenant_view(&state, &call).await?;
    let definitions: Vec<&Definition> = view
        .registry()
        .definitions()
        .filter(|d| authz::admin_sees(&call.principal, d))
        .filter(|d| keys.as_ref().is_none_or(|k| k.contains(&d.key)))
        .filter(|d| categories.iter().all(|c| *c == d.category))
        .collect();
    let items = admin_items(
        &state,
        &call,
        &call.principal.tenant,
        &view,
        &definitions,
        Read::AdminList,
    )
    .await?;
    let link = call.links().path(&["admin", "settings"]);
    call.document(
        StatusCode::OK,
        Document::collection(items).links(self_link(&link, &query)),
    )
}

async fn get_admin(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((slug, key)): Path<(String, String)>,
    query: QueryParams,
) -> Result<Response, Errors> {
    let call = admin_reader(&state, &head, &slug).await?;
    let profile = previewed(&state, &call, &query).await?;
    let path = previewed_node(&state, &call, &query).await?;
    let view = tenant_view(&state, &call).await?.with_profile(profile).with_nodes(path);
    match view.definition(&key).filter(|d| authz::admin_sees(&call.principal, d)) {
        Some(definition) => {
            let mut items = admin_items(
                &state,
                &call,
                &call.principal.tenant,
                &view,
                &[definition],
                Read::AdminOne,
            )
            .await?;
            let data = items.pop().unwrap_or(Value::Null);
            call.document(StatusCode::OK, Document::resource(data))
        }
        None => Err(call.fail(not_found(&key))),
    }
}

/// The profile `?profileId=` previews: `400` when it names no profile of the tenant.
async fn previewed(state: &ApiState, call: &Call, query: &QueryParams) -> Result<Option<Uuid>, Errors> {
    let Some((_, sent)) = query.pairs().iter().find(|(name, _)| name == PROFILE_FIELD) else {
        return Ok(None);
    };
    let refused = || {
        call.fail(
            error(
                StatusCode::BAD_REQUEST,
                INVALID_QUERY,
                format!("'{sent}' names no profile of this tenant"),
            )
            .with_source(Source::Parameter(PROFILE_FIELD.into())),
        )
    };
    let id = call.stored_id(PROFILES, sent).ok_or_else(refused)?;
    let found = state
        .service
        .profile_exists(&call.principal.tenant, id)
        .await
        .map_err(|f| call.failure(f))?;
    if found { Ok(Some(id)) } else { Err(refused()) }
}

/// The path `?orgNodeId=` previews (kn-dev spec p9/08 R5): empty without one or for the root,
/// `400` when it names no node of the tenant.
async fn previewed_node(state: &ApiState, call: &Call, query: &QueryParams) -> Result<Vec<Uuid>, Errors> {
    let Some((_, sent)) = query.pairs().iter().find(|(name, _)| name == NODE_FIELD) else {
        return Ok(Vec::new());
    };
    let refused = || {
        call.fail(
            error(
                StatusCode::BAD_REQUEST,
                INVALID_QUERY,
                format!("'{sent}' names no org node of this tenant"),
            )
            .with_source(Source::Parameter(NODE_FIELD.into())),
        )
    };
    let id = call.stored_id(ORG_NODES, sent).ok_or_else(refused)?;
    state
        .service
        .node_path(&call.principal.tenant, id)
        .await
        .map_err(|f| call.failure(f))?
        .ok_or_else(refused)
}

/// The `effective-settings` resources of `definitions` for `tenant` (an admin read): a quota
/// carries its `quota` member and `meta.usage` (spec p2/06 → Reads with usage).
pub(crate) async fn admin_items(
    state: &ApiState,
    call: &Call,
    tenant: &TenantScope,
    view: &View,
    definitions: &[&Definition],
    read: Read,
) -> Result<Vec<Value>, Errors> {
    let usages = state.usages(tenant, definitions.iter().map(|d| d.key.as_str())).await;
    let catalog = state.quotas.as_ref().map(Quotas::catalog);
    definitions
        .iter()
        .map(|d| {
            let quota = catalog
                .as_ref()
                .and_then(|c| c.get(&d.key))
                .map(|q| (&q.spec, usages.get(&d.key)));
            call.rendered(effective(view, d, read, call, quota))
        })
        .collect()
}

/// A collection's `links.self`: its path with the request's admitted parameters.
pub(crate) fn self_link(path: &str, query: &QueryParams) -> Map<String, Value> {
    let mut links = Map::new();
    links.insert("self".into(), json!(LinkBuilder::with_query(path, query.pairs())));
    links
}

/// A stored value as a `setting-values` resource (kn-protocol `admin-setting-value.v1`): `tier`
/// only on a tier value, the relationship `profileId` only on a profile value, `orgNodeId` only on
/// an org-node value.
fn value_resource(value: &StoredValue, call: &Call) -> Result<Value, kn_jsonapi::DocumentError> {
    let id = call.wire(SETTING_VALUES, value.id);
    let mut resource = Resource::new(SETTING_VALUES, id.as_str())
        .attribute("key", json!(value.key))
        .attribute("scope", json!(value.scope.as_str()))
        .attribute("value", value.value.clone());
    if let Some(tier) = &value.tier {
        resource = resource.attribute("tier", json!(tier));
    }
    for (name, at) in [("createdAt", &value.created_at), ("updatedAt", &value.updated_at)] {
        if let Some(at) = at {
            resource = resource.attribute(name, json!(at));
        }
    }
    if let Some(profile) = value.profile {
        resource = resource.relationship(
            PROFILE_FIELD,
            Relationship::to_one(Some(Identifier::new(PROFILES, call.wire(PROFILES, profile)))),
        );
    }
    if let Some(node) = value.org_node {
        resource = resource.relationship(
            NODE_FIELD,
            Relationship::to_one(Some(Identifier::new(ORG_NODES, call.wire(ORG_NODES, node)))),
        );
    }
    resource
        .self_link(call.links().path(&["admin", SETTING_VALUES, id.as_str()]))
        .build()
}

/// Whether `principal` may read `value`: it may see the value's definition (`admin_sees`). An
/// admin reads the platform and tier values its tenant's chain reads, as the admin read of the
/// setting shows them; `setting-values` exposes nothing the chain does not.
pub(crate) fn sees(state: &ApiState, principal: &Principal, value: &StoredValue) -> bool {
    state
        .service
        .settings()
        .platform()
        .definition(&value.key)
        .is_some_and(|d| authz::admin_sees(principal, d))
}

async fn list_values(
    State(state): State<ApiState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, Errors> {
    let call = admin_reader(&state, &head, &slug).await?;
    let filters = filters(&call, &query, &[("key", ""), ("scope", ""), (NODE_FIELD, "")])?;
    let keys = keys_of(&filters);
    let scopes: Vec<&str> = filters
        .iter()
        .filter(|(f, _, _)| *f == "scope")
        .map(|(_, _, v)| *v)
        .collect();
    let nodes = filters
        .iter()
        .filter(|(f, _, _)| *f == NODE_FIELD)
        .map(|(_, _, sent)| {
            call.stored_id(ORG_NODES, sent).ok_or_else(|| {
                let parameter = format!("filter[{NODE_FIELD}]");
                call.fail(
                    error(
                        StatusCode::BAD_REQUEST,
                        INVALID_QUERY,
                        format!("{parameter} must be an org node id"),
                    )
                    .with_source(Source::Parameter(parameter)),
                )
            })
        })
        .collect::<Result<Vec<Uuid>, _>>()?;
    let values = state
        .service
        .values(&call.principal.tenant)
        .await
        .map_err(|f| call.failure(f))?;
    let node_admin = NodeAdmin::of(&state, &call).await?;
    let items = values
        .iter()
        .filter(|v| match &node_admin {
            Some(admin) => admin.sees(v),
            None => sees(&state, &call.principal, v),
        })
        .filter(|v| keys.as_ref().is_none_or(|k| k.contains(&v.key)))
        .filter(|v| scopes.iter().all(|s| *s == v.scope.as_str()))
        .filter(|v| nodes.iter().all(|n| v.org_node == Some(*n)))
        .map(|v| call.rendered(value_resource(v, &call)))
        .collect::<Result<Vec<_>, _>>()?;
    let link = call.links().path(&["admin", SETTING_VALUES]);
    call.document(
        StatusCode::OK,
        Document::collection(items).links(self_link(&link, &query)),
    )
}

/// The value `id` names, if the caller may see it (a node admin: kn-dev spec p9/07 R29); else
/// `404`.
async fn stored(
    state: &ApiState,
    call: &Call,
    node_admin: Option<&NodeAdmin>,
    id: &str,
) -> Result<StoredValue, Errors> {
    let Some(uuid) = call.stored_id(SETTING_VALUES, id) else {
        return Err(call.fail(value_not_found(id)));
    };
    let visible = |value: &StoredValue| match node_admin {
        Some(admin) => admin.sees(value),
        None => sees(state, &call.principal, value),
    };
    match state.service.value(&call.principal.tenant, uuid).await {
        Ok(Some(value)) if visible(&value) => Ok(value),
        Ok(_) => Err(call.fail(value_not_found(id))),
        Err(failure) => Err(call.failure(failure)),
    }
}

async fn get_value(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, Errors> {
    let call = admin_reader(&state, &head, &slug).await?;
    let node_admin = NodeAdmin::of(&state, &call).await?;
    let value = stored(&state, &call, node_admin.as_ref(), &id).await?;
    let data = call.rendered(value_resource(&value, &call))?;
    call.document(StatusCode::OK, Document::resource(data))
}

/// Write checks 2 to 5, in order (the caller ran 1, and the body's rules 6).
pub(crate) fn write_checks(
    state: &ApiState,
    call: &Call,
    key: &str,
    level: Level,
    tier: Option<&str>,
    profile: Option<Uuid>,
    node: Option<Uuid>,
) -> Result<Target, Errors> {
    let view = state.service.settings().platform();
    // 2. The key exists (and the caller may see it).
    let Some(definition) = view.definition(key).filter(|d| authz::admin_sees(&call.principal, d)) else {
        return Err(call.fail(not_found_in_body(key)));
    };
    // 3. The scope is allowed.
    let scope = match level {
        Level::Tenant => Scope::Tenant,
        Level::Profile => Scope::Profile,
        Level::OrgNode => Scope::OrgNode,
        Level::Tier => Scope::Tier,
        Level::Platform => Scope::Platform,
    };
    if let Err(failure) = crate::service::scope_allowed(definition, scope) {
        return Err(call.failure(failure));
    }
    // 4. The permission.
    if !authz::may_write(&call.principal, definition, level) {
        return Err(call.fail(forbidden()));
    }
    // Kn-dev spec p9/07 R29 (spec p9/08 R6): a binding below the root writes only org-node
    // values; `node_admin::check_write` judges the key, the node and the value next.
    if level != Level::OrgNode && call.principal.org_node.is_some() {
        return Err(call.fail(crate::node_admin::refused()));
    }
    // Tier and platform values are `Actor::PlatformAdmin`: the access hook does not run.
    if matches!(level, Level::Tier | Level::Platform | Level::Profile) {
        guard_refused(call, definition)?;
    }
    // 5. The scope id exists.
    match (level, tier) {
        (Level::Tier, Some(code)) => match state.service.tier(key, code) {
            Ok(tier) => Ok(Target::Tier(tier.code)),
            Err(failure) => Err(call.failure(failure)),
        },
        (Level::Tier, None) => Err(call.fail(invalid_payload("A tier value names its tier", "/data/attributes/tier"))),
        (Level::Profile, _) => match profile {
            Some(profile) => Ok(Target::Profile(call.principal.tenant.clone(), profile)),
            None => Err(call.fail(invalid_payload("A profile value names its profile", PROFILE_POINTER))),
        },
        (Level::OrgNode, _) => match node {
            Some(node) => Ok(Target::OrgNode(call.principal.tenant.clone(), node)),
            None => Err(call.fail(invalid_payload("An org-node value names its node", NODE_POINTER))),
        },
        (Level::Tenant, _) => Ok(Target::Tenant(call.principal.tenant.clone())),
        (Level::Platform, _) => Ok(Target::Platform),
    }
}

pub(crate) fn level_of(scope: Scope) -> Level {
    match scope {
        Scope::Tier => Level::Tier,
        Scope::Platform => Level::Platform,
        Scope::Profile => Level::Profile,
        Scope::OrgNode => Level::OrgNode,
        _ => Level::Tenant,
    }
}

pub(crate) fn actor(principal: &Principal, target: &Target) -> Actor {
    match target {
        Target::Tenant(_) | Target::Profile(..) | Target::OrgNode(..) => Actor::User {
            tenant_id: principal.tenant.id(),
            user_id: principal.user_id,
            via: None,
            credential: Default::default(),
        },
        _ => Actor::PlatformAdmin {
            user_id: principal.user_id,
            home_tenant_id: principal.tenant.id(),
        },
    }
}

/// The attributes of a write body (rule 6): `{"data": {"type": "setting-values", …}}` with no
/// client id on create (`403 CLIENT_ID_UNSUPPORTED`) and the URL's id on update (`409
/// ID_CONFLICT`, `400` without one).
pub(crate) fn attributes(call: &Call, body: &Bytes, id: Option<&str>) -> Result<Map<String, Value>, Errors> {
    let not_document = || {
        call.fail(invalid_payload(
            "Request body must be a JSON:API document with a data object",
            "/data",
        ))
    };
    let document: Value = serde_json::from_slice(body).map_err(|_| {
        call.fail(error(
            StatusCode::BAD_REQUEST,
            "INVALID_PAYLOAD",
            "Request body is missing or could not be parsed as JSON",
        ))
    })?;
    let Some(Value::Object(data)) = document.get("data") else {
        return Err(not_document());
    };
    match data.get("type").and_then(Value::as_str) {
        Some(SETTING_VALUES) => {}
        Some(sent) => {
            return Err(call.fail(
                error(
                    StatusCode::CONFLICT,
                    "TYPE_CONFLICT",
                    format!("Resource type '{sent}' does not match '{SETTING_VALUES}'"),
                )
                .with_source(Source::Pointer("/data/type".into())),
            ));
        }
        None => return Err(call.fail(invalid_payload("data.type is required", "/data/type"))),
    }
    match (id, data.get("id")) {
        (None, None) => {}
        (None, Some(_)) => {
            return Err(call.fail(
                error(
                    StatusCode::FORBIDDEN,
                    "CLIENT_ID_UNSUPPORTED",
                    "The server assigns resource ids; send no data.id",
                )
                .with_source(Source::Pointer("/data/id".into())),
            ));
        }
        (Some(id), Some(Value::String(sent))) if sent == id => {}
        (Some(id), Some(Value::String(sent))) => {
            return Err(call.fail(
                error(
                    StatusCode::CONFLICT,
                    "ID_CONFLICT",
                    format!("Resource id '{sent}' does not match '{id}'"),
                )
                .with_source(Source::Pointer("/data/id".into())),
            ));
        }
        (Some(_), _) => return Err(call.fail(invalid_payload("data.id is required", "/data/id"))),
    }
    match data.get("attributes") {
        Some(Value::Object(attributes)) => Ok(attributes.clone()),
        None => Ok(Map::new()),
        Some(_) => Err(call.fail(invalid_payload("data.attributes must be an object", "/data/attributes"))),
    }
}

/// The profile a write's relationship `profileId` names (spec p2/40 D6), if it sends one.
fn profile_named(call: &Call, body: &Bytes) -> Result<Option<Uuid>, Errors> {
    let document: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let Some(related) = document.pointer("/data/relationships") else {
        return Ok(None);
    };
    let unknown = related
        .as_object()
        .and_then(|names| names.keys().find(|name| *name != PROFILE_FIELD && *name != NODE_FIELD));
    if let Some(name) = unknown {
        return Err(call.fail(invalid_payload(
            format!("'{name}' is not a relationship of a setting value"),
            &format!("/data/relationships/{name}"),
        )));
    }
    let Some(linkage) = related.get(PROFILE_FIELD) else {
        return Ok(None);
    };
    let id = linkage
        .pointer("/data/id")
        .and_then(Value::as_str)
        .filter(|_| linkage.pointer("/data/type").and_then(Value::as_str) == Some(PROFILES))
        .and_then(|id| call.stored_id(PROFILES, id));
    match id {
        Some(id) => Ok(Some(id)),
        None => Err(call.fail(invalid_payload(
            "profileId must be a profiles resource identifier",
            PROFILE_POINTER,
        ))),
    }
}

/// The node a write's relationship `orgNodeId` names (kn-dev spec p9/08 R3), if it sends one.
fn org_node_named(call: &Call, body: &Bytes) -> Result<Option<Uuid>, Errors> {
    let document: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let Some(linkage) = document.pointer("/data/relationships/orgNodeId") else {
        return Ok(None);
    };
    let id = linkage
        .pointer("/data/id")
        .and_then(Value::as_str)
        .filter(|_| linkage.pointer("/data/type").and_then(Value::as_str) == Some(ORG_NODES))
        .and_then(|id| call.stored_id(ORG_NODES, id));
    match id {
        Some(id) => Ok(Some(id)),
        None => Err(call.fail(invalid_payload(
            "orgNodeId must be an org-nodes resource identifier",
            NODE_POINTER,
        ))),
    }
}

/// The value written, then read back as a `setting-values` resource.
pub(crate) async fn written(state: &ApiState, call: &Call, key: &str, target: &Target) -> Result<Value, Errors> {
    let id = state
        .service
        .stored_id(key, target)
        .await
        .map_err(|f| call.failure(f))?
        .ok_or_else(|| call.fail(unavailable("The value was written but could not be read back")))?;
    let value = state
        .service
        .value(&call.principal.tenant, id)
        .await
        .map_err(|f| call.failure(f))?
        .ok_or_else(|| call.fail(unavailable("The value was written but could not be read back")))?;
    call.rendered(value_resource(&value, call))
}

async fn create_value(
    State(state): State<ApiState>,
    head: RequestHead,
    Path(slug): Path<String>,
    body: Bytes,
) -> Result<Response, Errors> {
    let call = admin_writer(&state, &head, &slug).await?;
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
    let tier = text("tier")?;
    let profile = profile_named(&call, &body)?;
    let node = org_node_named(&call, &body)?;
    let scope = Scope::parse(&scope_name)
        .filter(|s| {
            matches!(
                s,
                Scope::Tenant | Scope::OrgNode | Scope::Profile | Scope::Tier | Scope::Platform
            )
        })
        .ok_or_else(|| {
            call.fail(
                error(
                    StatusCode::BAD_REQUEST,
                    "enum",
                    "scope must be one of tenant, org-node, profile, tier, platform",
                )
                .with_source(Source::Pointer("/data/attributes/scope".into())),
            )
        })?;
    if scope != Scope::Tier && tier.is_some() {
        return Err(call.fail(invalid_payload(
            "Only a tier value names a tier",
            "/data/attributes/tier",
        )));
    }
    if scope != Scope::Profile && profile.is_some() {
        return Err(call.fail(invalid_payload("Only a profile value names a profile", PROFILE_POINTER)));
    }
    if scope != Scope::OrgNode && node.is_some() {
        return Err(call.fail(invalid_payload("Only an org-node value names a node", NODE_POINTER)));
    }
    let Some(value) = attributes.remove("value") else {
        return Err(call.fail(invalid_payload("value is required", "/data/attributes/value")));
    };
    let target = write_checks(&state, &call, &key, level_of(scope), tier.as_deref(), profile, node)?;
    if let Some(admin) = NodeAdmin::of(&state, &call).await? {
        crate::node_admin::check_write(&state, &call, &admin, &key, scope, node, Some(&value)).await?;
    }
    if let Target::Profile(tenant, id) = &target {
        let found = state.service.profile_exists(tenant, *id).await;
        if !found.map_err(|f| call.failure(f))? {
            let failure = SettingsFailure::UnknownProfile {
                key: key.clone(),
                id: *id,
            };
            return Err(call.failure(failure));
        }
    }
    // Kn-dev spec p9/08 R2, R3, R22: a node of the caller's tenant, never its root.
    if let Target::OrgNode(tenant, id) = &target {
        if *id == tenant.id().as_uuid() {
            let failure = SettingsFailure::OrgNodeIsRoot { key: key.clone() };
            return Err(call.failure(failure));
        }
        let found = state.service.node_path(tenant, *id).await;
        if found.map_err(|f| call.failure(f))?.is_none() {
            let failure = SettingsFailure::UnknownOrgNode {
                key: key.clone(),
                id: *id,
            };
            return Err(call.failure(failure));
        }
    }
    let existing = state
        .service
        .stored_id(&key, &target)
        .await
        .map_err(|f| call.failure(f))?;
    if let Some(id) = existing {
        return Err(call.fail(
            error(
                StatusCode::CONFLICT,
                "CONFLICT",
                format!("Setting '{key}' already has a value at scope '{scope_name}'; update it instead"),
            )
            .with_meta("id", json!(call.wire(SETTING_VALUES, id)))
            .with_meta("setting", json!(key)),
        ));
    }
    let actor = actor(&call.principal, &target);
    state
        .service
        .with_user_authorization(call.authorization.clone())
        .put(&actor, Some(&call.request.request_id), &key, &target, value)
        .await
        .map_err(|f| call.failure(f))?;
    let data = written(&state, &call, &key, &target).await?;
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
    Path((slug, id)): Path<(String, String)>,
    body: Bytes,
) -> Result<Response, Errors> {
    let call = admin_writer(&state, &head, &slug).await?;
    let mut attributes = attributes(&call, &body, Some(&id))?;
    let Some(value) = attributes.remove("value") else {
        return Err(call.fail(invalid_payload("value is required", "/data/attributes/value")));
    };
    if let Some(name) = attributes.keys().next() {
        return Err(call.fail(invalid_payload(
            format!("Only value can change; '{name}' names another value"),
            &format!("/data/attributes/{name}"),
        )));
    }
    let node_admin = NodeAdmin::of(&state, &call).await?;
    let stored = stored(&state, &call, node_admin.as_ref(), &id).await?;
    let target = write_checks(
        &state,
        &call,
        &stored.key,
        level_of(stored.scope),
        stored.tier.as_deref(),
        stored.profile,
        stored.org_node,
    )?;
    if let Some(admin) = &node_admin {
        crate::node_admin::check_write(
            &state,
            &call,
            admin,
            &stored.key,
            stored.scope,
            stored.org_node,
            Some(&value),
        )
        .await?;
    }
    let actor = actor(&call.principal, &target);
    state
        .service
        .with_user_authorization(call.authorization.clone())
        .put(&actor, Some(&call.request.request_id), &stored.key, &target, value)
        .await
        .map_err(|f| call.failure(f))?;
    let data = written(&state, &call, &stored.key, &target).await?;
    call.document(StatusCode::OK, Document::resource(data))
}

async fn delete_value(
    State(state): State<ApiState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, Errors> {
    let call = admin_writer(&state, &head, &slug).await?;
    let node_admin = NodeAdmin::of(&state, &call).await?;
    let stored = stored(&state, &call, node_admin.as_ref(), &id).await?;
    let target = write_checks(
        &state,
        &call,
        &stored.key,
        level_of(stored.scope),
        stored.tier.as_deref(),
        stored.profile,
        stored.org_node,
    )?;
    if let Some(admin) = &node_admin {
        crate::node_admin::check_write(&state, &call, admin, &stored.key, stored.scope, stored.org_node, None).await?;
    }
    let actor = actor(&call.principal, &target);
    state
        .service
        .with_user_authorization(call.authorization.clone())
        .delete(&actor, Some(&call.request.request_id), &stored.key, &target)
        .await
        .map_err(|f| call.failure(f))?;
    Ok(Rendered::no_content().into_response())
}
