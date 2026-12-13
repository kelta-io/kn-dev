//! kn-identity's read of connected apps (kn-dev spec p5/08 C4; kn-protocol
//! `openapi/internal/core.yaml`, schema `schemas/internal/connected-app.v1`). **Security path**
//! (CODEOWNERS; kn-dev CLAUDE.md rule 10).
//!
//! - `GET /internal/connected-apps?filter[tenant]=&page[after]=&page[size]=`: every routable
//!   tenant's apps (or one tenant's), by tenant id then app id, one `TenantTx` per tenant (rule 4).
//!   `page[size]` is 1–500 (default 500); `page[after]` is the last row's `<tenantId>.<appId>`,
//!   which the answer's `next` holds while more rows may follow.
//! - `GET /internal/connected-apps/{tenantId}/{appId}?caller={userId}`: one row, read in that
//!   tenant's `TenantTx`, with `callerCovers` when `caller` is given: whether that user holds every
//!   grant in the app's `permissions` now (C13's bound, `core_modules::connected_apps::covers`).
//!   `404` for an unknown app or a tenant that is not routable.
//!
//! Behind `KN_INTERNAL_TOKEN` (`401`, no body); `Cache-Control: no-store`. A row never holds a
//! secret or `permissions`.

use std::sync::Arc;

use axum::extract::{FromRef, Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_authz::error::{ApiError, json};
use core_model::SystemCollectionRegistry;
use core_tenancy::registry::TenantRegistry;
use kn_config::Secret;
use kn_db::{Db, TenantId};
use kn_service::{Routes, is_internal_caller};
use serde_json::{Value, json};
use uuid::Uuid;

/// The list route.
pub const LIST_PATH: &str = "/internal/connected-apps";
/// The one-row route.
pub const ONE_PATH: &str = "/internal/connected-apps/{tenantId}/{appId}";

/// The routes' state.
#[derive(Clone)]
pub struct AppsState {
    db: Db,
    registry: Arc<SystemCollectionRegistry>,
    tenants: TenantRegistry,
    token: Secret<String>,
}

impl std::fmt::Debug for AppsState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppsState").finish_non_exhaustive()
    }
}

impl AppsState {
    /// Reads `db` for callers that present `token`.
    pub fn new(
        db: Db,
        registry: Arc<SystemCollectionRegistry>,
        tenants: TenantRegistry,
        token: Secret<String>,
    ) -> Self {
        Self {
            db,
            registry,
            tenants,
            token,
        }
    }
}

impl AppsState {
    /// The database, the tenant registry and the internal token, for the other internal reads
    /// kn-identity makes (kn-dev spec p8/07 C11's `oauth_resources`).
    pub(crate) fn parts(&self) -> (Db, TenantRegistry, Secret<String>) {
        (self.db.clone(), self.tenants.clone(), self.token.clone())
    }
}

/// Adds both routes.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    AppsState: FromRef<S>,
{
    routes.get(LIST_PATH, list).get(ONE_PATH, one)
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The list's query.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ListQuery {
    /// `filter[tenant]`.
    pub tenant: Option<Uuid>,
    /// `page[after]`.
    pub after: Option<(Uuid, Uuid)>,
    /// `page[size]`.
    pub size: i64,
}

/// Parses the list's query; `None` for one core cannot read (`400`).
pub fn list_query(raw: Option<&str>) -> Option<ListQuery> {
    let mut query = ListQuery {
        size: core_modules::connected_apps::MAX_PAGE,
        ..ListQuery::default()
    };
    let mut seen = std::collections::BTreeSet::new();
    for (name, value) in url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes()) {
        if !seen.insert(name.clone().into_owned()) {
            return None;
        }
        match name.as_ref() {
            "filter[tenant]" => query.tenant = Some(Uuid::parse_str(&value).ok()?),
            "page[after]" => {
                let (tenant, app) = value.split_once('.')?;
                query.after = Some((Uuid::parse_str(tenant).ok()?, Uuid::parse_str(app).ok()?));
            }
            "page[size]" => {
                let size: i64 = value.parse().ok()?;
                if !(1..=core_modules::connected_apps::MAX_PAGE).contains(&size) {
                    return None;
                }
                query.size = size;
            }
            _ => return None,
        }
    }
    Some(query)
}

async fn list(
    State(state): State<AppsState>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Result<Response, ApiError> {
    if !is_internal_caller(&headers, &state.token) {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    }
    let query = list_query(raw.as_deref()).ok_or_else(|| ApiError::invalid("The query is not valid"))?;
    let snapshot = state.tenants.snapshot();
    let mut tenants: Vec<_> = snapshot
        .routable()
        .filter(|t| query.tenant.is_none_or(|id| t.id.as_uuid() == id))
        .filter(|t| query.after.is_none_or(|(after, _)| t.id.as_uuid() >= after))
        .cloned()
        .collect();
    tenants.sort_by_key(|t| t.id.as_uuid());
    let mut rows: Vec<Value> = Vec::new();
    let mut last: Option<(Uuid, Uuid)> = None;
    let mut full = false;
    for tenant in tenants {
        let want = query.size - i64::try_from(rows.len()).unwrap_or(i64::MAX);
        if want <= 0 {
            full = true;
            break;
        }
        let after = query
            .after
            .filter(|(t, _)| *t == tenant.id.as_uuid())
            .map(|(_, app)| app);
        let mut tx = state
            .db
            .begin_tenant(&tenant.scope(), kn_db::NodeBinding::root("kn-core:connected_apps"))
            .await?;
        let page = core_modules::connected_apps::page(&mut tx, after, want).await?;
        tx.commit().await?;
        for (app, row) in page {
            last = Some((tenant.id.as_uuid(), app));
            rows.push(row);
        }
    }
    full |= i64::try_from(rows.len()).unwrap_or(i64::MAX) >= query.size;
    let next = last
        .filter(|_| full)
        .map(|(tenant, app)| Value::String(format!("{tenant}.{app}")));
    Ok(no_store(json(StatusCode::OK, json!({ "data": rows, "next": next }))))
}

fn caller_of(raw: Option<&str>) -> Option<Option<Uuid>> {
    let mut caller = None;
    for (name, value) in url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes()) {
        if name != "caller" || caller.is_some() {
            return None;
        }
        caller = Some(Uuid::parse_str(&value).ok()?);
    }
    Some(caller)
}

async fn one(
    State(state): State<AppsState>,
    headers: HeaderMap,
    Path((tenant, app)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
) -> Result<Response, ApiError> {
    if !is_internal_caller(&headers, &state.token) {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    }
    let tenant = Uuid::parse_str(&tenant).map_err(|_| ApiError::invalid("tenantId is not a UUID"))?;
    let app = Uuid::parse_str(&app).map_err(|_| ApiError::invalid("appId is not a UUID"))?;
    let caller = caller_of(raw.as_deref()).ok_or_else(|| ApiError::invalid("The query is not valid"))?;
    let not_found = || ApiError::not_found("Connected app not found");
    let tenant = TenantId::from_uuid(tenant).map_err(|_| not_found())?;
    let Some(found) = state.tenants.get(tenant).filter(|t| t.is_routable()) else {
        return Err(not_found());
    };
    let caller = match caller {
        Some(user) => Some((user, core_authz::principal::grant_held(&state.db, tenant, user).await?)),
        None => None,
    };
    let mut tx = state
        .db
        .begin_tenant(&found.scope(), kn_db::NodeBinding::root("kn-core:connected_apps"))
        .await?;
    let row = core_modules::connected_apps::one(&mut tx, &state.registry, app, caller).await?;
    tx.commit().await?;
    match row {
        Some(row) => Ok(no_store(json(StatusCode::OK, row))),
        None => Err(not_found()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_query_reads_the_filter_and_the_page() {
        let tenant = Uuid::now_v7();
        let app = Uuid::now_v7();
        let raw = format!("filter%5Btenant%5D={tenant}&page%5Bafter%5D={tenant}.{app}&page%5Bsize%5D=10");
        assert_eq!(
            list_query(Some(&raw)),
            Some(ListQuery {
                tenant: Some(tenant),
                after: Some((tenant, app)),
                size: 10
            })
        );
        assert_eq!(list_query(None).map(|q| q.size), Some(500));
        for bad in [
            "page%5Bsize%5D=0",
            "page%5Bsize%5D=501",
            "page%5Bafter%5D=x",
            "other=1",
            "page%5Bsize%5D=1&page%5Bsize%5D=2",
        ] {
            assert_eq!(list_query(Some(bad)), None, "{bad}");
        }
    }

    #[test]
    fn caller_is_one_uuid_or_none() {
        let user = Uuid::now_v7();
        assert_eq!(caller_of(None), Some(None));
        assert_eq!(caller_of(Some(&format!("caller={user}"))), Some(Some(user)));
        assert_eq!(caller_of(Some("caller=x")), None);
        assert_eq!(caller_of(Some("other=1")), None);
    }
}
