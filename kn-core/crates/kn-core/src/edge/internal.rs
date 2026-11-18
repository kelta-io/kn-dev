//! The edge's feeds on core (spec p1/10 → Feed, Route check; kn-protocol
//! `openapi/internal/edge.yaml`): `GET /internal/edge-routes` and `GET /internal/edge-route-policies`.
//! kn-edge calls them at startup and on every `kn.config.edge-routes.>` /
//! `kn.config.edge-route-policies.>` delivery and `reloaded`. The edge never routes them. Each
//! checks `KN_INTERNAL_TOKEN` (constant time) before it reads anything (`401`, no body), then reads
//! its platform table in one statement of one `PlatformTx`, so the version and the content are
//! one snapshot. Before `migrate` first wrote a table (no version row) it answers `503`: an edge
//! must not become ready on a table nobody wrote.

use axum::extract::{FromRef, Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use kn_config::Secret;
use kn_db::{Db, DbError};
use kn_service::{Routes, is_internal_caller};
use serde_json::{Value, json};
use std::sync::Arc;

/// `GET` path of the route table.
pub const ROUTES_PATH: &str = "/internal/edge-routes";

/// `GET` path of the route policies.
pub const POLICIES_PATH: &str = "/internal/edge-route-policies";

/// The lifecycle-only tenant policy document feed (never publicly routed).
pub const TENANT_POLICIES_PATH: &str = "/internal/tenants/{id}/edge-route-policies";

/// The label of the reads' `PlatformTx`.
const READ_TX: &str = "internal-edge";

/// The edge feeds' state.
#[derive(Clone)]
pub struct EdgeState {
    db: Db,
    token: Secret<String>,
    authorization: Option<Arc<core_authz::runtime::TenantAuthorization>>,
}

impl std::fmt::Debug for EdgeState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EdgeState").finish_non_exhaustive()
    }
}

impl EdgeState {
    /// Reads `db` for callers that present `token`.
    pub fn new(db: Db, token: Secret<String>) -> Self {
        Self {
            db,
            token,
            authorization: None,
        }
    }

    /// Serves documents from the same usable authorization/metadata bundle as record routes.
    pub fn with_authorization(mut self, authorization: Arc<core_authz::runtime::TenantAuthorization>) -> Self {
        self.authorization = Some(authorization);
        self
    }
}

/// Adds the two feeds to `routes` (core's router supplies the state).
pub fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    EdgeState: FromRef<S>,
{
    routes
        .get(ROUTES_PATH, edge_routes)
        .get(POLICIES_PATH, edge_route_policies)
        .get(TENANT_POLICIES_PATH, tenant_edge_route_policies)
}

/// The route table: its version (`None` before the first write) and every stored route document,
/// sorted by route id (byte order).
pub async fn read_routes(db: &Db) -> Result<(Option<i64>, Value), DbError> {
    let mut tx = db.begin_platform(READ_TX).await?;
    let (version, routes): (Option<i64>, String) = sqlx::query_as(
        "SELECT (SELECT version FROM edge_route_version), \
                COALESCE((SELECT jsonb_agg(route ORDER BY route_id COLLATE \"C\") FROM edge_route), '[]'::jsonb)::text",
    )
    .fetch_one(tx.conn())
    .await?;
    tx.rollback().await?;
    Ok((
        version,
        serde_json::from_str(&routes).unwrap_or(Value::Array(Vec::new())),
    ))
}

/// The route policies: their version and Cedar text, `None` before the first write.
pub async fn read_policies(db: &Db) -> Result<Option<(i64, String)>, DbError> {
    let mut tx = db.begin_platform(READ_TX).await?;
    let row = sqlx::query_as("SELECT version, policies FROM edge_route_policy")
        .fetch_optional(tx.conn())
        .await?;
    tx.rollback().await?;
    Ok(row)
}

fn unavailable(error: &DbError) -> Response {
    tracing::warn!(%error, "read an edge feed");
    (StatusCode::SERVICE_UNAVAILABLE, "edge feed not available").into_response()
}

fn never_written(what: &str) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        format!("the {what} were never written: run migrate"),
    )
        .into_response()
}

/// `GET /internal/edge-routes`: `{"version": <int>, "routes": [ … ]}`.
pub async fn edge_routes(State(state): State<EdgeState>, headers: HeaderMap) -> Response {
    if !is_internal_caller(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match read_routes(&state.db).await {
        Ok((Some(version), routes)) => axum::Json(json!({ "version": version, "routes": routes })).into_response(),
        Ok((None, _)) => never_written("edge routes"),
        Err(error) => unavailable(&error),
    }
}

/// `GET /internal/edge-route-policies`: `{"version": <int>, "policies": "<cedar text>"}`.
pub async fn edge_route_policies(State(state): State<EdgeState>, headers: HeaderMap) -> Response {
    if !is_internal_caller(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match read_policies(&state.db).await {
        Ok(Some((version, policies))) => {
            axum::Json(json!({ "version": version, "policies": policies })).into_response()
        }
        Ok(None) => never_written("edge route policies"),
        Err(error) => unavailable(&error),
    }
}

fn minimum_generation(query: Option<&str>) -> Option<core_authz::snapshot::Generation> {
    let pairs: Vec<_> = url::form_urlencoded::parse(query?.as_bytes()).collect();
    let [(name, value)] = pairs.as_slice() else {
        return None;
    };
    if name != "minGeneration" || value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    core_authz::snapshot::Generation::new(value.parse().ok()?)
}

/// How long a tenant's edge document may wait for its bundle: inside the edge's own 2 s call
/// timeout.
const EDGE_DOCUMENT_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

/// Internal-token verification precedes identifier/query parsing and every database read.
pub async fn tenant_edge_route_policies(
    State(state): State<EdgeState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> Response {
    if !is_internal_caller(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(minimum) = minimum_generation(query.as_deref()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Ok(tenant) = id.parse::<kn_db::TenantId>() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let tenant = match core_tenancy::reads::tenant(&state.db, tenant).await {
        Ok(Some(found)) => {
            // Checked: the token and the tenant's row (kn-dev spec p5/17 C5).
            kn_telemetry::tenant::record(&tracing::Span::current(), tenant.as_uuid());
            found
        }
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => {
            tracing::warn!(%error, "read tenant authorization scope");
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    };
    let Some(authorization) = state.authorization else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    // Spec p2/14 → Read-your-writes: the edge asks for a durable revision this replica may not
    // have heard of yet. Close the bundle to it and wait for the publication, inside the
    // edge's own 2 s call timeout, instead of answering 503 and making the edge ask again. The
    // same budget covers a bundle that is converging after a config event (any `minGeneration`).
    let until = tokio::time::Instant::now() + EDGE_DOCUMENT_WAIT;
    if let Ok(wanted) = i64::try_from(minimum.value())
        && wanted > 0
    {
        authorization
            .at_least_requested(&tenant.scope(), wanted, EDGE_DOCUMENT_WAIT)
            .await;
    }
    let left = until.saturating_duration_since(tokio::time::Instant::now());
    match authorization.edge_document(&tenant.scope(), minimum, left).await {
        Ok(Some(document)) => axum::Json(document).into_response(),
        Ok(None) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        Err(error) => {
            tracing::warn!(%error, "read tenant authorization document");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}

#[cfg(test)]
mod tenant_policy_tests {
    use super::*;

    #[test]
    fn min_generation_is_required_bounded_and_unambiguous() {
        for query in [
            None,
            Some(""),
            Some("minGeneration=-1"),
            Some("minGeneration=9007199254740992"),
            Some("minGeneration=1&minGeneration=2"),
            Some("minGeneration=1&other=2"),
            Some("minGeneration=1.0"),
        ] {
            assert!(minimum_generation(query).is_none(), "{query:?}");
        }
        assert_eq!(minimum_generation(Some("minGeneration=0")).map(|g| g.value()), Some(0));
        assert_eq!(
            minimum_generation(Some("minGeneration=9007199254740991")).map(|g| g.value()),
            Some(9_007_199_254_740_991)
        );
    }
}
