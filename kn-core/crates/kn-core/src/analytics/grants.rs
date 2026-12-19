//! `/{slug}/api/admin/analytics-grants` (kn-dev spec p10/17 R22, R24, R25): which existing database
//! login may read which tenant's published analytics schemas. Rows of the platform table
//! `analytics_grant`, written in a labelled `PlatformTx`; the privileges are granted and revoked in
//! the tenant's DDL session. Only a platform admin on a session is admitted (`403` otherwise; the
//! routes are tagged `session-only` in core's edge routes).
//!
//! The row and the privileges are two transactions. A grant commits its row first and then
//! renders the privileges, deleting the row again if that fails; a delete revokes first and then
//! deletes the row, so a failure never leaves a privilege the platform does not record.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_analytics::apply::{self, GrantRow};
use core_authz::Caller;
use core_authz::error::{ApiError, document};
use core_metadata::{Actor, FieldError, WriteError};
use core_settings::api::RequestHead;
use core_settings::layers::TenantScopes as _;
use kn_audit::Target;
use kn_db::{NodeBinding, PlatformTx, TenantId};
use kn_jsonapi::{LinkBuilder, QueryParams, page_meta};
use kn_outbox::PendingReceipt;
use kn_service::RequestId;
use kn_service::assertion::Amr;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::vault::VaultState;

/// The resource type.
pub const ANALYTICS_GRANTS: &str = "analytics-grants";
/// The collection path.
pub const PATH: &str = "/{slug}/api/admin/analytics-grants";
/// One grant's path.
pub const ITEM_PATH: &str = "/{slug}/api/admin/analytics-grants/{id}";

const TX: &str = "analytics: grants";
/// The detail of a PAT or a missing `amr`.
pub const SESSION_REQUIRED: &str = "Analytics grants need a signed-in session";
/// `503`: the role contract of R22 fails.
pub const ROLE_UNSAFE: &str = "ANALYTICS_ROLE_UNSAFE";

/// The columns of a [`Row`].
macro_rules! columns {
    () => {
        "id, tenant, role, declarations, org_node, to_char(expires_at AT TIME ZONE 'UTC', \
         'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), note, state, to_char(created_at AT TIME ZONE 'UTC', \
         'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')"
    };
}

type Row = (
    Uuid,
    Uuid,
    String,
    Vec<String>,
    Option<Uuid>,
    Option<String>,
    Option<String>,
    String,
    String,
    String,
);

fn resource(row: &Row, links: &LinkBuilder) -> Value {
    let id = row.0.to_string();
    json!({
        "type": ANALYTICS_GRANTS,
        "id": id,
        "attributes": {
            "tenant": row.1.to_string(),
            "role": row.2,
            "declarations": row.3,
            "orgNode": row.4.map(|n| n.to_string()),
            "expiresAt": row.5,
            "note": row.6,
            "state": row.7,
            "createdAt": row.8,
            "updatedAt": row.9,
        },
        "links": {"self": links.path(&["admin", ANALYTICS_GRANTS, &id])},
    })
}

fn grant_row(row: &Row) -> GrantRow {
    GrantRow {
        role: row.2.clone(),
        declarations: row.3.clone(),
        org_node: row.4,
    }
}

fn not_found(id: &str) -> ApiError {
    ApiError::not_found(format!("Analytics grant '{id}' not found"))
}

async fn admin(state: &VaultState, head: &RequestHead) -> Result<Caller, ApiError> {
    let caller = state.authz.platform_admin(head).await?;
    if caller.amr != Some(Amr::Oidc) {
        return Err(ApiError::forbidden(SESSION_REQUIRED));
    }
    Ok(caller)
}

fn actor(caller: &Caller) -> Actor {
    Actor::PlatformAdmin {
        user_id: caller.principal.user_id,
        home_tenant_id: caller.principal.tenant_id,
    }
}

fn invalid(field: &str, code: &'static str, message: &str) -> ApiError {
    WriteError::Validation(vec![FieldError::new(field, code, message.to_owned())]).into()
}

async fn find(tx: &mut PlatformTx<'_>, id: Uuid, lock: bool) -> Result<Option<Row>, ApiError> {
    let sql = if lock {
        concat!("SELECT ", columns!(), " FROM analytics_grant WHERE id = $1 FOR UPDATE")
    } else {
        concat!("SELECT ", columns!(), " FROM analytics_grant WHERE id = $1")
    };
    Ok(sqlx::query_as(sql).bind(id).fetch_optional(tx.conn()).await?)
}

async fn audit(
    state: &VaultState,
    tx: &mut PlatformTx<'_>,
    caller: &Caller,
    request_id: &RequestId,
    name: &str,
    row: &Row,
) -> Result<PendingReceipt, ApiError> {
    let queue = state
        .emitter
        .audit()
        .ok_or_else(|| ApiError::internal(&"analytics grants need the audit queue"))?;
    let details = json!({
        "role": row.2,
        "tenantId": row.1.to_string(),
        "orgNodeId": row.4.map(|n| n.to_string()),
        "declarations": row.3,
    });
    let event =
        core_metadata::audit::platform_builder(name, &actor(caller), Some(request_id.as_str()), caller.client.as_ref())
            .target(Some(Target::new(
                "analytics-grant",
                row.0.to_string(),
                Some(row.2.clone()),
            )))
            .details(&details)
            .build_platform()
            .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))?;
    kn_audit::enqueue_platform(queue, tx, event)
        .await
        .map_err(|e| ApiError::from(core_metadata::audit::refused(e)))
}

fn text(attributes: &Map<String, Value>, key: &str) -> Option<String> {
    attributes.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn declarations(attributes: &Map<String, Value>) -> Result<Vec<String>, ApiError> {
    let Some(value) = attributes.get("declarations") else {
        return Ok(Vec::new());
    };
    let list = value
        .as_array()
        .ok_or_else(|| invalid("declarations", "type", "declarations is a list of names"))?;
    let mut names = Vec::new();
    for entry in list {
        let name = entry
            .as_str()
            .filter(|n| {
                (1..=40).contains(&n.len())
                    && n.starts_with(|c: char| c.is_ascii_lowercase())
                    && n.chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            })
            .ok_or_else(|| invalid("declarations", "pattern", "a declaration name is lower-case snake_case"))?;
        if !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

fn attributes_of(bytes: &Bytes, id: Option<&str>) -> Result<Map<String, Value>, ApiError> {
    let body: Value = serde_json::from_slice(bytes).map_err(|_| invalid("", "json", "The body is not JSON"))?;
    let data = body
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("data", "required", "The body has no data object"))?;
    if let (Some(path), Some(sent)) = (id, data.get("id").and_then(Value::as_str))
        && path != sent
    {
        return Err(invalid("data/id", "mismatch", "The id differs from the path's"));
    }
    Ok(data
        .get("attributes")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default())
}

fn expires(attributes: &Map<String, Value>) -> Result<Option<String>, ApiError> {
    match attributes.get("expiresAt") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(at)) => at
            .parse::<jiff::Timestamp>()
            .map(|t| Some(t.to_string()))
            .map_err(|_| invalid("expiresAt", "format", "expiresAt is a date-time")),
        Some(_) => Err(invalid("expiresAt", "type", "expiresAt is a date-time")),
    }
}

/// The login rules of R22: `503 ANALYTICS_ROLE_UNSAFE` when the cluster has no reader role or the
/// contract fails.
async fn check_role(tx: &mut PlatformTx<'_>, role: &str) -> Result<(), ApiError> {
    kn_db::analytics::check_grantee(role)
        .map_err(|_| invalid("role", "pattern", "The role is not a valid login name"))?;
    let (problems, member) = kn_db::analytics::platform_role_check(tx, role).await?;
    let problems = problems.unwrap_or_else(|| vec!["the cluster provisions no analytics reader role".to_owned()]);
    if !problems.is_empty() {
        tracing::warn!(role, problems = ?problems, "ANALYTICS_ROLE_UNSAFE");
        return Err(ApiError::from(kn_jsonapi::ErrorObject::new(
            StatusCode::SERVICE_UNAVAILABLE,
            ROLE_UNSAFE,
            "The analytics role is not safe; analytics is off",
        )));
    }
    if !member {
        return Err(invalid(
            "role",
            "reference",
            "The role is not a login that is a member of the analytics reader role",
        ));
    }
    Ok(())
}

async fn tenant_scope(state: &VaultState, tenant: Uuid) -> Result<kn_db::TenantScope, ApiError> {
    let id = TenantId::from_uuid(tenant).map_err(|_| invalid("tenant", "reference", "No such tenant"))?;
    state
        .tenants
        .scope(id)
        .await
        .map_err(|e| ApiError::internal(&e))?
        .ok_or_else(|| invalid("tenant", "reference", "No such tenant"))
}

/// Renders (or revokes) the privileges of `row` in its tenant's DDL session.
async fn render(state: &VaultState, row: &Row, grant: bool) -> Result<(), ApiError> {
    // R39: customer-managed grants are declarations only. Their role may not exist on the
    // platform cluster and the platform must never issue DDL against a role of the same name.
    if row.7 != "GRANTED" {
        return Ok(());
    }
    let scope = tenant_scope(state, row.1).await?;
    let mut tx = state
        .db
        .begin_tenant(&scope, NodeBinding::root("kn-core:analytics/grants"))
        .await?;
    let lock = crate::settings::ddl_lock_timeout(&state.settings).get();
    let result = if grant {
        let limits = apply::limits(&state.settings, scope.id()).await;
        match limits {
            Ok(limits) => {
                let registry = state.records.engine().pipeline().registry();
                apply::grant(&mut tx, registry, lock, &limits, &grant_row(row)).await
            }
            Err(e) => Err(e),
        }
    } else {
        apply::ungrant(&mut tx, lock, &grant_row(row)).await
    };
    result?;
    tx.commit().await?;
    Ok(())
}

/// `GET /{slug}/api/admin/analytics-grants`: `filter[tenant]`, `filter[role]` and the page.
pub async fn list(
    State(state): State<VaultState>,
    head: RequestHead,
    Path(slug): Path<String>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let (mut tenant, mut role) = (None, None);
    for (filter, value) in query.filters() {
        match filter {
            "[tenant]" | "[tenant][eq]" => {
                tenant = Some(
                    Uuid::try_parse(value).map_err(|_| invalid("filter[tenant]", "format", "A tenant id is a UUID"))?,
                )
            }
            "[role]" | "[role][eq]" => role = Some(value.to_owned()),
            _ => {
                return Err(ApiError::from(
                    kn_jsonapi::ErrorObject::new(
                        StatusCode::BAD_REQUEST,
                        kn_jsonapi::INVALID_QUERY,
                        "Only filter[tenant] and filter[role] are supported",
                    )
                    .with_source(kn_jsonapi::Source::Parameter(format!("filter{filter}"))),
                ));
            }
        }
    }
    admin(&state, &head).await?;
    let platform = state.settings.platform();
    let page = core_authz::api::page(
        &query,
        platform.u64_or(core_authz::api::PAGE_SIZE_DEFAULT, 20),
        platform.u64_or(core_authz::api::PAGE_SIZE_MAX, 200),
    );
    let offset = page.number.saturating_sub(1).saturating_mul(page.size);
    let mut tx = state.db.begin_platform(TX).await?;
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM analytics_grant WHERE ($1::uuid IS NULL OR tenant = $1) AND ($2::text IS NULL OR role = $2)",
    )
    .bind(tenant)
    .bind(role.as_deref())
    .fetch_one(tx.conn())
    .await?;
    let total = u64::try_from(total).unwrap_or(0);
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM analytics_grant WHERE ($1::uuid IS NULL OR tenant = $1) AND ($2::text IS NULL OR role = $2) \
         ORDER BY created_at DESC, id LIMIT $3 OFFSET $4"
    ))
    .bind(tenant)
    .bind(role.as_deref())
    .bind(i64::try_from(page.size).unwrap_or(i64::MAX))
    .bind(i64::try_from(offset).unwrap_or(i64::MAX))
    .fetch_all(tx.conn())
    .await?;
    tx.commit().await?;
    let links = LinkBuilder::new(&slug);
    let data: Vec<Value> = rows.iter().map(|r| resource(r, &links)).collect();
    let pages = total.div_ceil(page.size.max(1));
    let path = links.path(&["admin", ANALYTICS_GRANTS]);
    let page_links = LinkBuilder::page_links(&path, query.pairs(), page.number, page.size, pages);
    Ok(document(
        StatusCode::OK,
        json!({
            "data": data,
            "meta": {"page": page_meta(page.number, page.size, total, pages, page.requested)},
            "links": page_links,
        }),
    ))
}

/// `GET /{slug}/api/admin/analytics-grants/{id}`.
pub async fn get(
    State(state): State<VaultState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    admin(&state, &head).await?;
    let uuid = Uuid::try_parse(&id).map_err(|_| not_found(&id))?;
    let mut tx = state.db.begin_platform(TX).await?;
    let row = find(&mut tx, uuid, false).await?.ok_or_else(|| not_found(&id))?;
    tx.commit().await?;
    Ok(document(
        StatusCode::OK,
        json!({"data": resource(&row, &LinkBuilder::new(&slug))}),
    ))
}

/// `POST /{slug}/api/admin/analytics-grants`.
pub async fn create(
    State(state): State<VaultState>,
    request_id: RequestId,
    head: RequestHead,
    Path(slug): Path<String>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let caller = admin(&state, &head).await?;
    let attributes = attributes_of(&bytes, None)?;
    let role = text(&attributes, "role").ok_or_else(|| invalid("role", "required", "A grant names a login role"))?;
    let tenant = text(&attributes, "tenant")
        .and_then(|t| Uuid::try_parse(&t).ok())
        .ok_or_else(|| invalid("tenant", "required", "A grant names a tenant"))?;
    let org_node = match attributes.get("orgNode") {
        None | Some(Value::Null) => None,
        Some(Value::String(n)) => {
            Some(Uuid::try_parse(n).map_err(|_| invalid("orgNode", "format", "orgNode is a UUID"))?)
        }
        Some(_) => return Err(invalid("orgNode", "type", "orgNode is a UUID")),
    };
    let names = declarations(&attributes)?;
    let expires_at = expires(&attributes)?;
    let note = text(&attributes, "note");
    let scope = tenant_scope(&state, tenant).await?;
    if let Some(node) = org_node {
        let mut tx = state
            .db
            .begin_tenant(&scope, NodeBinding::root("kn-core:analytics/grants"))
            .await?;
        let found: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM org_node WHERE id = $1)")
            .bind(node)
            .fetch_one(tx.conn())
            .await?;
        tx.commit().await?;
        if !found {
            return Err(invalid("orgNode", "reference", "No such node in the tenant"));
        }
    }
    let mut tx = state.db.begin_platform(TX).await?;
    check_role(&mut tx, &role).await?;
    if org_node.is_some() {
        let held: i64 =
            sqlx::query_scalar("SELECT count(*) FROM analytics_grant WHERE tenant = $1 AND org_node IS NOT NULL")
                .bind(tenant)
                .fetch_one(tx.conn())
                .await?;
        let max = state.settings.platform().u64_or("analytics.max-node-grants", 20);
        if u64::try_from(held).unwrap_or(u64::MAX) >= max {
            return Err(ApiError::from(kn_jsonapi::ErrorObject::new(
                StatusCode::CONFLICT,
                "QUOTA_EXCEEDED",
                "The tenant holds the most node-scoped analytics grants (analytics.max-node-grants)",
            )));
        }
    }
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM analytics_grant WHERE role = $1 AND tenant = $2 AND org_node IS NOT DISTINCT FROM $3)",
    )
    .bind(&role)
    .bind(tenant)
    .bind(org_node)
    .fetch_one(tx.conn())
    .await?;
    if taken {
        return Err(invalid(
            "role",
            "unique",
            "This role already holds a grant on this tenant and node",
        ));
    }
    let id = Uuid::now_v7();
    let by = Some(caller.principal.user_id);
    sqlx::query(
        "INSERT INTO analytics_grant (id, tenant, role, declarations, org_node, expires_at, note, state, created_by, updated_at, updated_by) \
         VALUES ($1, $2, $3, $4, $5, $6::timestamptz, $7, 'GRANTED', $8, clock_timestamp(), $8)",
    )
    .bind(id)
    .bind(tenant)
    .bind(&role)
    .bind(&names)
    .bind(org_node)
    .bind(expires_at.as_deref())
    .bind(note.as_deref())
    .bind(by)
    .execute(tx.conn())
    .await?;
    let row = find(&mut tx, id, false)
        .await?
        .ok_or_else(|| ApiError::internal(&"a created grant is missing"))?;
    let pending = vec![audit(&state, &mut tx, &caller, &request_id, "analytics-grant.created", &row).await?];
    state
        .emitter
        .outbox()
        .commit_platform(tx, pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    if let Err(error) = render(&state, &row, true).await {
        let mut tx = state.db.begin_platform(TX).await?;
        sqlx::query("DELETE FROM analytics_grant WHERE id = $1")
            .bind(id)
            .execute(tx.conn())
            .await?;
        tx.commit().await?;
        return Err(error);
    }
    Ok(core_authz::error::created(
        json!({"data": resource(&row, &LinkBuilder::new(&slug))}),
    ))
}

/// `PATCH /{slug}/api/admin/analytics-grants/{id}`: `declarations`, `expiresAt` and `note`.
pub async fn update(
    State(state): State<VaultState>,
    head: RequestHead,
    Path((slug, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    admin(&state, &head).await?;
    let uuid = Uuid::try_parse(&id).map_err(|_| not_found(&id))?;
    let attributes = attributes_of(&bytes, Some(&id))?;
    for key in ["role", "tenant", "orgNode", "state"] {
        if attributes.contains_key(key) {
            return Err(invalid(key, "immutable", "This attribute cannot change"));
        }
    }
    let mut tx = state.db.begin_platform(TX).await?;
    let before = find(&mut tx, uuid, true).await?.ok_or_else(|| not_found(&id))?;
    let names = if attributes.contains_key("declarations") {
        declarations(&attributes)?
    } else {
        before.3.clone()
    };
    let expires_at = if attributes.contains_key("expiresAt") {
        expires(&attributes)?
    } else {
        before.5.clone()
    };
    let note = if attributes.contains_key("note") {
        text(&attributes, "note")
    } else {
        before.6.clone()
    };
    sqlx::query(
        "UPDATE analytics_grant SET declarations = $2, expires_at = $3::timestamptz, note = $4, updated_at = clock_timestamp() WHERE id = $1",
    )
    .bind(uuid)
    .bind(&names)
    .bind(expires_at.as_deref())
    .bind(note.as_deref())
    .execute(tx.conn())
    .await?;
    let after = find(&mut tx, uuid, false)
        .await?
        .ok_or_else(|| ApiError::internal(&"an updated grant is missing"))?;
    tx.commit().await?;
    if before.3 != after.3 {
        render(&state, &before, false).await?;
        render(&state, &after, true).await?;
    }
    Ok(document(
        StatusCode::OK,
        json!({"data": resource(&after, &LinkBuilder::new(&slug))}),
    ))
}

/// `DELETE /{slug}/api/admin/analytics-grants/{id}`.
pub async fn delete(
    State(state): State<VaultState>,
    request_id: RequestId,
    head: RequestHead,
    Path((_slug, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let caller = admin(&state, &head).await?;
    let uuid = Uuid::try_parse(&id).map_err(|_| not_found(&id))?;
    let mut tx = state.db.begin_platform(TX).await?;
    let row = find(&mut tx, uuid, false).await?.ok_or_else(|| not_found(&id))?;
    tx.commit().await?;
    render(&state, &row, false).await?;
    let mut tx = state.db.begin_platform(TX).await?;
    sqlx::query("DELETE FROM analytics_grant WHERE id = $1")
        .bind(uuid)
        .execute(tx.conn())
        .await?;
    let pending = vec![audit(&state, &mut tx, &caller, &request_id, "analytics-grant.deleted", &row).await?];
    state
        .emitter
        .outbox()
        .commit_platform(tx, pending)
        .await
        .map_err(|e| ApiError::internal(&e))?;
    Ok(axum::response::IntoResponse::into_response(StatusCode::NO_CONTENT))
}

/// Adds the grants' routes.
pub fn add<S>(routes: kn_service::Routes<S>) -> kn_service::Routes<S>
where
    S: Clone + Send + Sync + 'static,
    VaultState: axum::extract::FromRef<S>,
{
    const LIST: kn_jsonapi::Policy = kn_jsonapi::Policy::new().page().filter();
    routes
        .get_api(PATH, &LIST, core_authz::error::enveloped(list))
        .post_api(PATH, &kn_jsonapi::Policy::NONE, core_authz::error::enveloped(create))
        .get_api(ITEM_PATH, &kn_jsonapi::Policy::NONE, core_authz::error::enveloped(get))
        .patch_api(
            ITEM_PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(update),
        )
        .delete_api(
            ITEM_PATH,
            &kn_jsonapi::Policy::NONE,
            core_authz::error::enveloped(delete),
        )
}
