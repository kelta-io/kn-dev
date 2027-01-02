//! The edge's route registry and route policies in core (spec p1/10 → Route registry contract,
//! Route check; X1).
//!
//! Routes are package data: core's own `metadata/system/routes.json` (owner `core`) and each
//! seeded module's `routes.json` (its package document, [`core_modules::seed`], spec p4/01 C22); the
//! platform Cedar policy set is the modules' `route-policies.cedar` (kn-edge's). `migrate` is the
//! one writer:
//!
//! - [`ROUTES_STEP`] replaces each owner's set in `edge_route`, validates the whole resulting table
//!   with kn-routes' validator (the one kn-edge runs on every table it fetches), and, when anything
//!   changed, bumps `edge_route_version` and enqueues the platform event
//!   `kn.config.edge-routes.changed`, all in one `PlatformTx`. A refused table commits nothing.
//! - [`POLICIES_STEP`] compiles the policy set strictly against the route-check schema, then
//!   stores it in `edge_route_policy` with a new version and `kn.config.edge-route-policies.changed`
//!   when the text changed.
//!
//! kn-edge reads both through [`internal`] (`GET /internal/edge-routes`,
//! `GET /internal/edge-route-policies`). The top-level segments of the declared routes are
//! reserved: no tenant slug may take one ([`top_level_segments`], spec p1/06 C6); so are the
//! `/api/` prefixes they give to another target: no collection may take one
//! ([`module_api_prefixes`], spec p1/08 finding 22).

pub mod internal;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_events::{ConfigChange, ConfigChanged, emit_platform_config_changed};
use core_outbox::Emitter;
use kn_db::migrate::{Failures, Step};
use kn_db::{Db, PlatformTx};
use kn_nats::EventContext;
use kn_outbox::{EventScope, Outbox, PendingReceipt};
use kn_routes::{ApiPrefixes, Base, Pattern, Route, RoutesFile, Segment, Service, Target};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

/// Name of the `migrate` step that writes the route table.
pub const ROUTES_STEP: &str = "edge-routes";

/// Name of the `migrate` step that writes the route policies.
pub const POLICIES_STEP: &str = "edge-route-policies";

/// The platform resource of the route table: its events are `kn.config.edge-routes.changed`.
pub const ROUTES_RESOURCE: &str = "edge-routes";

/// The platform resource of the route policies: `kn.config.edge-route-policies.changed`.
pub const POLICIES_RESOURCE: &str = "edge-route-policies";

/// Core's own routes (owner `core`).
pub const CORE_ROUTES: &str = include_str!("../../../metadata/system/routes.json");

/// The owner of core's routes.
pub const CORE_OWNER: &str = core_model::package::CORE;

/// The distribution set (`core_modules::seed::distribution`: the compiled index, plus the modules
/// serve loaded from the registry, kn-dev spec p4/07 C28), or none when the seed does not check
/// ([`routes_files`] reports why).
fn seeded() -> &'static [core_modules::seed::SeedModule] {
    core_modules::seed::distribution().unwrap_or(&[])
}

/// The source name of `module`'s routes file in a report line.
fn module_routes_source(module: &core_modules::seed::SeedModule) -> String {
    format!(
        "kn-protocol/modules/{}/{} › {}",
        module.id,
        core_modules::seed::PACKAGE_FILE,
        core_modules::seed::ROUTES
    )
}

/// `module`'s routes file, parsed, when its package has one: it must name the module as its owner
/// (a seeder writes it, kn-dev spec p4/07 C27).
pub fn module_routes_file(module: &core_modules::seed::SeedModule) -> Result<Option<RoutesFile>, Vec<String>> {
    let Some(text) = module.routes() else {
        return Ok(None);
    };
    let source = module_routes_source(module);
    match RoutesFile::parse(text.as_bytes()) {
        Ok(file) if file.owner != module.id => Err(vec![format!(
            "{source}: owner {} is not its package {}",
            file.owner, module.id
        )]),
        Ok(file) => Ok(Some(file)),
        Err(e) => Err(vec![format!("{source}: {e}")]),
    }
}

/// Every declared routes file: (its source, its text), core's first, then the distribution set's
/// modules' in its order (`metadata/modules/index.json`'s, then the loaded ones by id).
pub fn route_sources() -> Vec<(String, &'static str)> {
    let mut sources = vec![("metadata/system/routes.json".to_owned(), CORE_ROUTES)];
    for module in seeded() {
        if let Some(text) = module.routes() {
            sources.push((module_routes_source(module), text));
        }
    }
    sources
}

/// The declared routes files, parsed. A file must parse, name its package as its owner (`core`
/// for core's, the module id for a module's), and no owner may have two files. Every problem is
/// listed.
pub fn routes_files() -> Result<Vec<RoutesFile>, Vec<String>> {
    let mut problems = core_modules::seed::distribution().err().unwrap_or_default();
    let mut owners = vec![CORE_OWNER.to_owned()];
    owners.extend(seeded().iter().filter(|m| m.routes().is_some()).map(|m| m.id.clone()));
    let mut files = Vec::new();
    let mut seen = BTreeSet::new();
    for ((source, text), expected) in route_sources().into_iter().zip(owners) {
        match RoutesFile::parse(text.as_bytes()) {
            Ok(file) if file.owner != expected => {
                problems.push(format!("{source}: owner {} is not its package {expected}", file.owner));
            }
            Ok(file) if !seen.insert(file.owner.clone()) => {
                problems.push(format!("{source}: owner {} has another routes file", file.owner));
            }
            Ok(file) => files.push(file),
            Err(e) => problems.push(format!("{source}: {e}")),
        }
    }
    if problems.is_empty() { Ok(files) } else { Err(problems) }
}

/// Every declared route, with its owner.
pub fn declared_routes() -> Result<Vec<Route>, Vec<String>> {
    Ok(routes_files()?.into_iter().flat_map(RoutesFile::into_routes).collect())
}

/// The top-level path segments of the declared routes (spec p1/10 → Reserved top-level
/// segments): the first literal segment of every tenantless `root` route, plus the first segment
/// of `issuer_path` (the issuer base's path, spec p1/10 Q7) when it has one, by kn-routes' rule,
/// the one the edge runs. Without the routes when the files do not parse (a test keeps them
/// parsing).
pub fn top_level_segments(issuer_path: Option<&str>) -> BTreeSet<String> {
    let routes = declared_routes().unwrap_or_default();
    kn_routes::top_level_segments(&routes, issuer_path)
}

/// The `/api/` prefixes the declared routes give to a target other than kn-core (spec p1/08
/// finding 22; spec p1/10 → Validation): the second segment of every tenant `root` route under
/// `/api/<segment>` that kn-core does not serve. Core never sees those requests, so no collection
/// may take the name ([`crate::wiring::reserved_segments`]). Empty in Phase 1, and when the files
/// do not parse (a test keeps them parsing).
pub fn module_api_prefixes() -> BTreeSet<String> {
    declared_routes()
        .map(|routes| api_prefixes(&routes))
        .unwrap_or_default()
}

/// The prefixes [`module_api_prefixes`] reads from `routes`.
fn api_prefixes(routes: &[Route]) -> BTreeSet<String> {
    routes
        .iter()
        .filter(|r| r.base == Base::Root && r.tenant && r.target != Target::Service(Service::Core))
        .filter_map(|r| Pattern::parse(&r.path).ok())
        .filter(|p| p.first_literal() == Some("api"))
        .filter_map(|p| match p.segments().get(1) {
            Some(Segment::Literal(segment)) => Some(segment.clone()),
            _ => None,
        })
        .collect()
}

/// The platform route policies: every seeded module's `route-policies.cedar`, in index order
/// (kn-edge's alone).
pub fn route_policies() -> String {
    route_policies_of(core_modules::seed::modules().unwrap_or(&[]))
}

/// The route policies of `modules`, in their order.
pub fn route_policies_of(modules: &[core_modules::seed::SeedModule]) -> String {
    modules
        .iter()
        .filter_map(core_modules::seed::SeedModule::route_policies)
        .collect::<Vec<_>>()
        .join("\n")
}

/// What [`apply_routes`] did to one route.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum RouteAction {
    /// A new route.
    Create,
    /// A changed route.
    Update,
    /// A route its owner no longer declares.
    Delete,
}

/// One report item of [`ROUTES_STEP`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RouteItem {
    /// The route id.
    pub route: String,
    /// Its owner after the change (before it, on a delete).
    pub owner: String,
    /// What happened.
    pub action: RouteAction,
}

/// What [`apply_routes`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoutesOutcome {
    /// Every route created, updated or deleted, by route id.
    pub items: Vec<RouteItem>,
    /// The table's version after the run.
    pub version: i64,
}

/// A failure of a step, one line.
fn one(line: impl Into<String>) -> Failures {
    let mut failures = Failures::new();
    failures.push(line.into());
    failures
}

fn all(lines: impl IntoIterator<Item = String>) -> Failures {
    let mut failures = Failures::new();
    for line in lines {
        failures.push(line);
    }
    failures
}

/// A row of `edge_route`.
struct StoredRoute {
    id: Uuid,
    owner: String,
    route: Value,
}

/// Locks the route table against another writer (a concurrent `migrate`; readers go on) and reads
/// it, by route id.
async fn lock_routes(tx: &mut PlatformTx<'_>) -> Result<BTreeMap<String, StoredRoute>, Failures> {
    sqlx::query("LOCK TABLE edge_route, edge_route_version IN SHARE ROW EXCLUSIVE MODE")
        .execute(tx.conn())
        .await
        .map_err(|e| one(format!("lock the route table: {e}")))?;
    let rows: Vec<(Uuid, String, String, String)> =
        sqlx::query_as("SELECT id, route_id, owner, route::text FROM edge_route")
            .fetch_all(tx.conn())
            .await
            .map_err(|e| one(format!("read the route table: {e}")))?;
    rows.into_iter()
        .map(|(id, route_id, owner, route)| {
            let route = serde_json::from_str(&route).map_err(|e| one(format!("edge_route {route_id}: {e}")))?;
            Ok((route_id, StoredRoute { id, owner, route }))
        })
        .collect()
}

/// The version row of `table` (`edge_route_version` or `edge_route_policy`): its id and version.
async fn version_row(tx: &mut PlatformTx<'_>, select: &'static str) -> Result<Option<(Uuid, i64)>, Failures> {
    sqlx::query_as(select)
        .fetch_optional(tx.conn())
        .await
        .map_err(|e| one(format!("read the version: {e}")))
}

/// Replaces each file's owner's set in `edge_route` with the file's routes, in one `PlatformTx`
/// (spec p1/10 → Sources): the whole resulting table (every other owner's routes included) must
/// pass `kn_routes::validate` first, or nothing is written and every problem fails the step,
/// naming the route ids. When a route was created, updated or deleted, the table's version grows
/// by one and `kn.config.edge-routes.changed` is enqueued in the same transaction. A run that
/// changes nothing writes nothing and emits nothing.
pub async fn apply_routes(db: &Db, files: &[RoutesFile]) -> Result<RoutesOutcome, Failures> {
    let outbox = Outbox::connect(db).await.map_err(|e| one(format!("outbox: {e}")))?;
    let emitter = Emitter::new(outbox, || None);
    let mut tx = db.begin_platform(ROUTES_STEP).await?;
    let owners: Vec<String> = files.iter().map(|f| f.owner.clone()).collect();
    let declared: Vec<Route> = files.iter().cloned().flat_map(RoutesFile::into_routes).collect();
    let written = match replace_routes_in(&mut tx, &emitter, &owners, declared).await {
        Ok(written) => written,
        Err(failures) => {
            tx.rollback().await?;
            return Err(failures);
        }
    };
    match written.pending {
        None => tx.rollback().await?,
        Some(pending) => {
            emitter
                .outbox()
                .commit_platform(tx, vec![pending])
                .await
                .map_err(|e| one(format!("commit the route table: {e}")))?;
        }
    }
    Ok(written.outcome)
}

/// What [`replace_routes_in`] wrote in its transaction.
pub struct Written {
    /// The routes created, updated or deleted, and the table's version.
    pub outcome: RoutesOutcome,
    /// `kn.config.edge-routes.changed`, to commit with the transaction; `None` when nothing
    /// changed.
    pub pending: Option<PendingReceipt>,
}

/// [`apply_routes`] inside `tx`: makes each of `owners`' sets in `edge_route` exactly the routes
/// of `declared` it owns, after the whole resulting table passes `kn_routes::validate`, bumps the
/// version and enqueues the event when anything changed. The caller commits the receipt with
/// `tx` (kn-dev spec p5/17 C20: a platform module's routes and its version commit together).
///
/// # Errors
/// Every problem of the resulting table, or the database's refusal; `tx` must then roll back.
pub async fn replace_routes_in(
    tx: &mut PlatformTx<'_>,
    emitter: &Emitter,
    owners: &[String],
    declared: Vec<Route>,
) -> Result<Written, Failures> {
    let stored = lock_routes(tx).await?;
    let written: BTreeSet<&str> = owners.iter().map(String::as_str).collect();
    if let Some(route) = declared.iter().find(|r| !written.contains(r.owner.as_str())) {
        return Err(one(format!("route {} is not of an owner written", route.id)));
    }

    // The resulting table: every other owner's stored routes, then the declared routes.
    let mut table = Vec::new();
    let mut problems = Vec::new();
    for (route_id, row) in &stored {
        if written.contains(row.owner.as_str()) {
            continue;
        }
        match serde_json::from_value::<Route>(row.route.clone()) {
            Ok(route) => table.push(route),
            Err(e) => problems.push(format!("edge_route {route_id} (owner {}): {e}", row.owner)),
        }
    }
    table.extend(declared.iter().cloned());
    if let Err(refused) = kn_routes::validate(&table, ApiPrefixes::contract()) {
        problems.extend(refused.to_string().lines().map(|l| format!("route table refused: {l}")));
    }
    if !problems.is_empty() {
        return Err(all(problems));
    }

    let mut items = Vec::new();
    let wanted: BTreeSet<&str> = declared.iter().map(|r| r.id.as_str()).collect();
    for (route_id, row) in &stored {
        if written.contains(row.owner.as_str()) && !wanted.contains(route_id.as_str()) {
            sqlx::query("DELETE FROM edge_route WHERE id = $1")
                .bind(row.id)
                .execute(tx.conn())
                .await
                .map_err(|e| one(format!("delete route {route_id}: {e}")))?;
            items.push(RouteItem {
                route: route_id.clone(),
                owner: row.owner.clone(),
                action: RouteAction::Delete,
            });
        }
    }
    for route in &declared {
        let document = serde_json::to_value(route).map_err(|e| one(format!("route {}: {e}", route.id)))?;
        let text = document.to_string();
        let action = match stored.get(&route.id) {
            Some(row) if row.owner == route.owner && row.route == document => continue,
            Some(row) => {
                sqlx::query("UPDATE edge_route SET owner = $2, route = $3::jsonb, updated_at = now() WHERE id = $1")
                    .bind(row.id)
                    .bind(&route.owner)
                    .bind(&text)
                    .execute(tx.conn())
                    .await
                    .map_err(|e| one(format!("update route {}: {e}", route.id)))?;
                RouteAction::Update
            }
            None => {
                sqlx::query(
                    "INSERT INTO edge_route (id, route_id, owner, route, updated_at) VALUES ($1, $2, $3, $4::jsonb, now())",
                )
                .bind(Uuid::now_v7())
                .bind(&route.id)
                .bind(&route.owner)
                .bind(&text)
                .execute(tx.conn())
                .await
                .map_err(|e| one(format!("insert route {}: {e}", route.id)))?;
                RouteAction::Create
            }
        };
        items.push(RouteItem {
            route: route.id.clone(),
            owner: route.owner.clone(),
            action,
        });
    }

    let current = version_row(tx, "SELECT id, version FROM edge_route_version").await?;
    if items.is_empty() {
        return Ok(Written {
            outcome: RoutesOutcome {
                items,
                version: current.map_or(0, |(_, v)| v),
            },
            pending: None,
        });
    }
    let (record_id, version, change) = match current {
        Some((id, version)) => {
            sqlx::query("UPDATE edge_route_version SET version = $2, updated_at = now() WHERE id = $1")
                .bind(id)
                .bind(version + 1)
                .execute(tx.conn())
                .await
                .map_err(|e| one(format!("bump the route table's version: {e}")))?;
            (id, version + 1, ConfigChange::Updated)
        }
        None => {
            let id = Uuid::now_v7();
            sqlx::query("INSERT INTO edge_route_version (id, version, updated_at) VALUES ($1, 1, now())")
                .bind(id)
                .execute(tx.conn())
                .await
                .map_err(|e| one(format!("write the route table's version: {e}")))?;
            (id, 1, ConfigChange::Created)
        }
    };
    let event = ConfigChanged {
        collection: ROUTES_RESOURCE.to_owned(),
        record_id,
        change,
        version: Some(version),
        changed_fields: if change == ConfigChange::Updated {
            vec!["version".to_owned()]
        } else {
            Vec::new()
        },
        parents: BTreeMap::new(),
    };
    let pending = emit_platform_config_changed(emitter, tx, EventScope::Platform, &EventContext::default(), event)
        .await
        .map_err(|e| one(format!("enqueue {ROUTES_RESOURCE}: {e}")))?;
    Ok(Written {
        outcome: RoutesOutcome { items, version },
        pending: Some(pending),
    })
}

/// What [`apply_policies`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoliciesOutcome {
    /// Whether the stored text changed.
    pub changed: bool,
    /// The set's version after the run.
    pub version: i64,
}

/// Compiles `text` strictly against the route-check schema (`kn_routes::policies::compile`;
/// refused: every diagnostic fails the step) and stores it in `edge_route_policy`, in one
/// `PlatformTx`: when the text differs from the stored one, the version grows by one and
/// `kn.config.edge-route-policies.changed` is enqueued in the same transaction.
pub async fn apply_policies(db: &Db, text: &str) -> Result<PoliciesOutcome, Failures> {
    if let Err(refused) = kn_routes::policies::compile(text) {
        return Err(all(refused
            .0
            .into_iter()
            .map(|l| format!("route policies refused: {l}"))));
    }
    let outbox = Outbox::connect(db).await.map_err(|e| one(format!("outbox: {e}")))?;
    let emitter = Emitter::new(outbox, || None);
    let mut tx = db.begin_platform(POLICIES_STEP).await?;
    sqlx::query("LOCK TABLE edge_route_policy IN SHARE ROW EXCLUSIVE MODE")
        .execute(tx.conn())
        .await
        .map_err(|e| one(format!("lock the route policies: {e}")))?;
    let current: Option<(Uuid, i64, String)> = sqlx::query_as("SELECT id, version, policies FROM edge_route_policy")
        .fetch_optional(tx.conn())
        .await
        .map_err(|e| one(format!("read the route policies: {e}")))?;
    let (record_id, version, change) = match current {
        Some((_, version, stored)) if stored == text => {
            tx.rollback().await?;
            return Ok(PoliciesOutcome {
                changed: false,
                version,
            });
        }
        Some((id, version, _)) => {
            sqlx::query("UPDATE edge_route_policy SET version = $2, policies = $3, updated_at = now() WHERE id = $1")
                .bind(id)
                .bind(version + 1)
                .bind(text)
                .execute(tx.conn())
                .await
                .map_err(|e| one(format!("update the route policies: {e}")))?;
            (id, version + 1, ConfigChange::Updated)
        }
        None => {
            let id = Uuid::now_v7();
            sqlx::query("INSERT INTO edge_route_policy (id, version, policies, updated_at) VALUES ($1, 1, $2, now())")
                .bind(id)
                .bind(text)
                .execute(tx.conn())
                .await
                .map_err(|e| one(format!("write the route policies: {e}")))?;
            (id, 1, ConfigChange::Created)
        }
    };
    let event = ConfigChanged {
        collection: POLICIES_RESOURCE.to_owned(),
        record_id,
        change,
        version: Some(version),
        changed_fields: if change == ConfigChange::Updated {
            vec!["policies".to_owned(), "version".to_owned()]
        } else {
            Vec::new()
        },
        parents: BTreeMap::new(),
    };
    let pending =
        emit_platform_config_changed(&emitter, &mut tx, EventScope::Platform, &EventContext::default(), event)
            .await
            .map_err(|e| one(format!("enqueue {POLICIES_RESOURCE}: {e}")))?;
    emitter
        .outbox()
        .commit_platform(tx, vec![pending])
        .await
        .map_err(|e| one(format!("commit the route policies: {e}")))?;
    Ok(PoliciesOutcome { changed: true, version })
}

/// The `migrate` step [`ROUTES_STEP`] over `files` (the declared files in `kn-core migrate`;
/// tests pass their own). Its report goes to `out` as JSON lines: one `item` per route created,
/// updated or deleted, then a `summary` with the table's version.
pub fn routes_step_with(files: Result<Vec<RoutesFile>, Vec<String>>, out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    Step::new(ROUTES_STEP, move |db| {
        let files = files.clone();
        let out = out.clone();
        Box::pin(async move {
            let files = files.map_err(all)?;
            let outcome = apply_routes(db, &files).await?;
            #[derive(Serialize)]
            struct Line<'a> {
                kind: &'static str,
                step: &'static str,
                #[serde(flatten)]
                item: &'a RouteItem,
            }
            #[derive(Serialize)]
            struct Summary {
                kind: &'static str,
                step: &'static str,
                changed: usize,
                version: i64,
            }
            for item in &outcome.items {
                out(&serde_json::to_string(&Line {
                    kind: "item",
                    step: ROUTES_STEP,
                    item,
                })
                .unwrap_or_default());
            }
            out(&serde_json::to_string(&Summary {
                kind: "summary",
                step: ROUTES_STEP,
                changed: outcome.items.len(),
                version: outcome.version,
            })
            .unwrap_or_default());
            Ok(())
        })
    })
}

/// [`routes_step_with`] the declared routes files.
pub fn routes_step(out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    routes_step_with(routes_files(), out)
}

/// The `migrate` step [`POLICIES_STEP`] over `text` (the declared [`route_policies`] in
/// `kn-core migrate`). Its report is one `summary` line: whether the set changed, and its version.
pub fn policies_step_with(text: String, out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    Step::new(POLICIES_STEP, move |db| {
        let text = text.clone();
        let out = out.clone();
        Box::pin(async move {
            let outcome = apply_policies(db, &text).await?;
            #[derive(Serialize)]
            struct Summary {
                kind: &'static str,
                step: &'static str,
                changed: bool,
                version: i64,
            }
            out(&serde_json::to_string(&Summary {
                kind: "summary",
                step: POLICIES_STEP,
                changed: outcome.changed,
                version: outcome.version,
            })
            .unwrap_or_default());
            Ok(())
        })
    })
}

/// [`policies_step_with`] the declared [`route_policies`].
pub fn policies_step(out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    policies_step_with(route_policies(), out)
}

/// Name of the `migrate` step that warns about a stored `edge.response-headers` value without the
/// `module` profile.
pub const WARN_MODULE_PROFILE_STEP: &str = "warn-response-headers-without-module-profile";

/// The edge's setting of response-header profiles.
pub const RESPONSE_HEADERS: &str = "edge.response-headers";

/// The profile every module route names (spec p4/06 C11).
pub const MODULE_PROFILE: &str = "module";

/// How many stored `edge.response-headers` values (the platform's and each tier's) have no
/// `module` profile (spec p4/06 C11). A platform that never stored a value uses the seeded
/// default, which has it. An edge that meets a route naming an unknown profile falls back to
/// `api`, whose `Content-Security-Policy` has no `sandbox`.
pub async fn stored_response_headers_without_module_profile(db: &Db) -> Result<i64, Failures> {
    let mut tx = db.begin_platform(WARN_MODULE_PROFILE_STEP).await?;
    let lacking = sqlx::query_scalar("SELECT count(*) FROM setting_platform_value WHERE key = $1 AND NOT (value ? $2)")
        .bind(RESPONSE_HEADERS)
        .bind(MODULE_PROFILE)
        .fetch_one(tx.conn())
        .await
        .map_err(|e| {
            let mut failures = Failures::new();
            failures.push(format!("read {RESPONSE_HEADERS}: {e}"));
            failures
        })?;
    tx.rollback().await?;
    Ok(lacking)
}

/// Name of the `migrate` step that retires isolated module UI from the stored edge settings
/// (kn-dev spec p4/16 C13).
pub const RETIRE_ISOLATED_UI_STEP: &str = "retire-isolated-ui-settings";

/// The retired isolated origin setting (kn-dev spec p4/16 C13).
pub const ISOLATED_UI_ORIGIN: &str = "edge.isolated-ui.origin";

/// The retired response-header profile and placeholder (kn-dev spec p4/16 C13).
const ISOLATED_UI_PROFILE: &str = "isolated-ui";
const ISOLATED_UI_PLACEHOLDER: &str = "{isolatedUiOrigin}";

/// A stored `edge.response-headers` value without isolated module UI: no `isolated-ui` profile,
/// and every `{isolatedUiOrigin}` in a header value is `'none'` (the shell's `frame-src` before
/// kn-dev spec p4/14). `None` when nothing changes.
pub fn without_isolated_ui(value: &Value) -> Option<Value> {
    let mut value = value.clone();
    let profiles = value.as_object_mut()?;
    let mut changed = profiles.remove(ISOLATED_UI_PROFILE).is_some();
    for headers in profiles.values_mut().filter_map(Value::as_object_mut) {
        for text in headers.values_mut() {
            if let Some(held) = text.as_str().filter(|t| t.contains(ISOLATED_UI_PLACEHOLDER)) {
                *text = Value::String(held.replace(ISOLATED_UI_PLACEHOLDER, "'none'"));
                changed = true;
            }
        }
    }
    changed.then_some(value)
}

/// The `migrate` step of kn-dev spec p4/16 C13: every stored value of `edge.isolated-ui.origin`
/// (platform and tier) is deleted with its provenance row, and every stored
/// `edge.response-headers` value loses its `isolated-ui` profile and has `'none'` for
/// `{isolatedUiOrigin}` ([`without_isolated_ui`]), so the edge's brace rule admits it. One
/// `PlatformTx`, each change broadcast as a `ConfigChanged` (rule 3); a second run changes nothing.
pub fn retire_isolated_ui_step() -> Step {
    Step::new(RETIRE_ISOLATED_UI_STEP, move |db| {
        Box::pin(async move {
            retire_isolated_ui(db).await.map(|_| ()).map_err(|e| {
                let mut failures = Failures::new();
                failures.push(format!("{RETIRE_ISOLATED_UI_STEP}: {e}"));
                failures
            })
        })
    })
}

/// [`retire_isolated_ui_step`]'s work: how many stored values it deleted or rewrote.
pub(crate) async fn retire_isolated_ui(db: &Db) -> Result<u64, Box<dyn std::error::Error + Send + Sync>> {
    let emitter = Emitter::new(Outbox::connect(db).await?, || None);
    let mut tx = db.begin_platform(RETIRE_ISOLATED_UI_STEP).await?;
    let mut changes: Vec<(Uuid, ConfigChange)> = Vec::new();
    let deleted: Vec<Uuid> = sqlx::query_scalar("DELETE FROM setting_platform_value WHERE key = $1 RETURNING id")
        .bind(ISOLATED_UI_ORIGIN)
        .fetch_all(tx.conn())
        .await?;
    for id in deleted {
        sqlx::query("DELETE FROM package_platform_resource WHERE resource_type = $1 AND resource_id = $2")
            .bind(kn_settings::SETTING_PLATFORM_VALUES)
            .bind(id)
            .execute(tx.conn())
            .await?;
        changes.push((id, ConfigChange::Deleted));
    }
    let stored: Vec<(Uuid, Value)> =
        sqlx::query_as("SELECT id, value FROM setting_platform_value WHERE key = $1 FOR UPDATE")
            .bind(RESPONSE_HEADERS)
            .fetch_all(tx.conn())
            .await?;
    for (id, value) in stored {
        let Some(value) = without_isolated_ui(&value) else {
            continue;
        };
        sqlx::query("UPDATE setting_platform_value SET value = $2, updated_at = now() WHERE id = $1")
            .bind(id)
            .bind(&value)
            .execute(tx.conn())
            .await?;
        changes.push((id, ConfigChange::Updated));
    }
    let mut pending = Vec::new();
    for (id, change) in &changes {
        let changed_fields = if *change == ConfigChange::Updated {
            vec!["value".to_owned()]
        } else {
            Vec::new()
        };
        let event = ConfigChanged {
            collection: kn_settings::SETTING_PLATFORM_VALUES.to_owned(),
            record_id: *id,
            change: *change,
            version: None,
            changed_fields,
            parents: BTreeMap::new(),
        };
        let context = EventContext::default();
        pending.push(emit_platform_config_changed(&emitter, &mut tx, EventScope::Platform, &context, event).await?);
    }
    emitter.outbox().commit_platform(tx, pending).await?;
    if !changes.is_empty() {
        tracing::info!(
            values = changes.len(),
            "retired isolated module UI from the stored edge settings"
        );
    }
    Ok(changes.len() as u64)
}

/// The `migrate` step that logs a warning when a stored `edge.response-headers` value has no
/// `module` profile (spec p4/06 C11): the operator adds it (kn-edge's operator guide), since a
/// stored value replaces the seeded profiles whole. It fails only when the values cannot be read.
pub fn warn_module_profile_step() -> Step {
    Step::new(WARN_MODULE_PROFILE_STEP, move |db| {
        Box::pin(async move {
            let lacking = stored_response_headers_without_module_profile(db).await?;
            if lacking > 0 {
                tracing::warn!(
                    values = lacking,
                    "a stored edge.response-headers value has no `module` profile: module routes fall back to \
                     the `api` profile, without its sandbox; add the `module` profile"
                );
            }
            Ok(())
        })
    })
}

/// Name of the `migrate` step that warns about a stored `shell` profile without
/// `{connectOrigins}` while `edge.connect-origins` lists any (kn-dev spec p6/04 C16).
pub const WARN_SHELL_CONNECT_ORIGINS_STEP: &str = "warn-shell-profile-without-connect-origins";

/// kn-edge's origin list for the `shell` profile's `connect-src` (kn-dev spec p6/04 C16).
pub const CONNECT_ORIGINS: &str = "edge.connect-origins";

async fn count_stored(db: &Db, label: &'static str, sql: &'static str, profile: &str) -> Result<i64, Failures> {
    let mut tx = db.begin_platform(label).await?;
    let count = sqlx::query_scalar(sql)
        .bind(RESPONSE_HEADERS)
        .bind(profile)
        .fetch_one(tx.conn())
        .await
        .map_err(|e| {
            let mut failures = Failures::new();
            failures.push(format!("read {RESPONSE_HEADERS}: {e}"));
            failures
        })?;
    tx.rollback().await?;
    Ok(count)
}

/// How many stored `edge.response-headers` values have a `shell` profile none of whose values
/// holds `{connectOrigins}`, counted only while a stored `edge.connect-origins` lists an origin
/// (kn-dev spec p6/04 C16): such a shell ignores that setting, so the browser cannot reach those
/// origins.
pub async fn stored_shell_profiles_without_connect_origins(db: &Db) -> Result<i64, Failures> {
    count_stored(
        db,
        WARN_SHELL_CONNECT_ORIGINS_STEP,
        "SELECT count(*) FROM setting_platform_value WHERE key = $1 \
         AND jsonb_typeof(value -> $2) = 'object' \
         AND NOT EXISTS (SELECT 1 FROM jsonb_each_text(value -> $2) AS h(name, text) \
             WHERE strpos(h.text, '{connectOrigins}') > 0) \
         AND EXISTS (SELECT 1 FROM setting_platform_value c WHERE c.key = 'edge.connect-origins' \
             AND jsonb_typeof(c.value) = 'array' AND jsonb_array_length(c.value) > 0)",
        "shell",
    )
    .await
}

/// The `migrate` step that logs a warning when a stored `shell` profile has no
/// `{connectOrigins}` while `edge.connect-origins` lists an origin (kn-dev spec p6/04 C16): the
/// operator adds it to the profile's `connect-src` (kn-edge's operator guide). It fails only when
/// the values cannot be read.
pub fn warn_shell_connect_origins_step() -> Step {
    Step::new(WARN_SHELL_CONNECT_ORIGINS_STEP, move |db| {
        Box::pin(async move {
            let lacking = stored_shell_profiles_without_connect_origins(db).await?;
            if lacking > 0 {
                tracing::warn!(
                    values = lacking,
                    setting = CONNECT_ORIGINS,
                    "a stored edge.response-headers `shell` profile has no `{{connectOrigins}}` while \
                     edge.connect-origins lists origins: the shell cannot reach them; add \
                     `{{connectOrigins}}` to its `connect-src`"
                );
            }
            Ok(())
        })
    })
}

#[cfg(test)]
mod it;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use kn_routes::Auth;

    use super::*;

    /// Kn-dev spec p4/16 C13: a stored `edge.response-headers` value loses `isolated-ui` and has
    /// `'none'` for `{isolatedUiOrigin}`; one without either is unchanged.
    #[test]
    fn stored_headers_lose_isolated_ui() {
        let stored = serde_json::json!({
            "api": {"X-Content-Type-Options": "nosniff"},
            "isolated-ui": {"X-Content-Type-Options": "nosniff"},
            "shell": {"Content-Security-Policy": "default-src 'self'; frame-src {isolatedUiOrigin}"}
        });
        assert_eq!(
            without_isolated_ui(&stored),
            Some(serde_json::json!({
                "api": {"X-Content-Type-Options": "nosniff"},
                "shell": {"Content-Security-Policy": "default-src 'self'; frame-src 'none'"}
            }))
        );
        let clean = serde_json::json!({"shell": {"Content-Security-Policy": "frame-src 'none'"}});
        assert_eq!(without_isolated_ui(&clean), None);
        assert_eq!(without_isolated_ui(&serde_json::json!("x")), None);
    }

    /// The declared tables pass the validator the edge runs, and core's routes are the four of
    /// spec p1/10 → Sources, the realtime socket of spec p2/02 and spec p2/01's two mint routes
    /// (tag `credential-issuance`), spec p3/05 C11's platform credential routes (tag
    /// `session-only`), spec p3/14 C6's public webhook receiver, spec p4/01 C16's module version
    /// routes, kn-dev spec p4/03's install routes (C1, the apply tagged `session-only`), and spec
    /// p4/02's module JWKS (C5) and module signing key routes (C3, C4, tag `session-only`), and
    /// kn-dev spec p4/06's `core.modules.routes` (C9): the one `module-routes` handler, a public
    /// tenant route on `/modules/**` answered with CORS by the edge, and kn-dev spec p6/03's
    /// `core.api.admin.sandboxes` (the copy's long read timeout), and kn-dev spec p6/09's
    /// `core.bulk-jobs.create` (C5: `POST` only, the file's body cap), and kn-dev spec p6/12's
    /// `core.documents.generate`, `core.documents`, `core.document-template-options` and
    /// `core.document-previews` (C38: the generation's and the preview's read timeouts), kn-dev spec
    /// p6/17's `core.form-*` (their read timeouts and body caps), and kn-dev
    /// spec p9/02's `core.me.org-assignments` (the assignment picker's list).
    #[test]
    fn declared_routes_pass_the_validator() {
        let routes = declared_routes().unwrap();
        kn_routes::validate(&routes, ApiPrefixes::contract()).unwrap();
        let core: Vec<&Route> = routes.iter().filter(|r| r.owner == CORE_OWNER).collect();
        let ids: Vec<&str> = core.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "core.api",
                "core.api.manifest",
                // Kn-dev spec p10/15: the tenant's OpenAPI document, a guest route.
                "core.api.openapi",
                "core.api.definition",
                "core.api.admin",
                "core.api.tenants",
                "core.api.tenants.one",
                "realtime.socket",
                "flows.webhook",
                "connectors.events",
                "core.me.org-assignments",
                "core.api.me.tokens.mint",
                "core.api.admin.users.tokens.mint",
                "core.config.plans",
                "core.config.applies",
                "core.config.applies.one",
                "core.config.approvals",
                "core.api.admin.platform-credentials",
                "core.api.admin.platform-credential-tests",
                "core.api.module-versions",
                "core.api.admin.sandboxes",
                "core.api.admin.module-versions",
                "core.tenant-modules",
                "core.tenant-module-plans",
                "core.tenant-module-applies",
                "core.tenant-module-health-checks",
                "core.tenant-module-dead-letter-replays",
                "core.tenant-module-dead-letters",
                "core.module-tasks",
                "core.module-task-heartbeats",
                "core.module-credential-reads",
                "core.module-events",
                "core.port-calls",
                "core.connector-calls",
                "core.connector-inbound",
                "core.connector-tests",
                "core.module-quota-consumptions",
                "core.module-actions",
                "core.module-action-calls",
                "core.bulk-jobs.create",
                "core.documents.generate",
                "core.documents",
                "core.document-template-options",
                "core.document-previews",
                "core.message-template-previews",
                "core.form-templates",
                "core.form-templates.item",
                "core.form-documents",
                "core.form-documents.item",
                "core.form-reviews",
                "core.form-reviews.item",
                "core.form-template-inspections",
                "core.form-template-previews",
                "core.modules.jwks",
                "core.api.admin.module-signing-keys",
                "core.api.admin.module-signing-key-rotations",
                "core.api.admin.data-keys",
                "core.api.admin.data-key-actions",
                "core.modules.routes"
            ]
        );
        // Spec p4/01 C16, C18, C19: a fetch may take every file's timeout within its deadline; the
        // registry is a platform admin's on a session.
        for route in core.iter().filter(|r| r.id.ends_with("module-versions")) {
            assert_eq!(route.timeouts.read_ms, Some(135_000), "{}", route.id);
            let admin = route.id.starts_with("core.api.admin.");
            assert_eq!(route.tags.iter().any(|t| t == "session-only"), admin, "{}", route.id);
        }
        // Kn-dev spec p4/07 C8, C12, C13: a port call waits for its provider up to 30 s, and its
        // body holds an input of up to the setting's ceiling.
        let ports = core.iter().find(|r| r.id == "core.port-calls").unwrap();
        assert_eq!(ports.timeouts.read_ms, Some(35_000));
        assert!(ports.max_body_bytes.is_some_and(|max| max > 4_194_304));
        // Kn-dev spec p5/16 C4: a direct action call waits up to the action's 120 s, and its body
        // holds parameters of up to the setting's maximum; core checks the live setting.
        let direct = core.iter().find(|r| r.id == "core.module-action-calls").unwrap();
        assert_eq!(direct.timeouts.read_ms, Some(125_000));
        assert_eq!(direct.max_body_bytes, Some(4_194_304));
        // Kn-dev spec p6/09 C5: a bulk job create is `POST` only, so the generic `GET` of
        // `bulk-jobs` stays on `core.api`; its body holds a file of up to the setting's maximum in
        // base64 (70 MiB, the derived cap); core checks the live setting's derived cap.
        let bulk = core.iter().find(|r| r.id == "core.bulk-jobs.create").unwrap();
        assert_eq!(bulk.path, "/api/bulk-jobs");
        assert_eq!(bulk.methods, Some(vec![kn_routes::Method::Post]));
        assert_eq!(bulk.timeouts.read_ms, Some(120_000));
        assert_eq!(bulk.max_body_bytes, Some(73_400_320));
        // Kn-dev spec p6/12 C38: a generation runs under a deadline below the route's read
        // timeout; the record's documents and their files are under `core.documents`.
        let generate = core.iter().find(|r| r.id == "core.documents.generate").unwrap();
        assert_eq!(generate.path, "/api/documents");
        assert_eq!(generate.timeouts.read_ms, Some(30_000));
        assert_eq!(generate.max_body_bytes, Some(8_388_608));
        let documents = core.iter().find(|r| r.id == "core.documents").unwrap();
        assert_eq!(documents.path, "/api/documents/**");
        for route in core {
            assert_eq!(route.base, Base::Root);
            if route.id == "core.modules.routes" {
                // Kn-dev spec p4/06 C9: the platform row reserves the segment and hands the rest
                // to the tenant document's module routes; a derived route decides the credential.
                assert!(route.tenant);
                assert_eq!(route.path, "/modules/**");
                assert_eq!(route.target, Target::Handler(kn_routes::Handler::ModuleRoutes));
                assert_eq!(route.auth, Auth::Public);
                assert_eq!(route.permission, None);
                assert_eq!(route.methods, None);
                assert_eq!(route.cors, kn_routes::Cors::Edge);
                assert!(!route.forward_credentials);
                continue;
            }
            assert_eq!(route.target, Target::Service(Service::Core));
            if route.id == "core.modules.jwks" {
                // Spec p4/02 C5: one platform key set, public and tenantless, read only.
                assert!(!route.tenant);
                assert_eq!(route.auth, Auth::Public);
                assert_eq!(route.permission, None);
                assert_eq!(
                    route.methods,
                    Some(vec![kn_routes::Method::Get, kn_routes::Method::Head])
                );
                // Spec p4/02 C6: the edge keeps core's `Cache-Control: public, max-age=…`.
                assert_eq!(route.response_headers, "cacheable");
                continue;
            }
            assert!(route.tenant);
            if route.id == "flows.webhook" || route.id == "connectors.events" {
                // Spec p3/14 C6: a sender holds no token; the receiver authenticates the
                // signature. The edge forwards no credential and caps the body at the
                // setting's ceiling.
                assert_eq!(route.auth, Auth::Public);
                assert_eq!(route.permission, None);
                assert!(!route.forward_credentials);
                assert_eq!(route.max_body_bytes, Some(1_048_576));
                continue;
            }
            assert_eq!(route.permission.as_deref(), Some("API_ACCESS"));
            let anonymous = route.id.starts_with("core.api.tenants");
            let expected = if anonymous {
                Auth::Optional
            } else if matches!(
                route.id.as_str(),
                "core.api" | "core.api.manifest" | "core.api.openapi" | "core.api.definition"
            ) {
                // Spec p2/18: guests reach the API, including metadata reads, under their own budgets.
                Auth::Guest
            } else {
                Auth::Required
            };
            assert_eq!(route.auth, expected);
        }
        let owners: BTreeSet<&str> = routes.iter().map(|r| r.owner.as_str()).collect();
        assert_eq!(
            owners,
            // Kn-dev spec p4/07 C27: kn-notify writes its own routes when it registers.
            BTreeSet::from(["core", "kn-cli", "kn-edge", "kn-identity", "kn-shell"])
        );
        // Kn-dev spec p5/19 C25: the CLI's files, `/cli/**` on the Kelta origin, public, `GET` and
        // `HEAD`, under the `static` header profile so kn-cli's own `Cache-Control` stands.
        let cli: Vec<&Route> = routes.iter().filter(|r| r.owner == "kn-cli").collect();
        assert_eq!(cli.len(), 1, "{cli:?}");
        let files = cli[0];
        assert_eq!(files.id, "cli.files");
        assert_eq!(
            (files.base, files.tenant, files.path.as_str()),
            (Base::Root, false, "/cli/**")
        );
        assert_eq!(
            files.methods,
            Some(vec![kn_routes::Method::Get, kn_routes::Method::Head])
        );
        assert_eq!(files.target, Target::Service(Service::Cli));
        assert_eq!(files.auth, Auth::Public);
        assert_eq!(files.response_headers, "static");
        // Spec p1/11 → Serving: the shell's routes, public, with the `shell` headers (spec p2/09a
        // adds `shell.setup`, the setup bundle); its tenant catch-all `/{slug}/**` sits next to
        // core's `/{slug}/api/**`.
        let shell: Vec<&Route> = routes.iter().filter(|r| r.owner == "kn-shell").collect();
        let ids: Vec<&str> = shell.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["shell.root", "shell.assets", "shell.setup", "shell.pages"]);
        for route in shell {
            assert_eq!(route.target, Target::Service(Service::Shell));
            assert_eq!(route.auth, Auth::Public);
            assert_eq!(route.response_headers, "shell");
            assert_eq!(route.tenant, route.id == "shell.pages");
        }
    }

    /// Spec p2/02 C1: `realtime.socket` is the one `ws` route: `GET /{slug}/ws/realtime` to
    /// kn-core, signed in, with `API_ACCESS`.
    #[test]
    fn realtime_socket_is_the_only_ws_route() {
        let routes = declared_routes().unwrap();
        let ws: Vec<&Route> = routes.iter().filter(|r| r.kind == kn_routes::Kind::Ws).collect();
        assert_eq!(ws.len(), 1, "{ws:?}");
        let socket = ws[0];
        assert_eq!(socket.id, "realtime.socket");
        assert_eq!(socket.owner, CORE_OWNER);
        assert_eq!(socket.base, Base::Root);
        assert!(socket.tenant);
        assert_eq!(socket.path, "/ws/realtime");
        assert_eq!(socket.methods, Some(vec![kn_routes::Method::Get]));
        assert_eq!(socket.target, Target::Service(Service::Core));
        assert_eq!(socket.auth, Auth::Required);
        assert_eq!(socket.permission.as_deref(), Some("API_ACCESS"));
    }

    /// Spec p1/06 C6: the edge's segments, `api`, `robots.txt` and `.well-known` (kn-dev spec p8/02
    /// R51) included; spec p1/11: the
    /// shell's `ui` (`/ui/shell/**`); spec p1/10 Q7: the issuer base path's first segment; kn-dev
    /// spec p5/19 C25: the CLI's `cli` (`/cli/**`).
    #[test]
    fn top_level_segments_are_the_edge_routes() {
        let routes = BTreeSet::from(
            [".well-known", "actuator", "api", "cli", "internal", "robots.txt", "ui"].map(str::to_owned),
        );
        assert_eq!(top_level_segments(None), routes);
        let mut with_issuer = routes.clone();
        with_issuer.insert("login-base".to_owned());
        assert_eq!(top_level_segments(Some("/login-base/v1")), with_issuer);
        assert_eq!(top_level_segments(Some("")), routes);
    }

    fn route(owner: &str, id: &str, tenant: bool, path: &str, target: Target) -> Route {
        let mut route: Route = serde_json::from_value(serde_json::json!({
            "id": id,
            "owner": owner,
            "base": "root",
            "tenant": tenant,
            "path": path,
            "target": {"service": "kn-core"},
            "auth": "required",
        }))
        .unwrap();
        route.target = target;
        route
    }

    /// Spec p1/08 finding 22: a tenant `root` route under `/api/<segment>` that kn-core does not
    /// serve reserves `<segment>` as a collection name; core's own, tenantless, issuer-based and
    /// non-`/api/` routes reserve nothing. Phase 1 declares none.
    #[test]
    fn module_api_prefixes_are_the_routes_core_does_not_serve() {
        let identity = Target::Service(Service::Identity);
        let mut issuer_based = route("kn-test", "test.issuer", true, "/api/signin/**", identity);
        issuer_based.base = Base::Issuer;
        let routes = [
            route("kn-test", "test.shop", true, "/api/shop/**", identity),
            route(
                "kn-test",
                "test.pages",
                true,
                "/api/pages",
                Target::Service(Service::Shell),
            ),
            route(
                "kn-test",
                "test.gone",
                true,
                "/api/gone",
                Target::Handler(kn_routes::Handler::NotFound),
            ),
            route(
                "core",
                "core.api.admin",
                true,
                "/api/admin/**",
                Target::Service(Service::Core),
            ),
            route("kn-test", "test.tenantless", false, "/api/global/**", identity),
            route("kn-test", "test.other", true, "/other/api/**", identity),
            route("kn-test", "test.any", true, "/api/*/x", identity),
            route("kn-test", "test.rest", true, "/**", Target::Service(Service::Shell)),
            issuer_based,
        ];
        assert_eq!(
            api_prefixes(&routes),
            BTreeSet::from(["gone", "pages", "shop"].map(str::to_owned))
        );
        // Core's index declares no module API: kn-notify's `/api/notify/**` is its own (C27).
        assert_eq!(module_api_prefixes(), BTreeSet::new());
    }

    /// The declared policy set compiles strictly against the route-check schema.
    #[test]
    fn declared_policies_compile() {
        let text = route_policies();
        assert!(text.contains("@id(\"route-permission\")"), "{text}");
        kn_routes::policies::compile(&text).unwrap();
    }
}
