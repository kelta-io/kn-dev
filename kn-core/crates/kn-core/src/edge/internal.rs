//! The edge's feeds on core (spec p1/10 → Feed, Route check; kn-protocol
//! `openapi/internal/edge.yaml`): `GET /internal/edge-routes` and `GET /internal/edge-route-policies`.
//! kn-edge calls them at startup and on every `kn.config.edge-routes.>` /
//! `kn.config.edge-route-policies.>` delivery and `reloaded`. The edge never routes them. Each
//! checks `KN_INTERNAL_TOKEN` (constant time) before it reads anything (`401`, no body), then reads
//! its platform table in one statement of one `PlatformTx`, so the version and the content are
//! one snapshot. Before `migrate` first wrote a table (no version row) it answers `503`: an edge
//! must not become ready on a table nobody wrote.

use axum::extract::{FromRef, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use kn_config::Secret;
use kn_db::{Db, DbError};
use kn_service::{Routes, is_internal_caller};
use serde_json::{Value, json};

/// `GET` path of the route table.
pub const ROUTES_PATH: &str = "/internal/edge-routes";

/// `GET` path of the route policies.
pub const POLICIES_PATH: &str = "/internal/edge-route-policies";

/// The label of the reads' `PlatformTx`.
const READ_TX: &str = "internal-edge";

/// The edge feeds' state.
#[derive(Clone)]
pub struct EdgeState {
    db: Db,
    token: Secret<String>,
}

impl std::fmt::Debug for EdgeState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EdgeState").finish_non_exhaustive()
    }
}

impl EdgeState {
    /// Reads `db` for callers that present `token`.
    pub fn new(db: Db, token: Secret<String>) -> Self {
        Self { db, token }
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
