//! `GET /internal/settings/layers` (spec p1/04 → Internal layers endpoint, C21; kn-protocol
//! `openapi/internal/settings.yaml`): the platform layers read in one `PlatformTx`, and a
//! tenant's layer read in that tenant's own `TenantTx`, both from the database
//! ([`DbLayers`]), never from core's registry or snapshot cache. Authenticated with
//! `KN_INTERNAL_TOKEN` before anything else is read.
//!
//! A reader reacts to a `ConfigChanged` that the outbox published after the write committed, so
//! a database read always sees that write, on every core pod and in every topology. Core's own
//! registry is applied by its own handler for the same event, and nothing orders the two
//! handlers: answering from the registry handed the reader the old value (spec p1/04 §9). The
//! registry stays core's own: this endpoint only reads, so rule 3 is untouched.

use std::time::Duration;

use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use kn_config::{Live, Secret};
use kn_db::TenantId;
use kn_service::Routes;
use kn_settings::{LAYERS_PATH, LayerSource as _, Layers, Registry, SettingsError, TenantSnapshot};
use uuid::Uuid;

use crate::layers::DbLayers;

/// The handler's state.
#[derive(Clone)]
pub struct LayersState {
    layers: DbLayers,
    deadline: Live<Duration>,
    token: Secret<String>,
}

impl std::fmt::Debug for LayersState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LayersState").finish_non_exhaustive()
    }
}

impl LayersState {
    /// Reads `layers` for callers that present `token`; each read is bounded by `deadline`, read
    /// at every request (agent guide rule 8).
    pub fn new(layers: DbLayers, deadline: impl Into<Live<Duration>>, token: Secret<String>) -> Self {
        Self {
            layers,
            deadline: deadline.into(),
            token,
        }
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

/// The answer under `prefixes`, read from the database. The platform layers pass through a
/// [`Registry`] and the tenant layer through a [`TenantSnapshot`], as a consumer's would, so the
/// answer has the shape the registry answered before: undefined keys and unknown tiers dropped,
/// values in key order.
async fn read(layers: &DbLayers, prefixes: &[String], tenant: Option<TenantId>) -> Result<Layers, SettingsError> {
    let mut answer = Registry::from_layers(layers.platform().await?).to_layers(prefixes);
    if let Some(tenant) = tenant {
        let layer = layers.tenant(tenant).await?;
        answer.tenant = Some(TenantSnapshot::new(tenant, layer).to_layer(prefixes));
    }
    Ok(answer)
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
    match tokio::time::timeout(state.deadline.get(), read(&state.layers, &prefixes, tenant)).await {
        Ok(Ok(answer)) => axum::Json(answer).into_response(),
        Ok(Err(error)) => {
            tracing::warn!(%error, tenant = ?tenant, "read the settings layers");
            (StatusCode::SERVICE_UNAVAILABLE, "settings not available").into_response()
        }
        Err(_) => {
            tracing::warn!(tenant = ?tenant, "read the settings layers: past the request deadline");
            (StatusCode::SERVICE_UNAVAILABLE, "settings read timed out").into_response()
        }
    }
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
