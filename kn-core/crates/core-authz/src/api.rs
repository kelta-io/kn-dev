//! The signed-in routes of spec p1/06, under the edge's `/{slug}` prefix:
//!
//! - `/api/me/identity` and `/api/me/permissions` (R22–R28; kn-protocol `openapi/core/me.yaml`),
//!   built from the principal read for this request (C18);
//! - the platform tenant API (C2; `openapi/core/platform-admin.yaml`): `/api/admin/tenants/**`
//!   and `/api/admin/platform-admins/**`, for a platform admin only (`403`, checked before the
//!   body is read, from the grant row re-read for this request);
//! - spec p1/07's collection definitions ([`crate::collections`]; `openapi/core/collections.yaml`):
//!   `POST /api/collections/_define` and `GET /api/collections/{name}/schema`;
//! - the tenant view (spec p1/06 R8, spec p1/08 Q9): `GET /api/tenants` and
//!   `GET /api/tenants/{id}`, the URL's tenant with `name` and `slug` only; a write to either
//!   path is `403 READ_ONLY_COLLECTION` for every signed-in caller (spec p1/06 C2, X5).
//!
//! Every route verifies the caller first ([`Authenticator::signed_in`]: `401`, `404`
//! `TENANT_NOT_FOUND`), except the tenant view, which takes any assertion for the URL's tenant,
//! with or without `sub` ([`Authenticator::tenant`]): the client reads it before sign-in.

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::{FromRef, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use core_events::ConfigDispatcher;
use core_identity_data::me;
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, Pipeline, Request};
use core_settings::TenantScopes;
use core_settings::api::RequestHead;
use core_tenancy::lifecycle::INVALID_STATUS_TRANSITION;
use core_tenancy::provision::PROVISION_TX;
use core_tenancy::{NewTenant, Provisioner, TENANTS, TenantRegistry, check_transition, reads};
use kn_db::{Db, TenantId};
use kn_outbox::OutboxReceipt;
use kn_service::{Routes, TenantStatus};
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::caller::{Authenticator, Caller};
use crate::collections;
use crate::error::{ApiError, document, enveloped, json};
use crate::grant::{self, Grants};

/// The detail of the platform tenant API's `403`.
pub const PLATFORM_ADMIN_REQUIRED: &str = "Platform admin required";

/// The label of `GET /api/admin/tenants`'s platform transaction.
pub const TENANTS_LIST_TX: &str = "tenants-list";

/// The page size settings (spec p1/04; read like slice p1/08's list, R9, R10).
const PAGE_SIZE_DEFAULT: &str = "query.page-size.default";
const PAGE_SIZE_MAX: &str = "query.page-size.max-http";

/// One page of tenants, in slug order, with the count of every match. `$1` and `$2` are the
/// optional status and slug filters.
const TENANT_PAGE: &str = "SELECT id, slug, name, edition, status, parent_tenant_id, \
     (extract(epoch FROM created_at) * 1000000)::bigint, (extract(epoch FROM updated_at) * 1000000)::bigint \
     FROM tenant WHERE ($1::text IS NULL OR status = $1) AND ($2::text IS NULL OR slug = $2) \
     ORDER BY slug LIMIT $3 OFFSET $4";

const TENANT_COUNT: &str =
    "SELECT count(*) FROM tenant WHERE ($1::text IS NULL OR status = $1) AND ($2::text IS NULL OR slug = $2)";

const TENANT_ONE: &str = "SELECT id, slug, name, edition, status, parent_tenant_id, \
     (extract(epoch FROM created_at) * 1000000)::bigint, (extract(epoch FROM updated_at) * 1000000)::bigint \
     FROM tenant WHERE id = $1";

type TenantRow = (Uuid, String, String, String, String, Option<Uuid>, i64, i64);

/// The state of these routes.
#[derive(Clone)]
pub struct AuthzState {
    pub(crate) auth: Authenticator,
    grants: Grants,
    provisioner: Provisioner,
    pub(crate) pipeline: Pipeline,
    pub(crate) db: Db,
    tenants: TenantRegistry,
    settings: Settings,
    dispatcher: ConfigDispatcher,
}

impl std::fmt::Debug for AuthzState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthzState").finish_non_exhaustive()
    }
}

/// What [`AuthzState`] is built from.
#[derive(Clone)]
pub struct AuthzParts {
    /// Verifies callers.
    pub auth: Authenticator,
    /// The platform-admin grant.
    pub grants: Grants,
    /// Creates tenants.
    pub provisioner: Provisioner,
    /// The write pipeline, with core's hooks.
    pub pipeline: Pipeline,
    /// The pool.
    pub db: Db,
    /// The tenant registry (scopes and slugs).
    pub tenants: TenantRegistry,
    /// The settings (page sizes).
    pub settings: Settings,
    /// This process's config handlers, for the local echo of a write (spec p1/05 R22).
    pub dispatcher: ConfigDispatcher,
}

impl std::fmt::Debug for AuthzParts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthzParts").finish_non_exhaustive()
    }
}

impl AuthzState {
    /// The state of [`add`]'s routes.
    pub fn new(parts: AuthzParts) -> Self {
        let AuthzParts {
            auth,
            grants,
            provisioner,
            pipeline,
            db,
            tenants,
            settings,
            dispatcher,
        } = parts;
        Self {
            auth,
            grants,
            provisioner,
            pipeline,
            db,
            tenants,
            settings,
            dispatcher,
        }
    }

    pub(crate) async fn echo(&self, receipts: &[OutboxReceipt]) {
        for receipt in receipts {
            if let Err(error) = self.dispatcher.echo(receipt).await {
                // The NATS delivery of the same event applies it shortly.
                tracing::warn!(%error, "local echo of a tenant write failed");
            }
        }
    }

    /// A signed-in platform admin, or `403` before anything else is read.
    async fn platform_admin(&self, head: &RequestHead) -> Result<Caller, ApiError> {
        let caller = self.auth.signed_in(head).await?;
        if !caller.principal.platform_admin {
            return Err(ApiError::forbidden(PLATFORM_ADMIN_REQUIRED));
        }
        Ok(caller)
    }
}

/// The routes of this module.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    AuthzState: FromRef<S>,
{
    routes
        .get("/{slug}/api/me/identity", enveloped(me_identity))
        .get("/{slug}/api/me/permissions", enveloped(me_permissions))
        .get("/{slug}/api/admin/tenants", enveloped(list_tenants))
        .post("/{slug}/api/admin/tenants", enveloped(create_tenant))
        .get("/{slug}/api/admin/tenants/{id}", enveloped(get_tenant))
        .patch("/{slug}/api/admin/tenants/{id}", enveloped(update_tenant))
        .get("/{slug}/api/admin/platform-admins", enveloped(list_grants))
        .post("/{slug}/api/admin/platform-admins", enveloped(create_grant))
        .delete("/{slug}/api/admin/platform-admins/{id}", enveloped(revoke_grant))
        .post("/{slug}/api/collections/_define", enveloped(collections::define))
        .get("/{slug}/api/collections/{name}/schema", enveloped(collections::schema))
        .get("/{slug}/api/tenants", enveloped(tenant_list))
        .post("/{slug}/api/tenants", enveloped(tenant_write))
        .get("/{slug}/api/tenants/{id}", enveloped(tenant_one))
        .put("/{slug}/api/tenants/{id}", enveloped(tenant_write))
        .patch("/{slug}/api/tenants/{id}", enveloped(tenant_write))
        .delete("/{slug}/api/tenants/{id}", enveloped(tenant_write))
}

/// The tenant view of `tenant` (spec p1/06 R8): `name` and `slug`, never its settings, limits,
/// edition or status.
fn tenant_view(tenant: &core_tenancy::Tenant) -> Value {
    json!({
        "type": TENANTS,
        "id": tenant.id.as_uuid(),
        "attributes": { "name": tenant.name, "slug": tenant.slug },
    })
}

/// `GET /{slug}/api/tenants`: a list of the URL's tenant alone, whatever the query asks (today's
/// gateway narrowed it the same way).
async fn tenant_list(State(state): State<AuthzState>, head: RequestHead) -> Result<Response, ApiError> {
    let (tenant, _) = state.auth.tenant(&head)?;
    let meta = json!({ "totalCount": 1, "currentPage": 1, "pageSize": 1, "totalPages": 1 });
    Ok(document(
        StatusCode::OK,
        json!({ "data": [tenant_view(&tenant)], "meta": meta.clone(), "metadata": meta }),
    ))
}

/// `GET /{slug}/api/tenants/{id}`: the URL's tenant by its id; any other id is `404`.
async fn tenant_one(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let (tenant, _) = state.auth.tenant(&head)?;
    if Uuid::parse_str(&id).ok() != Some(tenant.id.as_uuid()) {
        return Err(ApiError::not_found(format!(
            "Record '{id}' not found in collection '{TENANTS}'"
        )));
    }
    Ok(document(StatusCode::OK, json!({ "data": tenant_view(&tenant) })))
}

/// A write to `/{slug}/api/tenants` or `/{slug}/api/tenants/{id}` (spec p1/06 C2, X5): the
/// `tenants` collection is read-only through the generic API, so every signed-in caller, a
/// platform admin included, gets `403 READ_ONLY_COLLECTION` (spec p1/08 R25), before the body is
/// read. Tenants change through the platform tenant API (`/api/admin/tenants`).
async fn tenant_write(State(state): State<AuthzState>, head: RequestHead) -> Result<Response, ApiError> {
    state.auth.signed_in(&head).await?;
    Err(ApiError::read_only(TENANTS))
}

/// The actor of a platform tenant API write (spec p1/03 Actor): stamps `NULL` in the target
/// tenant (C26).
fn actor(caller: &Caller) -> Actor {
    Actor::PlatformAdmin {
        user_id: caller.principal.user_id,
        home_tenant_id: caller.tenant.id,
    }
}

async fn me_identity(State(state): State<AuthzState>, head: RequestHead) -> Result<Response, ApiError> {
    let caller = state.auth.signed_in(&head).await?;
    Ok(json(StatusCode::OK, me::identity(&caller.principal)))
}

async fn me_permissions(State(state): State<AuthzState>, head: RequestHead) -> Result<Response, ApiError> {
    let caller = state.auth.signed_in(&head).await?;
    Ok(json(StatusCode::OK, me::permissions(&caller.principal)))
}

fn ts(micros: i64) -> String {
    jiff::Timestamp::from_microsecond(micros)
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
        .to_string()
}

fn tenant_resource(row: TenantRow) -> Value {
    let (id, slug, name, edition, status, parent, created, updated) = row;
    json!({
        "type": TENANTS,
        "id": id,
        "attributes": {
            "slug": slug,
            "name": name,
            "edition": edition,
            "status": status,
            "parentTenantId": parent,
            "createdAt": ts(created),
            "updatedAt": ts(updated),
        },
    })
}

async fn read_tenant(db: &Db, id: Uuid) -> Result<Option<Value>, ApiError> {
    let mut tx = db.begin_platform(TENANTS_LIST_TX).await?;
    let row: Option<TenantRow> = sqlx::query_as(TENANT_ONE).bind(id).fetch_optional(tx.conn()).await?;
    tx.commit().await?;
    Ok(row.map(tenant_resource))
}

fn tenant_not_found(id: &str) -> ApiError {
    ApiError::not_found(format!("Tenant '{id}' not found"))
}

/// A page request as slice p1/08 reads it (R9, R10): an unparsable value is the default.
#[derive(Debug, PartialEq, Eq)]
struct Page {
    number: u64,
    size: u64,
    requested: Option<u64>,
}

fn page(query: &HashMap<String, String>, default: u64, max: u64) -> Page {
    let number = query
        .get("page[number]")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(1)
        .max(1);
    let asked = query.get("page[size]").and_then(|v| v.parse::<i64>().ok());
    let (size, requested) = match asked {
        Some(n) if n > i64::try_from(max).unwrap_or(i64::MAX) => (max, u64::try_from(n).ok()),
        Some(n) => (u64::try_from(n.max(1)).unwrap_or(1), None),
        None => (default.clamp(1, max.max(1)), None),
    };
    Page {
        number,
        size,
        requested,
    }
}

fn link(slug: &str, filters: &[(&str, &String)], number: u64, size: u64) -> String {
    let mut link = format!("/{slug}/api/admin/tenants?");
    for (name, value) in filters {
        link.push_str(&format!("{name}={value}&"));
    }
    link.push_str(&format!("page[number]={number}&page[size]={size}"));
    link
}

async fn list_tenants(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    state.platform_admin(&head).await?;
    let platform = state.settings.platform();
    let page = page(
        &query,
        platform.u64_or(PAGE_SIZE_DEFAULT, 20),
        platform.u64_or(PAGE_SIZE_MAX, 200),
    );
    let status = query.get("filter[status][eq]");
    let slug_filter = query.get("filter[slug][eq]");
    let offset = page.number.saturating_sub(1).saturating_mul(page.size);
    let mut tx = state.db.begin_platform(TENANTS_LIST_TX).await?;
    let total: i64 = sqlx::query_scalar(TENANT_COUNT)
        .bind(status)
        .bind(slug_filter)
        .fetch_one(tx.conn())
        .await?;
    let total = u64::try_from(total).unwrap_or(0);
    let rows: Vec<TenantRow> = if offset >= total {
        Vec::new()
    } else {
        sqlx::query_as(TENANT_PAGE)
            .bind(status)
            .bind(slug_filter)
            .bind(i64::try_from(page.size).unwrap_or(i64::MAX))
            .bind(i64::try_from(offset).unwrap_or(i64::MAX))
            .fetch_all(tx.conn())
            .await?
    };
    tx.commit().await?;
    let pages = total.div_ceil(page.size);
    let mut meta = Map::new();
    meta.insert("totalCount".into(), json!(total));
    meta.insert("currentPage".into(), json!(page.number));
    meta.insert("pageSize".into(), json!(page.size));
    meta.insert("totalPages".into(), json!(pages));
    if let Some(requested) = page.requested {
        meta.insert("requestedPageSize".into(), json!(requested));
        meta.insert("pageSizeClamped".into(), json!(true));
    }
    let mut filters = Vec::new();
    if let Some(v) = status {
        filters.push(("filter[status][eq]", v));
    }
    if let Some(v) = slug_filter {
        filters.push(("filter[slug][eq]", v));
    }
    let links = json!({
        "self": link(&slug, &filters, page.number, page.size),
        "prev": (page.number > 1).then(|| link(&slug, &filters, page.number - 1, page.size)),
        "next": (page.number < pages).then(|| link(&slug, &filters, page.number + 1, page.size)),
    });
    let data: Vec<Value> = rows.into_iter().map(tenant_resource).collect();
    Ok(document(
        StatusCode::OK,
        json!({ "data": data, "meta": meta, "metadata": meta, "links": links }),
    ))
}

async fn get_tenant(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    state.platform_admin(&head).await?;
    let uuid = Uuid::parse_str(&id).map_err(|_| tenant_not_found(&id))?;
    match read_tenant(&state.db, uuid).await? {
        Some(resource) => Ok(document(StatusCode::OK, json!({ "data": resource }))),
        None => Err(tenant_not_found(&id)),
    }
}

/// The `data.attributes` of a JSON:API body of `kind`.
fn attributes(bytes: &Bytes, kind: &str) -> Result<Map<String, Value>, ApiError> {
    let body: Value = serde_json::from_slice(bytes).map_err(|_| ApiError::invalid("The body is not JSON"))?;
    let data = body
        .get("data")
        .ok_or_else(|| ApiError::invalid("The body needs data"))?;
    if data.get("type").and_then(Value::as_str) != Some(kind) {
        return Err(ApiError::invalid(format!("data.type must be {kind}")));
    }
    match data.get("attributes") {
        Some(Value::Object(attributes)) => Ok(attributes.clone()),
        None => Ok(Map::new()),
        Some(_) => Err(ApiError::invalid("data.attributes must be an object")),
    }
}

fn required_text(attributes: &Map<String, Value>, name: &str) -> Result<String, ApiError> {
    match attributes.get(name) {
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(s.clone()),
        _ => Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            "VALIDATION_FAILED",
            format!("{name} is required"),
            &format!("/data/attributes/{name}"),
        )),
    }
}

fn optional_text(attributes: &Map<String, Value>, name: &str) -> Option<String> {
    attributes
        .get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

async fn create_tenant(State(state): State<AuthzState>, head: RequestHead, bytes: Bytes) -> Result<Response, ApiError> {
    let caller = state.platform_admin(&head).await?;
    let attributes = attributes(&bytes, TENANTS)?;
    // The allow-list (finding 16): anything else is ignored.
    let new = NewTenant {
        slug: required_text(&attributes, "slug")?,
        name: required_text(&attributes, "name")?,
        admin_email: required_text(&attributes, "adminEmail")?,
        edition: optional_text(&attributes, "edition"),
        admin_first_name: optional_text(&attributes, "adminFirstName"),
        admin_last_name: optional_text(&attributes, "adminLastName"),
    };
    let actor = actor(&caller);
    let mut tx = state.db.begin_platform(PROVISION_TX).await?;
    let done = match state.provisioner.provision(&mut tx, &actor, None, new).await {
        Ok(done) => done,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    let id = done
        .tenant
        .get("id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| ApiError::internal(&"a provisioned tenant without an id"))?;
    let receipts = state
        .pipeline
        .emitter()
        .outbox()
        .commit_platform(tx, done.pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    state.echo(&receipts).await;
    let resource = read_tenant(&state.db, id)
        .await?
        .ok_or_else(|| ApiError::internal(&"a provisioned tenant is missing"))?;
    Ok(document(
        StatusCode::CREATED,
        json!({ "data": resource, "meta": { "adminUserId": done.admin_user_id } }),
    ))
}

fn invalid_transition(detail: String) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, INVALID_STATUS_TRANSITION, detail)
}

async fn update_tenant(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = state.platform_admin(&head).await?;
    let uuid = Uuid::parse_str(&id).map_err(|_| tenant_not_found(&id))?;
    let tenant = TenantId::from_uuid(uuid).map_err(|_| tenant_not_found(&id))?;
    let attributes = attributes(&bytes, TENANTS)?;
    let current = reads::tenant(&state.db, tenant)
        .await?
        .ok_or_else(|| tenant_not_found(&id))?;
    if current.status == TenantStatus::Decommissioned {
        return Err(invalid_transition("A decommissioned tenant cannot be changed".into()));
    }
    // The allow-list (finding 16): `slug` goes through so a different value is `400` `immutable`.
    let mut body = Record::new();
    for name in ["name", "edition", "status", "slug"] {
        if let Some(value) = attributes.get(name) {
            body.insert(name.to_owned(), value.clone());
        }
    }
    let target = match body.get("status").and_then(Value::as_str) {
        Some(raw) => {
            let to: TenantStatus = raw.parse().map_err(|_| {
                ApiError::at(
                    StatusCode::BAD_REQUEST,
                    "VALIDATION_FAILED",
                    format!("Unknown status {raw}"),
                    "/data/attributes/status",
                )
            })?;
            (to != current.status).then_some(to)
        }
        None => None,
    };
    if let Some(to) = target {
        check_transition(current.status, to).map_err(|e| invalid_transition(e.to_string()))?;
    }
    let scope = state
        .tenants
        .scope(tenant)
        .await
        .map_err(|e| ApiError::internal(&e))?
        .ok_or_else(|| tenant_not_found(&id))?;
    let collection = state
        .pipeline
        .registry()
        .get(TENANTS)
        .ok_or_else(|| ApiError::internal(&"the tenants collection is missing"))?;
    let actor = actor(&caller);
    // The write runs in the target tenant's own transaction (R11, rule 4).
    let mut tx = state.db.begin_tenant(&scope).await?;
    if target.is_some_and(|to| current.status == TenantStatus::Active && to != TenantStatus::Active)
        && state.grants.tenant_holds_grants(tenant).await?
    {
        grant::lock(tx.conn()).await?;
        if let Err(error) = state.grants.ensure_one_remains(|g| g.tenant == tenant).await {
            tx.rollback().await?;
            return Err(error);
        }
    }
    let request = Request {
        actor: &actor,
        correlation_id: None,
    };
    let written = match state
        .pipeline
        .update(&mut Tx::Tenant(&mut tx), &request, collection, uuid, body)
        .await
    {
        Ok(written) => written,
        Err(error) => {
            tx.rollback().await?;
            return Err(error.into());
        }
    };
    let receipts = state
        .pipeline
        .emitter()
        .outbox()
        .commit(tx, written.pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    state.echo(&receipts).await;
    if let Some(to) = target {
        grant::security(&actor, &format!("tenant.status.{}", to.as_str()), uuid, None);
    }
    let resource = read_tenant(&state.db, uuid)
        .await?
        .ok_or_else(|| tenant_not_found(&id))?;
    Ok(document(StatusCode::OK, json!({ "data": resource })))
}

async fn list_grants(State(state): State<AuthzState>, head: RequestHead) -> Result<Response, ApiError> {
    state.platform_admin(&head).await?;
    let data = state.grants.list().await?;
    Ok(document(StatusCode::OK, json!({ "data": data })))
}

fn uuid_attribute(attributes: &Map<String, Value>, name: &str) -> Result<Uuid, ApiError> {
    attributes
        .get(name)
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| {
            ApiError::at(
                StatusCode::BAD_REQUEST,
                "VALIDATION_FAILED",
                format!("{name} must be a UUID"),
                &format!("/data/attributes/{name}"),
            )
        })
}

async fn create_grant(State(state): State<AuthzState>, head: RequestHead, bytes: Bytes) -> Result<Response, ApiError> {
    let caller = state.platform_admin(&head).await?;
    let attributes = attributes(&bytes, core_tenancy::PLATFORM_ADMINS)?;
    let tenant = uuid_attribute(&attributes, "granteeTenantId")?;
    let user = uuid_attribute(&attributes, "granteeUserId")?;
    let resource = state.grants.grant(&actor(&caller), tenant, user).await?;
    Ok(document(StatusCode::CREATED, json!({ "data": resource })))
}

async fn revoke_grant(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((_, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let caller = state.platform_admin(&head).await?;
    let not_found = || ApiError::not_found(format!("Platform admin grant '{id}' not found"));
    let uuid = Uuid::parse_str(&id).map_err(|_| not_found())?;
    state.grants.revoke(&actor(&caller), uuid).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    /// Spec p1/08 R9, R10 as the tenant list reads them.
    #[test]
    fn page_parameters() {
        let p = page(&query(&[]), 20, 200);
        assert_eq!((p.number, p.size, p.requested), (1, 20, None));
        let p = page(&query(&[("page[number]", "0"), ("page[size]", "0")]), 20, 200);
        assert_eq!(
            (p.number, p.size, p.requested),
            (1, 1, None),
            "clamping up says nothing"
        );
        let p = page(&query(&[("page[number]", "x"), ("page[size]", "500")]), 20, 200);
        assert_eq!((p.number, p.size, p.requested), (1, 200, Some(500)));
        let p = page(&query(&[]), 300, 200);
        assert_eq!((p.size, p.requested), (200, None), "a clamped default says nothing");
    }
}
