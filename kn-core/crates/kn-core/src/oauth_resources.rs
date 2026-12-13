//! kn-identity's read of a tenant's OAuth resource routes (kn-dev spec p8/07 C11, C13, C21;
//! kn-protocol `openapi/internal/modules.yaml`, schema `schemas/internal/oauth-resource.v1`).
//! **Security path** (CODEOWNERS; kn-dev CLAUDE.md rule 10).
//!
//! `GET /internal/oauth-resources/{tenantId}?resource=<uri>[&caller=<userId>]`: the resource
//! route `resource` names in that tenant ([`core_modules::routes::oauth_resource`]: an `active`
//! install whose served route carries `oauthResource: true` and whose resource URI, built from
//! `platform.public-base-url`, equals `resource` normalized), read in one `TenantTx`; nothing is
//! written. With `caller`, `callerHolds` says whether that `ACTIVE` user holds `API_ACCESS` and the
//! route's permission; an unknown caller is `404`. Behind `KN_INTERNAL_TOKEN` (`401`, no body);
//! every answer but the `200` has no body; `Cache-Control: no-store`.

use axum::extract::{FromRef, Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use core_tenancy::registry::TenantRegistry;
use kn_config::Secret;
use kn_db::{Db, TenantId};
use kn_service::{Routes, is_internal_caller};
use kn_settings::Settings;
use serde_json::json;
use uuid::Uuid;

/// The route.
pub const PATH: &str = "/internal/oauth-resources/{tenantId}";

/// The permission every API caller holds.
const API_ACCESS: &str = "API_ACCESS";
/// The longest `resource` (the contract's `maxLength`).
const MAX_RESOURCE: usize = 2048;

/// The route's state.
#[derive(Clone)]
pub struct OauthResources {
    db: Db,
    tenants: TenantRegistry,
    settings: Settings,
    token: Secret<String>,
}

impl std::fmt::Debug for OauthResources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OauthResources").finish_non_exhaustive()
    }
}

impl OauthResources {
    /// Reads `db` for callers that present `token`; the resource URIs are built from `settings`'
    /// `platform.public-base-url`, read per request.
    pub fn new(db: Db, tenants: TenantRegistry, settings: Settings, token: Secret<String>) -> Self {
        Self {
            db,
            tenants,
            settings,
            token,
        }
    }
}

/// Adds the route.
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    OauthResources: FromRef<S>,
{
    routes.get(PATH, read)
}

/// The query: `resource` exactly once, `caller` at most once, nothing else; `None` is `400`.
pub(crate) fn query(raw: Option<&str>) -> Option<(String, Option<Uuid>)> {
    let mut resource = None;
    let mut caller = None;
    for (name, value) in url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes()) {
        match name.as_ref() {
            "resource" if resource.is_none() => {
                if value.is_empty() || value.len() > MAX_RESOURCE {
                    return None;
                }
                resource = Some(value.into_owned());
            }
            "caller" if caller.is_none() => caller = Some(Uuid::parse_str(&value).ok()?),
            _ => return None,
        }
    }
    Some((resource?, caller))
}

fn status(code: StatusCode) -> Response {
    let mut response = code.into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn read(
    State(state): State<OauthResources>,
    headers: HeaderMap,
    Path(tenant): Path<String>,
    RawQuery(raw): RawQuery,
) -> Response {
    if !is_internal_caller(&headers, &state.token) {
        return status(StatusCode::UNAUTHORIZED);
    }
    let Ok(tenant) = Uuid::parse_str(&tenant) else {
        return status(StatusCode::BAD_REQUEST);
    };
    let Some((resource, caller)) = query(raw.as_deref()) else {
        return status(StatusCode::BAD_REQUEST);
    };
    let Ok(tenant) = TenantId::from_uuid(tenant) else {
        return status(StatusCode::NOT_FOUND);
    };
    let Some(found) = state.tenants.get(tenant).filter(|t| t.is_routable()) else {
        return status(StatusCode::NOT_FOUND);
    };
    let public_base: String = state
        .settings
        .platform()
        .get(core_modules::call::PUBLIC_BASE_URL)
        .unwrap_or_default();
    match answer(&state.db, &found, &public_base, &resource, caller).await {
        Ok(Some(body)) => {
            let mut response = (StatusCode::OK, axum::Json(body)).into_response();
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Ok(None) => status(StatusCode::NOT_FOUND),
        Err(error) => {
            tracing::warn!(error = %error, "the OAuth resource read failed");
            status(StatusCode::SERVICE_UNAVAILABLE)
        }
    }
}

async fn answer(
    db: &Db,
    tenant: &core_tenancy::registry::Tenant,
    public_base: &str,
    resource: &str,
    caller: Option<Uuid>,
) -> Result<Option<serde_json::Value>, String> {
    let mut tx = db
        .begin_tenant_read(&tenant.scope(), kn_db::NodeBinding::root("kn-core:oauth_resources"))
        .await
        .map_err(|e| e.to_string())?;
    let Some(found) = core_modules::routes::oauth_resource(&mut tx, public_base, &tenant.slug, resource)
        .await
        .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    let holds = match caller {
        None => None,
        Some(user) => {
            let Some(principal) = core_authz::principal::read(&mut tx, user, false)
                .await
                .map_err(|e| e.to_string())?
            else {
                return Ok(None);
            };
            Some(principal.status == "ACTIVE" && principal.has(API_ACCESS) && principal.has(&found.permission))
        }
    };
    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(Some(json!({
        "resource": found.resource,
        "moduleId": found.module_id,
        "installId": found.install_id,
        "principalId": found.principal_id,
        "title": found.title,
        "permission": found.permission,
        "callerHolds": holds,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_takes_one_resource_and_at_most_one_caller() {
        let user = Uuid::now_v7();
        let uri = "https%3A%2F%2Fkelta.example.com%2Facme%2Fmodules%2Fkn-mcp";
        assert_eq!(
            query(Some(&format!("resource={uri}"))),
            Some(("https://kelta.example.com/acme/modules/kn-mcp".to_owned(), None))
        );
        assert_eq!(
            query(Some(&format!("resource={uri}&caller={user}"))).map(|q| q.1),
            Some(Some(user))
        );
        let long = "a".repeat(MAX_RESOURCE + 1);
        for bad in [
            String::new(),
            format!("caller={user}"),
            "resource=".to_owned(),
            format!("resource={uri}&resource={uri}"),
            format!("resource={uri}&caller=x"),
            format!("resource={uri}&other=1"),
            format!("resource={long}"),
        ] {
            assert_eq!(query(Some(&bad)), None, "{bad}");
        }
    }
}
