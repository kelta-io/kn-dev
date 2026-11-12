//! Database tests of slice p1/10's core part (spec p1/10 → Sources, Validation, Feed, Route
//! check; X1): `migrate`'s `edge-routes` and `edge-route-policies` steps and the two feeds.

#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use kn_db::DbOptions;
use kn_db::migrate::{MigrateError, Step};
use kn_db::testing::TestDatabase;
use kn_routes::{Route, RoutesFile};
use serde_json::{Value, json};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use super::internal::{self, EdgeState};
use super::*;
use crate::testing::{INTERNAL_TOKEN, Running, migrate, migrated, nats};

/// The platform events of `resource`: (change, version), in commit order.
async fn events(tdb: &TestDatabase, resource: &str) -> Vec<(String, i64)> {
    let mut admin = tdb.admin().await;
    let rows: Vec<(Vec<u8>,)> = sqlx::query_as("SELECT payload FROM platform_outbox WHERE kind = $1 ORDER BY seq")
        .bind(format!("kn.config.{resource}.changed"))
        .fetch_all(&mut admin)
        .await
        .unwrap();
    rows.iter()
        .map(|(payload,)| {
            let e: Value = serde_json::from_slice(payload).unwrap();
            assert_eq!(e["tenantId"], Value::Null, "a platform event");
            assert_eq!(e["payload"]["collection"], resource);
            (
                e["payload"]["change"].as_str().unwrap().to_owned(),
                e["payload"]["version"].as_i64().unwrap(),
            )
        })
        .collect()
}

/// The stored route documents by id, and the table's version.
async fn stored(tdb: &TestDatabase) -> (Option<i64>, Value) {
    internal::read_routes(&tdb.db()).await.unwrap()
}

/// `routes` as the feed answers them: sorted by id.
fn documents(mut routes: Vec<Route>) -> Value {
    routes.sort_by(|a, b| a.id.cmp(&b.id));
    serde_json::to_value(routes).unwrap()
}

fn file(json: Value) -> RoutesFile {
    RoutesFile::parse(json.to_string().as_bytes()).unwrap()
}

fn core_file() -> RoutesFile {
    RoutesFile::parse(CORE_ROUTES.as_bytes()).unwrap()
}

/// Runs `steps` as `migrate` does (no NATS step), returning its error.
async fn run(tdb: &TestDatabase, steps: &[Step]) -> Result<(), MigrateError> {
    kn_db::migrate::run(
        &tdb.database(),
        &[crate::schema::migrations()],
        steps,
        &DbOptions::default(),
    )
    .await
    .map(drop)
}

/// X1, Sources, Feed: `migrate` writes every declared route and the policy set once (version 1,
/// one platform event each); a second run changes nothing and emits nothing.
#[sqlx::test(migrations = false)]
async fn migrate_applies_routes_and_policies_once(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let (version, routes) = stored(&tdb).await;
    assert_eq!(version, Some(1));
    assert_eq!(routes, documents(declared_routes().unwrap()));
    assert_eq!(
        internal::read_policies(&tdb.db()).await.unwrap(),
        Some((1, route_policies()))
    );
    assert_eq!(events(&tdb, ROUTES_RESOURCE).await, [("created".to_owned(), 1)]);
    assert_eq!(events(&tdb, POLICIES_RESOURCE).await, [("created".to_owned(), 1)]);

    migrate(&tdb).await;
    assert_eq!(stored(&tdb).await, (Some(1), routes));
    assert_eq!(
        apply_routes(&tdb.db(), &routes_files().unwrap()).await.unwrap().items,
        []
    );
    let again = apply_policies(&tdb.db(), &route_policies()).await.unwrap();
    assert_eq!(
        again,
        PoliciesOutcome {
            changed: false,
            version: 1
        }
    );
    assert_eq!(events(&tdb, ROUTES_RESOURCE).await.len(), 1, "a rerun emits nothing");
    assert_eq!(events(&tdb, POLICIES_RESOURCE).await.len(), 1, "a rerun emits nothing");
}

/// Sources: an owner's set is replaced (a route it no longer declares is deleted, a changed one
/// updated); other owners' routes stay; the version grows by one with one event.
#[sqlx::test(migrations = false)]
async fn a_changed_set_replaces_the_owners_routes(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let mut core = core_file();
    core.routes.retain(|r| r.id != "core.api.tenants.one");
    let admin = core.routes.iter_mut().find(|r| r.id == "core.api.admin").unwrap();
    admin.tags.push("audited".to_owned());
    let outcome = apply_routes(&tdb.db(), std::slice::from_ref(&core)).await.unwrap();
    assert_eq!(outcome.version, 2);
    let actions: Vec<(&str, RouteAction)> = outcome.items.iter().map(|i| (i.route.as_str(), i.action)).collect();
    assert_eq!(
        actions,
        [
            ("core.api.tenants.one", RouteAction::Delete),
            ("core.api.admin", RouteAction::Update)
        ]
    );
    let mut expected: Vec<Route> = declared_routes()
        .unwrap()
        .into_iter()
        .filter(|r| r.owner != CORE_OWNER)
        .collect();
    expected.extend(core.into_routes());
    assert_eq!(stored(&tdb).await, (Some(2), documents(expected)));
    assert_eq!(
        events(&tdb, ROUTES_RESOURCE).await,
        [("created".to_owned(), 1), ("updated".to_owned(), 2)]
    );

    // The declared files put it back.
    migrate(&tdb).await;
    let (version, routes) = stored(&tdb).await;
    assert_eq!((version, routes), (Some(3), documents(declared_routes().unwrap())));
}

/// Validation, finding 9: the whole resulting table is validated inside the transaction; a refused
/// table fails the step naming the route ids and commits nothing (no row, no version, no event).
#[sqlx::test(migrations = false)]
async fn a_refused_table_commits_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let before = stored(&tdb).await;
    // Another owner's route with core.api's pattern (a conflict), and a route reusing an id.
    let conflicting = file(json!({
        "formatVersion": 1,
        "owner": "kn-test",
        "routes": [
            {"id": "test.shadow", "base": "root", "tenant": true, "path": "/api/**",
             "target": {"service": "kn-core"}, "auth": "required"},
            {"id": "edge.robots", "base": "root", "tenant": false, "path": "/robots2.txt",
             "target": {"handler": "robots"}, "auth": "public"},
            {"id": "test.exposed", "base": "root", "tenant": true, "path": "/internal/**",
             "target": {"service": "kn-core"}, "auth": "public"}
        ]
    }));
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let step = routes_step_with(
        Ok(vec![conflicting]),
        Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_owned())),
    );
    let error = run(&tdb, &[step]).await.unwrap_err();
    let failures = error.lines();
    assert!(
        matches!(error, MigrateError::Step { step: ROUTES_STEP, .. }),
        "{failures:?}"
    );
    assert!(
        failures
            .iter()
            .all(|l| l.starts_with("step edge-routes: route table refused: ")),
        "{failures:?}"
    );
    for ids in ["core.api, test.shadow", "edge.robots", "test.exposed"] {
        assert!(failures.iter().any(|l| l.contains(ids)), "{ids} in {failures:?}");
    }
    assert!(lines.lock().unwrap().is_empty(), "no report of a refused table");
    assert_eq!(stored(&tdb).await, before, "nothing committed");
    assert_eq!(events(&tdb, ROUTES_RESOURCE).await.len(), 1, "no event");

    // A file that does not parse fails the step before any transaction.
    let step = routes_step_with(Err(vec!["broken.json: not JSON".to_owned()]), Arc::new(|_: &str| {}));
    let error = run(&tdb, &[step]).await.unwrap_err();
    assert_eq!(error.lines(), ["step edge-routes: broken.json: not JSON"]);
}

/// P2/13 R12: the migration uses the shared ownership list and refuses an unlisted target.
#[sqlx::test(migrations = false)]
async fn unlisted_api_prefix_fails_the_migration(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let before = stored(&tdb).await;
    let unlisted = file(json!({
        "formatVersion": 1, "owner": "kn-test", "routes": [
            {"id": "test.unlisted", "base": "root", "tenant": true, "path": "/api/unlisted/**",
             "target": {"service": "kn-identity"}, "auth": "required"}
        ]
    }));
    let step = routes_step_with(Ok(vec![unlisted]), Arc::new(|_: &str| {}));
    let error = run(&tdb, &[step]).await.unwrap_err();
    assert!(
        error
            .lines()
            .iter()
            .any(|line| line.contains("/api/unlisted is not listed for kn-identity"))
    );
    assert_eq!(stored(&tdb).await, before);
    assert_eq!(events(&tdb, ROUTES_RESOURCE).await.len(), 1);
}

/// Route check, finding 29: a policy set that fails strict validation fails the step and commits
/// nothing; a changed set gets a new version and one event.
#[sqlx::test(migrations = false)]
async fn policies_are_validated_and_versioned(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let unknown = "permit (principal, action == Action::\"route\", resource) when { principal.role == \"x\" };";
    let step = policies_step_with(unknown.to_owned(), Arc::new(|_: &str| {}));
    let error = run(&tdb, &[step]).await.unwrap_err();
    assert!(
        error
            .lines()
            .iter()
            .all(|l| l.starts_with("step edge-route-policies: route policies refused: ")),
        "{:?}",
        error.lines()
    );
    let error = apply_policies(&tdb.db(), "").await.unwrap_err();
    assert_eq!(
        error.iter().collect::<Vec<_>>(),
        ["route policies refused: the policy set is empty"]
    );
    assert_eq!(
        internal::read_policies(&tdb.db()).await.unwrap(),
        Some((1, route_policies()))
    );

    let changed = format!("{}\n// changed\n", route_policies());
    let outcome = apply_policies(&tdb.db(), &changed).await.unwrap();
    assert_eq!(
        outcome,
        PoliciesOutcome {
            changed: true,
            version: 2
        }
    );
    assert_eq!(internal::read_policies(&tdb.db()).await.unwrap(), Some((2, changed)));
    assert_eq!(
        events(&tdb, POLICIES_RESOURCE).await,
        [("created".to_owned(), 1), ("updated".to_owned(), 2)]
    );
}

fn token(value: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        axum::http::header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {value}")).unwrap(),
    );
    headers
}

async fn body(response: axum::response::Response) -> (StatusCode, String) {
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

/// Feed: before `migrate` first wrote a table, its feed answers 503, so no edge becomes ready
/// on a table nobody wrote; the token is checked first.
#[sqlx::test(migrations = false)]
async fn feeds_answer_503_before_the_first_write(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = TestDatabase::provision(pool, connect).await;
    kn_db::migrate::run(
        &tdb.database(),
        &[crate::schema::migrations()],
        &[],
        &DbOptions::default(),
    )
    .await
    .unwrap();
    let state = EdgeState::new(tdb.db(), kn_config::Secret::new(INTERNAL_TOKEN.to_owned()));
    let (status, text) = body(internal::edge_routes(State(state.clone()), token(INTERNAL_TOKEN)).await).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{text}");
    let (status, _) = body(internal::edge_route_policies(State(state.clone()), token(INTERNAL_TOKEN)).await).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (status, text) = body(internal::edge_routes(State(state), token("wrong")).await).await;
    assert_eq!((status, text.as_str()), (StatusCode::UNAUTHORIZED, ""));
}

/// Feed, Internal calls: the core listener serves both feeds to callers with
/// `KN_INTERNAL_TOKEN` (401 and no body otherwise), with the stored documents sorted by id.
#[sqlx::test(migrations = false)]
async fn feeds_answer_the_internal_caller(pool: PgPoolOptions, connect: PgConnectOptions) {
    let tdb = migrated(pool, connect).await;
    let (_server, nats) = nats().await;
    let running = Running::start(tdb.db(), nats).await;
    running.wait_ready().await;
    let http = reqwest::Client::new();
    for path in [internal::ROUTES_PATH, internal::POLICIES_PATH] {
        for token in [None, Some("wrong-token")] {
            let mut request = http.get(running.url(path));
            if let Some(token) = token {
                request = request.bearer_auth(token);
            }
            let response = request.send().await.unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path} {token:?}");
            assert!(response.bytes().await.unwrap().is_empty(), "no body");
        }
    }
    let get = |path: &'static str| http.get(running.url(path)).bearer_auth(INTERNAL_TOKEN).send();
    let response = get(internal::ROUTES_PATH).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let table: Value = serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
    assert_eq!(
        table,
        json!({"version": 1, "routes": documents(declared_routes().unwrap())})
    );
    // The answer is kn-routes' table type: the edge parses it as is.
    let parsed: kn_routes::RouteTable = serde_json::from_value(table).unwrap();
    let mut ids: Vec<String> = parsed.routes.iter().map(|r| r.id.clone()).collect();
    let sorted = {
        let mut s = ids.clone();
        s.sort();
        s
    };
    assert_eq!(ids, sorted, "sorted by id");
    ids.dedup();
    assert_eq!(ids.len(), parsed.routes.len());

    let response = get(internal::POLICIES_PATH).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let policies: Value = serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
    assert_eq!(policies, json!({"version": 1, "policies": route_policies()}));
    running.stop().await;
}

// Kn-dev spec p4/06 C8: the tenant document's `moduleRoutes`. The bodies live with the install
// fixture (`crate::authz_it::module_installs::routes`).

#[sqlx::test(migrations = false)]
async fn tenant_document_carries_module_routes(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::module_installs::routes::tenant_document_carries_module_routes(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn input_hash_covers_module_routes(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::module_installs::routes::input_hash_covers_module_routes(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn served_set_changes_advance_the_authz_revision(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::module_installs::routes::served_set_changes_advance_the_authz_revision(pool, connect).await;
}

#[sqlx::test(migrations = false)]
async fn a_settle_without_a_status_change_advances_nothing(pool: PgPoolOptions, connect: PgConnectOptions) {
    crate::authz_it::module_installs::routes::a_settle_without_a_status_change_advances_nothing(pool, connect).await;
}
