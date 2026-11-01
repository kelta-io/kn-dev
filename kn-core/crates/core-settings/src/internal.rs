//! `GET /internal/settings/layers` (spec p1/04 → Internal layers endpoint, C21; kn-protocol
//! `openapi/internal/settings.yaml`): the platform layers from the registry (no database read),
//! and a tenant's layer from its snapshot (loaded in that tenant's own `TenantTx`). Authenticated
//! with `KN_INTERNAL_TOKEN` before anything else is read.

use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use kn_config::Secret;
use kn_db::TenantId;
use kn_service::Routes;
use kn_settings::{LAYERS_PATH, Settings};
use uuid::Uuid;

/// The handler's state.
#[derive(Clone)]
pub struct LayersState {
    settings: Settings,
    token: Secret<String>,
}

impl std::fmt::Debug for LayersState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LayersState").finish_non_exhaustive()
    }
}

impl LayersState {
    /// Serves `settings` to callers that present `token`.
    pub fn new(settings: Settings, token: Secret<String>) -> Self {
        Self { settings, token }
    }
}

/// Adds the internal settings routes to `routes` (core's router supplies the state).
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    LayersState: axum::extract::FromRef<S>,
{
    routes.get(LAYERS_PATH, layers)
}

/// The repeated `prefix` values and the `tenantId` of a query string.
fn parse_query(query: Option<&str>) -> Result<(Vec<String>, Option<TenantId>), &'static str> {
    let mut prefixes = Vec::new();
    let mut tenant = None;
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        match name.as_ref() {
            "prefix" if value.len() <= 128 => prefixes.push(value.into_owned()),
            "prefix" => return Err("a prefix is longer than 128 characters"),
            "tenantId" => {
                let id: Uuid = value.parse().map_err(|_| "tenantId is not a UUID")?;
                tenant = Some(TenantId::from_uuid(id).map_err(|_| "tenantId is not a tenant id")?);
            }
            _ => {}
        }
    }
    Ok((prefixes, tenant))
}

/// `GET /internal/settings/layers`.
pub async fn layers(State(state): State<LayersState>, headers: HeaderMap, RawQuery(query): RawQuery) -> Response {
    if !kn_service::is_internal_caller(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let (prefixes, tenant) = match parse_query(query.as_deref()) {
        Ok(parsed) => parsed,
        Err(problem) => return (StatusCode::BAD_REQUEST, problem).into_response(),
    };
    if !state.settings.is_loaded() {
        return (StatusCode::SERVICE_UNAVAILABLE, "settings not loaded").into_response();
    }
    let mut answer = state.settings.registry().to_layers(&prefixes);
    if let Some(tenant) = tenant {
        match state.settings.tenant(tenant).await {
            Ok(view) => answer.tenant = view.snapshot().map(|s| s.to_layer(&prefixes)),
            Err(error) => {
                tracing::warn!(%error, %tenant, "load a tenant's settings for the layers endpoint");
                return (StatusCode::SERVICE_UNAVAILABLE, "tenant settings not available").into_response();
            }
        }
    }
    axum::Json(answer).into_response()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn query_grammar() {
        let t = Uuid::now_v7();
        let (p, id) = parse_query(Some(&format!("prefix=edge.&prefix=identity.&tenantId={t}"))).unwrap();
        assert_eq!(p, ["edge.", "identity."]);
        assert_eq!(id.unwrap().as_uuid(), t);
        assert_eq!(parse_query(None).unwrap(), (Vec::new(), None));
        assert!(parse_query(Some("tenantId=nope")).is_err());
    }
}
