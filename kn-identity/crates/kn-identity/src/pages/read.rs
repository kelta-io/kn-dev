//! The sign-in data read of a tenant page render (kn-dev spec p5/02 → Which read): per request, no
//! cache (C7). The sign-in form, its post and direct login fail closed on a failed read; every other
//! tenant page falls back to the built-in look and the packaged copy, with its usual status.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::http::{HeaderMap, header};
use uuid::Uuid;

use super::Pages;
use super::copy::locales;
use crate::core_client::sign_in::{Query, SignInData, SignInDataError};
use crate::web::{Identity, TenantCtx, pairs, single};

/// How often one tenant's failed read is logged.
pub const LOG_EVERY: Duration = Duration::from_secs(60);

/// The log events of a failed read.
pub const UNAVAILABLE_EVENT: &str = "sign-in-data.unavailable";
/// A `404` without the tenant-not-active body: a core without the route.
pub const ROUTE_MISSING_EVENT: &str = "sign-in-data.route-missing";
/// A `400` to the locale list: a kn-identity bug.
pub const LOCALES_REFUSED_EVENT: &str = "sign-in-data.locales-refused";
/// A tenant core reports not `ACTIVE`.
pub const NOT_ACTIVE_EVENT: &str = "sign-in-data.tenant-not-active";
/// A tenant without any `auth-methods` row.
pub const UNSEEDED_EVENT: &str = "sign-in-data.unseeded";

/// At most one log line per tenant and event per [`LOG_EVERY`].
#[derive(Debug, Default)]
pub struct Throttle(Mutex<HashMap<(Uuid, &'static str), Instant>>);

impl Throttle {
    /// Whether to log `event` for `tenant` now (and, if so, when it was logged).
    pub fn due(&self, tenant: Uuid, event: &'static str) -> bool {
        let now = Instant::now();
        let Ok(mut last) = self.0.lock() else {
            return true;
        };
        last.retain(|_, at| now.duration_since(*at) < LOG_EVERY);
        if last.contains_key(&(tenant, event)) {
            return false;
        }
        last.insert((tenant, event), now);
        true
    }
}

/// The normalized locales of a request: `ui_locales` (the pending request's, when there is one),
/// then the `Accept-Language` header.
pub fn request_locales(headers: &HeaderMap, ui_locales: Option<&str>) -> Vec<String> {
    let accept = headers.get(header::ACCEPT_LANGUAGE).and_then(|v| v.to_str().ok());
    locales(ui_locales, accept)
}

/// The `ui_locales` of a pending request's original authorize URL.
pub fn ui_locales_of(authorize_url: &str) -> Option<String> {
    let (_, query) = authorize_url.split_once('?')?;
    single(&pairs(query), "ui_locales").ok().flatten().map(str::to_owned)
}

/// Why a read gave no data a page may use.
#[derive(Debug, PartialEq, Eq)]
pub enum Unreadable {
    /// Any failure; logged (throttled).
    Failed,
}

/// Reads `ctx`'s sign-in data. A failure is logged once per tenant per minute: `WARN`
/// `sign-in-data.unavailable`, `ERROR` `sign-in-data.route-missing` (a core older than this
/// slice), `ERROR` for a refused locale list, `INFO` for a tenant core reports not active. A tenant
/// without any method row (`seeded: false`) answers its data: the form callers refuse it.
pub async fn sign_in_data(state: &Identity, ctx: &TenantCtx, locales: &[String]) -> Result<SignInData, Unreadable> {
    sign_in_data_at(state, ctx, None, locales).await
}

/// [`sign_in_data`] at the branding node `node` ([`super::branding_node`], kn-dev spec p9/08 R14,
/// R15): its theme, copy and brand name. `None` is the root. The methods are the tenant's at any
/// node, so a node changes only what the page shows (R16).
pub async fn sign_in_data_at(
    state: &Identity,
    ctx: &TenantCtx,
    node: Option<Uuid>,
    locales: &[String],
) -> Result<SignInData, Unreadable> {
    sign_in_data_for(state, ctx, Query::branded(node), locales).await
}

/// [`sign_in_data`] for `query`: the branding node, and (kn-dev spec p9/09 R20, R21) the
/// discovery node and a mail domain to discover.
pub async fn sign_in_data_for(
    state: &Identity,
    ctx: &TenantCtx,
    query: Query<'_>,
    locales: &[String],
) -> Result<SignInData, Unreadable> {
    let tenant = ctx.id();
    let query = Query {
        org_node: query.org_node.filter(|node| *node != tenant),
        discovery_node: query.discovery_node.filter(|node| *node != tenant),
        ..query
    };
    let error = match state.core.sign_in_data(tenant, query, locales).await {
        Ok(data) => {
            if !data.seeded && state.sign_in_log.due(tenant, UNSEEDED_EVENT) {
                tracing::error!(event = UNSEEDED_EVENT, tenant_id = %tenant, "sign-in data: the tenant has no sign-in method rows");
            }
            return Ok(data);
        }
        Err(error) => error,
    };
    match &error {
        SignInDataError::RouteMissing => {
            if state.sign_in_log.due(tenant, ROUTE_MISSING_EVENT) {
                tracing::error!(event = ROUTE_MISSING_EVENT, tenant_id = %tenant, "sign-in data: core has no sign-in route (deploy core first)");
            }
        }
        SignInDataError::LocalesRefused => {
            if state.sign_in_log.due(tenant, LOCALES_REFUSED_EVENT) {
                tracing::error!(event = LOCALES_REFUSED_EVENT, tenant_id = %tenant, "sign-in data: core refused the locale list");
            }
        }
        SignInDataError::TenantNotActive => {
            if state.sign_in_log.due(tenant, NOT_ACTIVE_EVENT) {
                tracing::info!(event = NOT_ACTIVE_EVENT, tenant_id = %tenant, "sign-in data: the tenant is not active");
            }
        }
        SignInDataError::Unavailable(reason) => {
            if state.sign_in_log.due(tenant, UNAVAILABLE_EVENT) {
                tracing::warn!(event = UNAVAILABLE_EVENT, tenant_id = %tenant, %reason, "sign-in data unavailable");
            }
        }
    }
    Err(Unreadable::Failed)
}

/// The pages of `ctx`'s tenant for a page other than the sign-in form: themed and in the
/// tenant's copy when the read works, else the built-in look and the packaged copy (fail open).
pub async fn tenant_pages(state: &Identity, ctx: &TenantCtx, headers: &HeaderMap) -> Pages {
    tenant_pages_at(state, ctx, headers, None).await
}

/// [`tenant_pages`] branded by `node` ([`super::branding_node`]; `None`: the root).
pub async fn tenant_pages_at(state: &Identity, ctx: &TenantCtx, headers: &HeaderMap, node: Option<Uuid>) -> Pages {
    tenant_pages_in(state, ctx, node, &request_locales(headers, None)).await
}

/// [`tenant_pages_at`] with these locales.
pub async fn tenant_pages_in(state: &Identity, ctx: &TenantCtx, node: Option<Uuid>, locales: &[String]) -> Pages {
    match sign_in_data_at(state, ctx, node, locales).await {
        Ok(data) => state.pages.for_data(&ctx.tenant.name, &data),
        Err(Unreadable::Failed) => state.pages.for_tenant(&ctx.tenant.name),
    }
}
