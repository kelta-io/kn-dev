//! The view runtime's admission and its two routes (spec p2/29 → Metadata, admission and render;
//! annex §2–§4; spec p2/41 → Setup views; a security path, rule 10).
//!
//! A read holds one physical transaction from start to reply: UI input shared, tenant metadata
//! shared, the fixed observation, the narrowing to the tenant, then one fresh proof statement.
//! Only then is a definition loaded. The module alone makes these values; they neither serialize
//! nor leave it, except as the admitted document.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use core_api::body::{Target, resource_object_value};
use core_formula::ValueType;
use core_metadata::collection_schema;
use core_metadata::formulas::CollectionFormulas;
use core_metadata::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{Record, Tx};
use core_metadata::{FieldError, ViewCeilings, WriteError};
use core_model::canonical::{sha256_hex, to_canonical_string};
use core_model::{Collection, SystemCollectionRegistry};
use core_settings::api::RequestHead;
use core_views::{
    Area, Catalog, CollectionField, Descriptor, Input, Limits, Metric, ModuleRoute, PathLimits, Report, Reported,
    Severity, missing_targets, record_collections, record_paths,
};
use futures::FutureExt;
use futures::future::BoxFuture;
use kn_db::{
    ExportGuardMode, ExportWriteTarget, TenantId, TenantScope, TenantTx, ViewReadAuthority, ViewWriteAuthority,
};
use kn_jsonapi::{LinkBuilder, Policy};
use serde_json::{Map, Value, json};
use sqlx::Row;
use tokio::time::Instant;
use uuid::Uuid;

use crate::api::AuthzState;
use crate::error::{ApiError, document};
use crate::runtime::{TenantAuthorization, ViewTicket};

/// Runs `$body` on the transaction's connection.
macro_rules! on_conn {
    ($tx:expr, |$conn:ident| $body:expr) => {
        match $tx {
            Tx::Tenant(tx) => {
                let $conn = tx.conn();
                $body
            }
            Tx::PlatformFor(tx, _) | Tx::Platform(tx) => {
                let $conn = tx.conn();
                $body
            }
        }
    };
}

/// One served route of a distribution platform module (kn-dev spec p5/17 C20): its module, its
/// key and its derived route (kn-routes JSON, as an `edge_route` row stores it).
pub type PlatformRoute = (String, String, Value);

/// Kn-dev spec p4/16: the routes distribution platform modules serve every tenant, which no
/// tenant install row holds (`core_modules::routes::platform_served`, the `edge_route` rows owned
/// by `module:<id>` of a non-withdrawn version that serves every tenant). Each call reads them in
/// its own labelled platform read, never through a tenant's transaction (rule 4).
pub trait PlatformModuleRoutes: Send + Sync + std::fmt::Debug {
    /// The served routes of the modules among `modules` that are such platform modules, or of
    /// every one when `modules` is `None`.
    fn served<'a>(&'a self, modules: Option<&'a [String]>) -> BoxFuture<'a, Result<Vec<PlatformRoute>, String>>;
}

/// The authors' collection.
pub const UI_VIEWS: &str = "ui-views";
/// The render resource type.
pub const VIEW_RENDERS: &str = "view-renders";
/// The validation resource type.
pub const VIEW_VALIDATIONS: &str = "view-validations";

const MANAGE_TENANTS: &str = "MANAGE_TENANTS";
/// The field code of a reserved view name (spec p2/41 R29).
pub const NAME_RESERVED: &str = "viewNameReserved";
/// A write that would leave the setup chrome without its one visible outlet (spec p2/41 R24).
pub const CHROME_OUTLET: &str = "VIEW_CHROME_OUTLET";
const AUTHOR: &str = "CUSTOMIZE_APPLICATION";
/// Budget of one admission, from before the pool checkout to the commit.
pub(crate) const BUDGET: Duration = Duration::from_secs(10);
/// Budget of one [`Views::begin_write`] session, from before the pool checkout to the commit.
pub(crate) const WRITE_BUDGET: Duration = Duration::from_secs(30);

/// The fixed keys of the observation: never a caller's, never a prefix scan.
pub const LIMIT_KEYS: [&str; 12] = [
    "ui.views.max-bytes",
    "ui.views.max-nodes",
    "ui.views.max-depth",
    "ui.views.max-sources",
    "ui.views.max-actions",
    "ui.views.max-source-concurrency",
    "ui.views.max-source-page-size",
    "ui.views.max-binding-segments",
    "ui.views.source-timeout-ms",
    "ui.views.max-actions-per-event",
    "ui.views.catalog-max-components",
    "ui.views.catalog-max-bytes",
];

/// The fixed observation: G, the definitions and platform values of [`LIMIT_KEYS`], the grant.
const OBSERVE: &str = "SELECT h.incarnation, h.revision, h.schema_epoch, \
     COALESCE((SELECT jsonb_agg(jsonb_build_object('key', d.key, 'schema', d.schema, 'default', d.default_value, \
         'allowedScopes', d.allowed_scopes, 'exposure', d.exposure, 'owner', d.owner, 'platform', p.value)) \
       FROM setting_definition d \
       LEFT JOIN setting_platform_value p ON p.key = d.key AND p.scope = 'platform' \
       WHERE d.key = ANY($1)), '[]'::jsonb) AS definitions, \
     EXISTS (SELECT 1 FROM platform_admin g \
       WHERE g.grantee_tenant_id = $2 AND g.grantee_user_id = $3 AND g.revoked_at IS NULL) AS granted \
     FROM ui_input_head h";

/// The setup bit (spec p2/41 → Setup access) as one SQL expression over `t` (the tenant) and `u`
/// (the caller's `platform_user` row): an enabled setup route opens on a setup-grade permission
/// the caller holds, `MANAGE_TENANTS` only from the observed grant. `$grade` and `$granted` name
/// the statement's parameters for the setup-grade names and the grant. Admission's [`PROOF`] and
/// the message catalog's [`CALLER_FACTS`] share it, so the bit has one definition.
macro_rules! setup_access {
    ($grade:literal, $granted:literal) => {
        concat!(
            "EXISTS (SELECT 1 FROM ui_route r \
       CROSS JOIN LATERAL jsonb_array_elements_text( \
         CASE WHEN jsonb_typeof(r.permissions) = 'array' THEN r.permissions ELSE '[]'::jsonb END) AS p(name) \
       WHERE r.tenant_id = t.id AND r.area = 'setup' AND r.enabled IS NOT FALSE AND p.name = ANY(",
            $grade,
            ") \
         AND ((p.name = 'MANAGE_TENANTS' AND ",
            $granted,
            ") OR (p.name <> 'MANAGE_TENANTS' AND EXISTS ( \
           SELECT 1 FROM profile_system_permission s \
           JOIN permission c ON c.tenant_id = s.tenant_id AND c.name = s.permission_name AND NOT c.platform_only \
           WHERE s.tenant_id = t.id AND s.profile_id = b.profile_id AND s.permission_name = p.name))))"
        )
    };
}

/// The caller's profile (kn-dev spec p9/02 R26, C2): its bound assignment's when the request names
/// one (`$n`, live: `ACTIVE`), else the root projection `platform_user.profile_id` (a run's or a
/// write's own subject, which binds at the root).
macro_rules! bound_profile {
    ($assignment:literal) => {
        concat!(
            "SELECT CASE WHEN ",
            $assignment,
            "::uuid IS NULL THEN u.profile_id ELSE (SELECT oa.profile_id FROM org_assignment oa \
             WHERE oa.tenant_id = u.tenant_id AND oa.user_id = u.id AND oa.id = ",
            $assignment,
            "::uuid AND oa.status = 'ACTIVE') END AS profile_id"
        )
    };
}

/// Every fact an admission decides on, in one statement of the narrowed transaction: `$1` tenant,
/// `$2` subject, `$3` view name, `$4` setup-grade names, `$5` the observed grant, `$6` the fixed
/// keys, `$7` an extra permission the caller needs, `$8` also every view offered to agents (kn-dev
/// spec p8/10 R7's batch: false on every other path, so the statement is the render's), `$9` the
/// caller's bound assignment (kn-dev spec p9/02 R26; null: the root projection).
const PROOF: &str = concat!(
    // The caller facts are independent of the requested view. Materialization prevents
    // PostgreSQL from re-running the setup-route check for every view in a manifest batch.
    "WITH caller AS MATERIALIZED ( \
     SELECT t.id AS tenant_id, t.status AS tenant_status, a.revision, u.status AS user_status, u.user_type, b.profile_id, \
     h.incarnation, h.catalog_generation, h.limit_generation, \
     EXISTS (SELECT 1 FROM profile_system_permission s \
       JOIN permission c ON c.tenant_id = s.tenant_id AND c.name = s.permission_name AND NOT c.platform_only \
       WHERE s.tenant_id = t.id AND s.profile_id = b.profile_id AND s.permission_name = 'API_ACCESS') AS api_access, \
     EXISTS (SELECT 1 FROM profile_system_permission s \
       JOIN permission c ON c.tenant_id = s.tenant_id AND c.name = s.permission_name AND NOT c.platform_only \
       WHERE s.tenant_id = t.id AND s.profile_id = b.profile_id AND s.permission_name = $7) AS extra_held, \
     EXISTS (SELECT 1 FROM profile_system_permission s \
       JOIN permission c ON c.tenant_id = s.tenant_id AND c.name = s.permission_name AND NOT c.platform_only \
       WHERE s.tenant_id = t.id AND s.profile_id = b.profile_id AND s.permission_name = 'VIEW_SETUP') AS view_setup, ",
    setup_access!("$4", "$5"),
    " AS setup_access, \
     COALESCE((SELECT jsonb_object_agg(sv.key, sv.value) FROM setting_value sv \
       WHERE sv.tenant_id = t.id AND sv.scope = 'tenant' AND sv.key = ANY($6)), '{}'::jsonb) AS requests \
     FROM tenant t \
     JOIN authz_revision a ON a.tenant_id = t.id \
     JOIN ui_input_tenant_head h ON h.tenant_id = t.id \
     LEFT JOIN platform_user u ON u.tenant_id = t.id AND u.id = $2 \
     LEFT JOIN LATERAL (",
    bound_profile!("$9"),
    ") b ON true \
     WHERE t.id = $1) \
     SELECT caller.*, v.name AS view_name, v.id AS view_id, v.active, v.published, v.area, v.required_permission, \
     v.offered_to_agents, v.form_factor, \
     (SELECT max(r.version_number) FROM record_version r WHERE r.tenant_id = caller.tenant_id AND r.record_id = v.id) AS version, \
     EXISTS (SELECT 1 FROM profile_system_permission s \
       JOIN permission c ON c.tenant_id = s.tenant_id AND c.name = s.permission_name AND NOT c.platform_only \
       WHERE s.tenant_id = caller.tenant_id AND s.profile_id = caller.profile_id AND s.permission_name = v.required_permission) \
       AS permission_held \
     FROM caller \
     LEFT JOIN ui_view v ON v.tenant_id = caller.tenant_id AND (v.name = ANY($3) OR ($8 AND v.offered_to_agents))"
);

/// The caller facts the message catalog needs (spec p2/41 → Copy), in the caller's `TenantTx`:
/// `$1` tenant, `$2` subject, `$3` setup-grade names, `$4` the caller's platform-admin grant, `$5`
/// the caller's bound assignment (kn-dev spec p9/02 R26).
/// `setup` is admission's setup bit: an `INTERNAL` user and [`setup_access!`].
const CALLER_FACTS: &str = concat!(
    "SELECT u.locale, (u.user_type = 'INTERNAL' AND ",
    setup_access!("$3", "$4"),
    ") AS setup \
     FROM tenant t JOIN platform_user u ON u.tenant_id = t.id AND u.id = $2 \
     LEFT JOIN LATERAL (",
    bound_profile!("$5"),
    ") b ON true WHERE t.id = $1"
);

/// The caller's `users.locale` and setup bit (see [`CALLER_FACTS`]); `granted` is the caller's
/// current platform-admin grant, which opens a `MANAGE_TENANTS` setup route. A caller with no
/// user row has no locale and no setup access.
pub(crate) async fn caller_facts(
    tx: &mut TenantTx<'_>,
    tenant: Uuid,
    user: Uuid,
    granted: bool,
    setup_grade: &[String],
    assignment: Option<Uuid>,
) -> Result<(Option<String>, bool), sqlx::Error> {
    let row: Option<(Option<String>, Option<bool>)> = sqlx::query_as(CALLER_FACTS)
        .bind(tenant)
        .bind(user)
        .bind(setup_grade)
        .bind(granted)
        .bind(assignment)
        .fetch_optional(tx.conn())
        .await?;
    Ok(row.map_or((None, false), |(locale, setup)| (locale, setup.unwrap_or(false))))
}

/// Safe mode's proof (spec p2/41 R23): [`PROOF`]'s tenant, subject and head facts, without the
/// tenant's `ui_view` and `ui_route` rows. `$3` is the packaged view's required permission.
const SAFE_PROOF: &str = "SELECT t.status AS tenant_status, a.revision, u.status AS user_status, u.user_type, u.profile_id, \
     h.incarnation, h.catalog_generation, h.limit_generation, \
     EXISTS (SELECT 1 FROM profile_system_permission s \
       JOIN permission c ON c.tenant_id = s.tenant_id AND c.name = s.permission_name AND NOT c.platform_only \
       WHERE s.tenant_id = t.id AND s.profile_id = u.profile_id AND s.permission_name = 'API_ACCESS') AS api_access, \
     EXISTS (SELECT 1 FROM profile_system_permission s \
       JOIN permission c ON c.tenant_id = s.tenant_id AND c.name = s.permission_name AND NOT c.platform_only \
       WHERE s.tenant_id = t.id AND s.profile_id = u.profile_id AND s.permission_name = $3) AS permission_held, \
     COALESCE((SELECT jsonb_object_agg(sv.key, sv.value) FROM setting_value sv \
       WHERE sv.tenant_id = t.id AND sv.scope = 'tenant' AND sv.key = ANY($4)), '{}'::jsonb) AS requests \
     FROM tenant t \
     JOIN authz_revision a ON a.tenant_id = t.id \
     JOIN ui_input_tenant_head h ON h.tenant_id = t.id \
     LEFT JOIN platform_user u ON u.tenant_id = t.id AND u.id = $2 \
     WHERE t.id = $1";

/// The admitted row, from the live table (spec p2/41 → `render_reads_the_live_row`): `$3` is the
/// byte limit, so a definition over it never reaches this process.
const DEFINITION: &str = "SELECT active, published, area, required_permission, \
     octet_length(definition::text) > $3 AS over, \
     CASE WHEN octet_length(definition::text) <= $3 THEN definition END AS definition \
     FROM ui_view WHERE tenant_id = $1 AND id = $2";

/// Components of the tenant, at most `$2` rows.
const COMPONENTS: &str = "SELECT jsonb_build_object('key', key, 'version', version, 'placements', placements, \
     'bundle', bundle, 'surface', surface, 'renderers', renderers, 'propsSchema', props_schema, 'events', events, \
     'slots', slots) \
     FROM component WHERE tenant_id = $1 ORDER BY key LIMIT $2";
const ROUTES: &str = "SELECT name FROM ui_route WHERE tenant_id = $1";
/// What placing or changing a `flow.launch` needs (kn-dev spec p3/12 C13), and what a caller of
/// the validation route needs to learn whether a flow name exists.
pub(crate) const MANAGE_WORKFLOWS: &str = "MANAGE_WORKFLOWS";
/// The flows a definition's `flow.launch` actions name (kn-dev spec p3/12 C13).
const FLOWS: &str = "SELECT name FROM flow WHERE tenant_id = $1 AND name = ANY($2)";
/// What a caller needs to learn whether a `module` invoke's operation is a direct action (kn-dev
/// spec p6/06 C15): the permission that reads the installed versions' manifests.
/// The served routes of the active installs of the modules `$2` (kn-dev spec p4/16 G1; spec p4/06
/// C7's served set): module, route key and the derived route.
const MODULE_ROUTES: &str = "SELECT r.module_id, r.route_key, r.definition FROM tenant_module_route r \
     JOIN tenant_module m ON m.tenant_id = r.tenant_id AND m.id = r.tenant_module_id \
     WHERE r.tenant_id = $1 AND m.status = 'active' AND r.module_id = ANY($2)";
const MODULE_OPERATIONS_READ: &str = core_settings::authz::VIEW_SETUP;
/// The metrics a definition's `metric` sources name, active or not, with their dimensions (kn-dev
/// spec p8/09 R1, R18): the `metrics` rows, which only `VIEW_SETUP` reads.
const METRICS: &str = "SELECT name, dimensions FROM metric WHERE tenant_id = $1 AND name = ANY($2)";
/// The workspace's reports a definition's `kn.report` nodes name, with their parameters' keys
/// (kn-dev spec p11/07 R2). Somebody's own report is none.
const REPORTS: &str = "SELECT name, jsonb_path_query_array(definition, '$.parameters[*].key') FROM report \
     WHERE tenant_id = $1 AND owner_id IS NULL AND name = ANY($2)";
/// The direct actions among `$2` (kn-dev spec p6/06 C15): a key the install of its own module
/// records in `direct_actions`, and that module's `flow-tools` row of kind `module`, as a direct
/// call resolves it (spec p5/16 C3). The operation's first segment alone admits nothing.
const MODULE_OPERATIONS: &str = "SELECT f.key FROM flow_tool f \
     JOIN tenant_module m ON m.tenant_id = f.tenant_id AND f.owner = 'module:' || m.module_id \
     WHERE f.tenant_id = $1 AND f.kind = 'module' AND f.key = ANY($2) \
     AND left(f.key, length(m.module_id) + 1) = m.module_id || '.' AND f.key = ANY(m.direct_actions)";

fn broken(what: &str) -> ApiError {
    ApiError::busy(&format!("view admission: {what}"))
}

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "VIEW_NOT_FOUND", "View not found")
}

/// The stored area, failing closed (spec p2/41): any value but exactly `app` or `portal` (kn-dev
/// spec p5/10) reads as setup.
/// Whether a visible view is admitted at `subject`'s binding (kn-dev spec p9/05 R24, amended by
/// kn-dev spec p9/13 R2): below the root a `setup` view is admitted only when `offered` (the views
/// the manifest's setup routes at that binding place, [`offered_views`]) holds its `name`; `app`
/// and `portal` views are, as at the root. A refused one is the same `404 VIEW_NOT_FOUND` as an
/// invisible one.
fn admitted_at(subject: &Subject, header: &Header, name: &str, offered: &BTreeSet<String>) -> bool {
    subject.at_root || area_of(&header.area) != Area::Setup || offered.contains(name)
}

/// The permissions the bound profile of `$3` holds for user `$2` of tenant `$1` (kn-dev spec p9/13
/// R2): the names a route's `permissions` is matched against, as the principal's.
const HELD: &str = concat!(
    "SELECT s.permission_name FROM platform_user u CROSS JOIN LATERAL (",
    bound_profile!("$3"),
    ") b \
     JOIN profile_system_permission s ON s.tenant_id = u.tenant_id AND s.profile_id = b.profile_id \
     JOIN permission c ON c.tenant_id = s.tenant_id AND c.name = s.permission_name AND NOT c.platform_only \
     WHERE u.tenant_id = $1 AND u.id = $2"
);

/// Kn-dev spec p9/13 R2: the setup views a caller below the root may render: the targets and the
/// chrome of the `setup` routes the manifest lists at the binding, through the manifest's own
/// functions ([`core_api::ui_manifest::listed_routes`] and
/// [`core_api::ui_manifest::offered_setup_views`]). `routes` and `components` are the tenant's
/// rows; `held` the caller's permissions.
pub(crate) fn offered_views(
    registry: &SystemCollectionRegistry,
    routes: Vec<Record>,
    components: &[Record],
    setup_views: &[String],
    user_type: &str,
    held: impl Fn(&str) -> bool,
) -> BTreeSet<String> {
    use core_api::ui_manifest;
    let schemas = crate::api::manifest_schemas(registry);
    let routes = ui_manifest::conforming(core_model::ui_routes::UI_ROUTES, routes, &schemas.routes);
    let listed = ui_manifest::listed_routes(
        routes,
        user_type,
        &ui_manifest::setup_keys(components),
        &setup_views.iter().map(String::as_str).collect(),
        |name| registry.is_setup_grade(name),
        false,
    );
    ui_manifest::offered_setup_views(listed, held)
}

fn area_of(stored: &str) -> Area {
    match stored {
        "app" => Area::App,
        "portal" => Area::Portal,
        _ => Area::Setup,
    }
}

fn area_name(area: Area) -> &'static str {
    match area {
        Area::App => "app",
        Area::Setup => "setup",
        Area::Portal => "portal",
    }
}

/// Whether a view of `area` opens to a caller of `user_type` (spec p2/41, kn-dev spec p5/10 C16):
/// a `PORTAL` caller renders `portal` views and nothing else; an `INTERNAL` caller renders `app`
/// views, `portal` views with `VIEW_SETUP` (the builder's preview) and `setup` views with setup
/// access; any other type renders `app` views only.
fn opened(area: Area, user_type: Option<&str>, view_setup: bool, setup_access: bool) -> bool {
    match (user_type, area) {
        (Some("PORTAL"), area) => area == Area::Portal,
        (_, Area::App) => true,
        (Some("INTERNAL"), Area::Portal) => view_setup,
        (Some("INTERNAL"), Area::Setup) => setup_access,
        _ => false,
    }
}

/// The global head G.
#[derive(Clone, Copy, Debug)]
struct Head {
    incarnation: Uuid,
    revision: i64,
    schema_epoch: i32,
}

/// What the fixed observation returns, bound to the transaction it ran in.
#[derive(Debug)]
struct Observation {
    head: Head,
    ceilings: ViewCeilings,
    granted: bool,
}

/// Typed ceilings from the observed rows; anything off the approved shape breaks the proof.
fn ceilings(definitions: &Value) -> Result<ViewCeilings, String> {
    let rows = definitions.as_array().ok_or("definitions are not a list")?;
    let mut out = ViewCeilings::new();
    for row in rows {
        let key = row["key"].as_str().ok_or("a definition has no key")?;
        let scopes = row["allowedScopes"].as_array().ok_or("no scopes")?;
        let scoped = scopes.len() == 2 && ["platform", "tenant"].iter().all(|s| scopes.contains(&json!(s)));
        if !scoped || row["exposure"] != json!("admin") || row["owner"] != json!("core") {
            return Err(format!("{key} is not the approved definition"));
        }
        let maximum = row["schema"]["maximum"].as_u64().ok_or("no maximum")?;
        let value = if row["platform"].is_null() {
            &row["default"]
        } else {
            &row["platform"]
        };
        let value = value.as_u64().filter(|v| (1..=maximum).contains(v));
        out.insert(
            key.to_owned(),
            value.ok_or_else(|| format!("{key} has no valid ceiling"))?,
        );
    }
    if LIMIT_KEYS.iter().any(|key| !out.contains_key(*key)) {
        return Err("a fixed limit definition is missing".to_owned());
    }
    Ok(out)
}

/// The effective bounds: `min(valid tenant request, ceiling)`, each key required.
#[derive(Clone, Copy, Debug)]
struct Effective {
    limits: Limits,
    catalog_components: u64,
    catalog_bytes: u64,
}

fn effective(ceilings: &ViewCeilings, requests: &Value) -> Result<Effective, String> {
    let bound = |key: &str| -> Result<u64, String> {
        let ceiling = *ceilings.get(&format!("ui.views.{key}")).ok_or("a ceiling is missing")?;
        match requests.get(format!("ui.views.{key}")) {
            None => Ok(ceiling),
            Some(value) => value
                .as_u64()
                .filter(|value| *value >= 1)
                .map(|value| value.min(ceiling))
                .ok_or_else(|| format!("the tenant's {key} is not a positive integer")),
        }
    };
    Ok(Effective {
        limits: Limits {
            max_bytes: bound("max-bytes")?,
            max_nodes: bound("max-nodes")?,
            max_depth: bound("max-depth")?,
            max_sources: bound("max-sources")?,
            max_actions: bound("max-actions")?,
            max_source_concurrency: bound("max-source-concurrency")?,
            max_source_page_size: bound("max-source-page-size")?,
            max_binding_segments: bound("max-binding-segments")?,
            source_timeout_ms: bound("source-timeout-ms")?,
            max_actions_per_event: bound("max-actions-per-event")?,
        },
        catalog_components: bound("catalog-max-components")?,
        catalog_bytes: bound("catalog-max-bytes")?,
    })
}

/// The view header of the proof.
#[derive(Clone, Debug)]
struct Header {
    id: Uuid,
    active: bool,
    published: bool,
    area: String,
    required_permission: Option<String>,
    version: i32,
    permission_held: bool,
    /// Kn-dev spec p8/10 R1: the row's `offeredToAgents`.
    offered: bool,
    /// Kn-dev spec p8/02 W3: the row's `formFactor`.
    form_factor: String,
}

/// One proof statement's facts.
#[derive(Debug)]
struct Proof {
    tenant_status: String,
    revision: i64,
    user_status: Option<String>,
    user_type: Option<String>,
    profile: Option<Uuid>,
    incarnation: Uuid,
    catalog: i64,
    limit: i64,
    api_access: bool,
    extra_held: bool,
    /// The caller's profile holds `VIEW_SETUP`: an `INTERNAL` caller previews a portal view only
    /// with it (kn-dev spec p5/10 C16).
    view_setup: bool,
    setup_access: bool,
    requests: Value,
    header: Option<Header>,
}

impl Proof {
    fn visible(&self, granted: bool) -> Option<&Header> {
        let header = self.header.as_ref()?;
        if !header.active || !header.published {
            return None;
        }
        // `MANAGE_TENANTS` comes only from the current grant, never from a profile row.
        let permitted = match header.required_permission.as_deref() {
            None => true,
            Some(MANAGE_TENANTS) => granted,
            Some(_) => header.permission_held,
        };
        let opened = opened(
            area_of(&header.area),
            self.user_type.as_deref(),
            self.view_setup,
            self.setup_access,
        );
        (permitted && opened).then_some(header)
    }
}

impl Proof {
    /// Kn-dev spec p8/10 R4, R5: the render's facts, plus the agent conditions. `granted` is the
    /// observed grant for a person and `false` for a delegated request; the setup bit and the
    /// builder's portal preview never open a view here. A `portal` view opens only to a `PORTAL`
    /// caller, an `app` view to any other. `rule` adds `offeredToAgents` for an offered view.
    fn visible_for_agent(&self, granted: bool, rule: AgentRule) -> Option<&Header> {
        let header = self.header.as_ref()?;
        if !header.active || !header.published || header.form_factor != "standard" {
            return None;
        }
        if rule == AgentRule::Offered && !header.offered {
            return None;
        }
        let permitted = match header.required_permission.as_deref() {
            None => true,
            Some(MANAGE_TENANTS) => granted,
            Some(_) => header.permission_held,
        };
        let opened = match (self.user_type.as_deref(), area_of(&header.area)) {
            (Some("PORTAL"), area) => area == Area::Portal,
            (_, area) => area == Area::App,
        };
        (permitted && opened).then_some(header)
    }
}

/// What an agent read requires of a view on top of the render's proof (kn-dev spec p8/10 R4, R8).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentRule {
    /// A saved view shown by name: `offeredToAgents` too (R4).
    Offered,
    /// A record page or a route's view target: R4 without `offeredToAgents` (R8, R18).
    Page,
}

/// One admitted view of an agent read: its header, without the definition.
#[derive(Clone, Debug)]
pub struct AgentAdmitted {
    /// The view's name.
    pub name: String,
    /// The view's id.
    pub id: Uuid,
    /// `app` or `portal`.
    pub area: &'static str,
    /// The row's latest config version.
    pub version: i32,
}

/// One admitted view's stored row, read under the admission's fences.
#[derive(Clone, Debug)]
pub struct AgentDefinition {
    /// The admitted header.
    pub admitted: AgentAdmitted,
    /// The authors' label.
    pub display_name: String,
    /// What the view is for.
    pub description: Option<String>,
    /// The stored definition, as the render serves it.
    pub definition: Value,
    /// Its canonical SHA-256.
    pub content_hash: String,
}

/// The admitted rows of an agent read (kn-dev spec p8/10 R6, R7): the render's [`DEFINITION`]
/// columns for a batch of ids, with the labels.
const AGENT_DEFINITIONS: &str = "SELECT id, display_name, description, active, published, area, required_permission, \
     offered_to_agents, form_factor, \
     octet_length(definition::text) > $3 AS over, \
     CASE WHEN octet_length(definition::text) <= $3 THEN definition END AS definition \
     FROM ui_view WHERE tenant_id = $1 AND id = ANY($2)";

/// An agent read's one transaction (kn-dev spec p8/10 R4): the render's fences, observation and
/// ticket, held from the first proof to the commit. Every read of the answer runs on it.
pub struct AgentSession<'v> {
    views: &'v Views,
    subject: Subject,
    tx: TenantTx<'v>,
    ticket: ViewTicket,
    granted: bool,
    max_bytes: i64,
    headers: BTreeMap<String, Header>,
}

impl std::fmt::Debug for AgentSession<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentSession").finish_non_exhaustive()
    }
}

impl<'v> AgentSession<'v> {
    /// The narrowed transaction, for the answer's other reads (routes, slot rows).
    pub fn tx(&mut self) -> &mut TenantTx<'v> {
        &mut self.tx
    }

    /// The views among `names` (and, with `all_offered`, every offered view) that `rule` admits,
    /// sorted by name, in one proof statement of this session. A view it does not admit is
    /// simply absent: the caller answers the one uniform `404`.
    pub async fn admit(
        &mut self,
        names: &[&str],
        all_offered: bool,
        rule: AgentRule,
    ) -> Result<Vec<AgentAdmitted>, ApiError> {
        let rows = proof_rows(
            &mut self.tx,
            &self.subject,
            names,
            all_offered,
            self.granted,
            AUTHOR,
            self.views.authorization.registry().setup_grade(),
        )
        .await?;
        let mut admitted = BTreeMap::new();
        for row in &rows {
            let proof = decode_proof(row)?;
            let Some(header) = proof.visible_for_agent(self.granted, rule) else {
                continue;
            };
            let name: String = row.try_get("view_name").map_err(|e| ApiError::busy(&e))?;
            let entry = AgentAdmitted {
                name: name.clone(),
                id: header.id,
                area: area_name(area_of(&header.area)),
                version: header.version,
            };
            self.headers.insert(name.clone(), clone_header(header));
            admitted.insert(name, entry);
        }
        Ok(admitted.into_values().collect())
    }

    /// The stored rows of `admitted`, read from the live table with the render's byte limit; a
    /// header that moved under the fence, or a definition over the limit, fails the proof.
    pub async fn definitions(&mut self, admitted: &[AgentAdmitted]) -> Result<Vec<AgentDefinition>, ApiError> {
        if admitted.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<Uuid> = admitted.iter().map(|view| view.id).collect();
        let rows = sqlx::query(AGENT_DEFINITIONS)
            .bind(self.subject.tenant.as_uuid())
            .bind(&ids)
            .bind(self.max_bytes)
            .fetch_all(self.tx.conn())
            .await
            .map_err(|e| ApiError::busy(&e))?;
        let read = |e: sqlx::Error| ApiError::busy(&e);
        let mut by_id = BTreeMap::new();
        for row in rows {
            let id: Uuid = row.try_get("id").map_err(read)?;
            by_id.insert(id, row);
        }
        let mut out = Vec::with_capacity(admitted.len());
        for view in admitted {
            let row = by_id
                .get(&view.id)
                .ok_or_else(|| broken("the view row left under the fence"))?;
            let header = self
                .headers
                .get(&view.name)
                .ok_or_else(|| broken("a view was not admitted in this session"))?;
            let same = row.try_get::<bool, _>("active").map_err(read)? == header.active
                && row.try_get::<bool, _>("published").map_err(read)? == header.published
                && row.try_get::<String, _>("area").map_err(read)? == header.area
                && row.try_get::<Option<String>, _>("required_permission").map_err(read)? == header.required_permission
                && row.try_get::<bool, _>("offered_to_agents").map_err(read)? == header.offered
                && row.try_get::<String, _>("form_factor").map_err(read)? == header.form_factor;
            if !same {
                return Err(broken("the view header moved under the fence"));
            }
            if row.try_get::<bool, _>("over").map_err(read)? {
                return Err(broken("the stored definition is over the limit"));
            }
            let definition: Value = row.try_get("definition").map_err(read)?;
            let content_hash = sha256_hex(to_canonical_string(&definition).as_bytes());
            out.push(AgentDefinition {
                admitted: view.clone(),
                display_name: row.try_get("display_name").map_err(read)?,
                description: row.try_get("description").map_err(read)?,
                definition,
                content_hash,
            });
        }
        Ok(out)
    }

    /// The bundle check before and after the commit, as the render's.
    pub async fn finish(self) -> Result<(), ApiError> {
        self.views.still_holds(&self.subject, &self.ticket)?;
        self.tx.commit().await.map_err(|e| ApiError::busy(&e))?;
        self.views.still_holds(&self.subject, &self.ticket)
    }
}

fn clone_header(header: &Header) -> Header {
    Header {
        id: header.id,
        active: header.active,
        published: header.published,
        area: header.area.clone(),
        required_permission: header.required_permission.clone(),
        version: header.version,
        permission_held: header.permission_held,
        offered: header.offered,
        form_factor: header.form_factor.clone(),
    }
}

async fn prove(
    tx: &mut TenantTx<'_>,
    subject: &Subject,
    name: &str,
    granted: bool,
    extra: &str,
    setup_grade: &[String],
) -> Result<Proof, ApiError> {
    let rows = proof_rows(tx, subject, &[name], false, granted, extra, setup_grade).await?;
    decode_proof(&rows[0])
}

/// The tenant and subject joins always yield at least one proof, including for absent views.
async fn proof_rows(
    tx: &mut TenantTx<'_>,
    subject: &Subject,
    names: &[&str],
    offered: bool,
    granted: bool,
    extra: &str,
    setup_grade: &[String],
) -> Result<Vec<sqlx::postgres::PgRow>, ApiError> {
    let keys: Vec<&str> = LIMIT_KEYS.to_vec();
    let rows = sqlx::query(PROOF)
        .bind(subject.tenant.as_uuid())
        .bind(subject.user)
        .bind(names)
        .bind(setup_grade)
        .bind(granted)
        .bind(keys)
        .bind(extra)
        .bind(offered)
        .bind(subject.assignment)
        .fetch_all(tx.conn())
        .await
        .map_err(|e| ApiError::busy(&e))?;
    if rows.is_empty() {
        return Err(broken("the tenant's heads are missing"));
    }
    Ok(rows)
}

fn decode_proof(row: &sqlx::postgres::PgRow) -> Result<Proof, ApiError> {
    let read = |e: sqlx::Error| ApiError::busy(&e);
    let view_id: Option<Uuid> = row.try_get("view_id").map_err(read)?;
    let header = match view_id {
        None => None,
        Some(id) => Some(Header {
            id,
            active: row.try_get("active").map_err(read)?,
            published: row.try_get("published").map_err(read)?,
            area: row.try_get("area").map_err(read)?,
            required_permission: row.try_get("required_permission").map_err(read)?,
            version: row.try_get::<Option<i32>, _>("version").map_err(read)?.unwrap_or(0),
            permission_held: row.try_get("permission_held").map_err(read)?,
            offered: row.try_get("offered_to_agents").map_err(read)?,
            form_factor: row.try_get("form_factor").map_err(read)?,
        }),
    };
    Ok(Proof {
        tenant_status: row.try_get("tenant_status").map_err(read)?,
        revision: row.try_get("revision").map_err(read)?,
        user_status: row.try_get("user_status").map_err(read)?,
        user_type: row.try_get("user_type").map_err(read)?,
        profile: row.try_get("profile_id").map_err(read)?,
        incarnation: row.try_get("incarnation").map_err(read)?,
        catalog: row.try_get("catalog_generation").map_err(read)?,
        limit: row.try_get("limit_generation").map_err(read)?,
        api_access: row.try_get("api_access").map_err(read)?,
        extra_held: row.try_get("extra_held").map_err(read)?,
        view_setup: row.try_get("view_setup").map_err(read)?,
        setup_access: row.try_get("setup_access").map_err(read)?,
        requests: row.try_get("requests").map_err(read)?,
        header,
    })
}

/// Who asks: a verified tenant and subject, from the signed assertion alone.
#[derive(Clone, Debug)]
pub struct Subject {
    /// The URL's tenant.
    pub tenant: TenantId,
    /// Its scope.
    pub scope: TenantScope,
    /// The URL's slug, for the tenant's own refusals.
    pub slug: String,
    /// The user.
    pub user: Uuid,
    /// The user's bound assignment (kn-dev spec p9/02 R26): its profile decides; `None` reads the
    /// root projection (a write's or a run's subject, bound at the root).
    pub assignment: Option<Uuid>,
    /// Whether the user is bound at the tenant's root (kn-dev spec p9/05 R24): below it, a view
    /// of area `setup` is not admitted.
    pub at_root: bool,
}

/// A served definition.
#[derive(Debug)]
pub struct Rendered {
    /// The JSON:API document.
    pub body: Value,
}

/// A view admission that held: what a realtime watch keeps. Correlation data only.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WatchAdmission {
    /// The view's id: a name reused after a delete is a different view.
    pub view: Uuid,
    /// The view's area.
    pub setup: bool,
}

/// The view read and write coordinator, held by the gate and the routes.
pub struct Views {
    authorization: Arc<TenantAuthorization>,
    read: ViewReadAuthority,
    write: ViewWriteAuthority,
}

impl std::fmt::Debug for Views {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Views").finish_non_exhaustive()
    }
}

impl Views {
    /// Wiring: the two capabilities come from the bootstrap authority alone.
    pub fn new(authorization: Arc<TenantAuthorization>, authority: &kn_db::SecurityPreparationAuthority) -> Self {
        let (read, write) = authority.view_authorities();
        Self {
            authorization,
            read,
            write,
        }
    }

    /// Fences, observation and narrowing.
    async fn open(&self, subject: &Subject, deadline: Instant) -> Result<(TenantTx<'_>, Observation), ApiError> {
        let mut preparing = self
            .read
            .begin(&subject.scope, deadline)
            .await
            .map_err(|e| ApiError::busy(&e))?;
        let row = sqlx::query(OBSERVE)
            .bind(LIMIT_KEYS.to_vec())
            .bind(subject.tenant.as_uuid())
            .bind(subject.user)
            .fetch_optional(preparing.conn())
            .await
            .map_err(|e| ApiError::busy(&e))?;
        let observation = observation(row)?;
        let tx = preparing
            .narrow(kn_db::NodeBinding::root("core-authz:views"))
            .await
            .map_err(|e| ApiError::busy(&e))?;
        Ok((tx, observation))
    }

    /// Kn-dev spec p9/13 R2: below the root, when the proven view is a visible `setup` view, the setup views
    /// the manifest's routes at the binding place ([`offered_views`]), read in the admission's
    /// transaction; empty at the root and for any other view, which [`admitted_at`] decides alone.
    async fn offered_at_node(
        &self,
        tx: &mut TenantTx<'_>,
        subject: &Subject,
        proof: &Proof,
        granted: bool,
    ) -> Result<BTreeSet<String>, ApiError> {
        let setup = proof
            .visible(granted)
            .is_some_and(|header| area_of(&header.area) == Area::Setup);
        if subject.at_root || !setup {
            return Ok(BTreeSet::new());
        }
        let registry = self.authorization.registry();
        let (Some(routes), Some(components)) = (
            registry.get(core_model::ui_routes::UI_ROUTES),
            registry.get(core_model::components::COMPONENTS),
        ) else {
            return Err(broken("a collection of the manifest is missing"));
        };
        let busy = |e: core_metadata::WriteError| ApiError::busy(&e);
        let route_rows = core_metadata::store::list(&mut Tx::Tenant(tx), routes)
            .await
            .map_err(busy)?;
        let component_rows =
            core_metadata::store::list_fields(&mut Tx::Tenant(tx), components, core_api::ui_manifest::COMPONENT_FIELDS)
                .await
                .map_err(busy)?;
        let names = setup_views(tx).await.map_err(busy)?;
        let held: BTreeSet<String> = sqlx::query_scalar(HELD)
            .bind(subject.tenant.as_uuid())
            .bind(subject.user)
            .bind(subject.assignment)
            .fetch_all(tx.conn())
            .await
            .map_err(|e| ApiError::busy(&e))?
            .into_iter()
            .collect();
        let user_type = proof.user_type.as_deref().unwrap_or_default();
        Ok(offered_views(
            registry,
            route_rows,
            &component_rows,
            &names,
            user_type,
            |permission| {
                if permission == MANAGE_TENANTS {
                    granted
                } else {
                    held.contains(permission)
                }
            },
        ))
    }

    /// Tenant and subject checks, then the runtime's bundle check: R equals the installed
    /// generation, or nothing is decided.
    fn check(&self, subject: &Subject, proof: &Proof) -> Result<ViewTicket, ApiError> {
        if proof.tenant_status != "ACTIVE" {
            return Err(ApiError::tenant_not_found(&subject.slug));
        }
        if proof.user_status.as_deref() != Some("ACTIVE") {
            return Err(ApiError::unauthorized());
        }
        let ticket = self
            .authorization
            .inspect_view(subject.tenant, proof.revision, proof.profile)
            .ok_or_else(|| broken("authorization is converging"))?;
        if !proof.api_access {
            return Err(ApiError::forbidden("API access required"));
        }
        Ok(ticket)
    }

    fn still_holds(&self, subject: &Subject, ticket: &ViewTicket) -> Result<(), ApiError> {
        if self.authorization.view_ticket_holds(subject.tenant, ticket) {
            Ok(())
        } else {
            Err(broken("authorization changed during the read"))
        }
    }

    /// `GET /api/ui-views/{name}/render`'s whole read.
    pub async fn render(&self, subject: &Subject, name: &str, deadline: Instant) -> Result<Rendered, ApiError> {
        let (mut tx, observation) = self.open(subject, deadline).await?;
        let proof = prove(
            &mut tx,
            subject,
            name,
            observation.granted,
            AUTHOR,
            self.authorization.registry().setup_grade(),
        )
        .await?;
        let ticket = self.check(subject, &proof)?;
        let offered = self
            .offered_at_node(&mut tx, subject, &proof, observation.granted)
            .await?;
        let Some(header) = proof
            .visible(observation.granted)
            .filter(|header| admitted_at(subject, header, name, &offered))
        else {
            return Err(not_found());
        };
        let bounds = effective(&observation.ceilings, &proof.requests).map_err(|e| broken(&e))?;
        let max_bytes = i64::try_from(bounds.limits.max_bytes).map_err(|_| broken("limit range"))?;
        let row = sqlx::query(DEFINITION)
            .bind(subject.tenant.as_uuid())
            .bind(header.id)
            .bind(max_bytes)
            .fetch_optional(tx.conn())
            .await
            .map_err(|e| ApiError::busy(&e))?
            .ok_or_else(|| broken("the view row left under the fence"))?;
        let read = |e: sqlx::Error| ApiError::busy(&e);
        let same = row.try_get::<bool, _>("active").map_err(read)? == header.active
            && row.try_get::<bool, _>("published").map_err(read)? == header.published
            && row.try_get::<String, _>("area").map_err(read)? == header.area
            && row.try_get::<Option<String>, _>("required_permission").map_err(read)? == header.required_permission;
        if !same {
            return Err(broken("the view header moved under the fence"));
        }
        if row.try_get::<bool, _>("over").map_err(read)? {
            return Err(broken("the stored definition is over the limit"));
        }
        let definition: Value = row.try_get("definition").map_err(read)?;
        let hash = sha256_hex(to_canonical_string(&definition).as_bytes());
        let body = render_document(subject, name, header, &definition, &hash, &proof, &observation, &bounds);
        self.still_holds(subject, &ticket)?;
        tx.commit().await.map_err(|e| ApiError::busy(&e))?;
        self.still_holds(subject, &ticket)?;
        Ok(Rendered { body })
    }

    /// The same admission without the definition: a watch and the manifest's view targets.
    pub async fn admit(&self, subject: &Subject, name: &str, deadline: Instant) -> Result<WatchAdmission, ApiError> {
        let (mut tx, observation) = self.open(subject, deadline).await?;
        let proof = prove(
            &mut tx,
            subject,
            name,
            observation.granted,
            AUTHOR,
            self.authorization.registry().setup_grade(),
        )
        .await?;
        let ticket = self.check(subject, &proof)?;
        let offered = self
            .offered_at_node(&mut tx, subject, &proof, observation.granted)
            .await?;
        let Some(header) = proof
            .visible(observation.granted)
            .filter(|header| admitted_at(subject, header, name, &offered))
        else {
            return Err(not_found());
        };
        let admission = WatchAdmission {
            view: header.id,
            setup: area_of(&header.area) == Area::Setup,
        };
        self.still_holds(subject, &ticket)?;
        tx.commit().await.map_err(|e| ApiError::busy(&e))?;
        Ok(admission)
    }

    /// Kn-dev spec p8/10 R4, R5: opens an agent read for `subject`. The render's fences,
    /// observation, proof and checks (tenant, user, `API_ACCESS`, the bundle revision); a
    /// `delegated` request takes the platform-admin grant as `false`. The returned session admits
    /// views with [`AgentSession::admit`] and is committed with [`AgentSession::finish`].
    pub async fn admit_for_agent(
        &self,
        subject: &Subject,
        delegated: bool,
        deadline: Instant,
    ) -> Result<AgentSession<'_>, ApiError> {
        let (mut tx, observation) = self.open(subject, deadline).await?;
        let granted = observation.granted && !delegated;
        // The caller facts alone (no view name): the same statement every admission runs.
        let proof = prove(
            &mut tx,
            subject,
            "",
            granted,
            AUTHOR,
            self.authorization.registry().setup_grade(),
        )
        .await?;
        let ticket = self.check(subject, &proof)?;
        let bounds = effective(&observation.ceilings, &proof.requests).map_err(|e| broken(&e))?;
        let max_bytes = i64::try_from(bounds.limits.max_bytes).map_err(|_| broken("limit range"))?;
        Ok(AgentSession {
            views: self,
            subject: subject.clone(),
            tx,
            ticket,
            granted,
            max_bytes,
            headers: BTreeMap::new(),
        })
    }

    /// Safe mode's render (spec p2/41 R23): the packaged view `row` (stored form, from the embedded
    /// package) under the render's fences, observation and ticket, without reading the tenant's
    /// `ui_view` or `ui_route` rows. `setup_access` is computed over the embedded routes by the
    /// caller. The same uniform `404` refuses.
    pub async fn render_packaged(
        &self,
        subject: &Subject,
        name: &str,
        row: &Record,
        setup_access: bool,
        deadline: Instant,
    ) -> Result<Rendered, ApiError> {
        let text = |field: &str| row.get(field).and_then(Value::as_str).map(str::to_owned);
        let flag = |field: &str| row.get(field).and_then(Value::as_bool).unwrap_or(false);
        let required_permission = text("requiredPermission");
        let (mut tx, observation) = self.open(subject, deadline).await?;
        let keys: Vec<&str> = LIMIT_KEYS.to_vec();
        let found = sqlx::query(SAFE_PROOF)
            .bind(subject.tenant.as_uuid())
            .bind(subject.user)
            .bind(required_permission.as_deref())
            .bind(keys)
            .fetch_optional(tx.conn())
            .await
            .map_err(|e| ApiError::busy(&e))?
            .ok_or_else(|| broken("the tenant's heads are missing"))?;
        let read = |e: sqlx::Error| ApiError::busy(&e);
        let id = row
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or_else(|| broken("a packaged view has no id"))?;
        let proof = Proof {
            tenant_status: found.try_get("tenant_status").map_err(read)?,
            revision: found.try_get("revision").map_err(read)?,
            user_status: found.try_get("user_status").map_err(read)?,
            user_type: found.try_get("user_type").map_err(read)?,
            profile: found.try_get("profile_id").map_err(read)?,
            incarnation: found.try_get("incarnation").map_err(read)?,
            catalog: found.try_get("catalog_generation").map_err(read)?,
            limit: found.try_get("limit_generation").map_err(read)?,
            api_access: found.try_get("api_access").map_err(read)?,
            extra_held: false,
            view_setup: false,
            setup_access,
            requests: found.try_get("requests").map_err(read)?,
            header: Some(Header {
                id,
                active: flag("active"),
                published: flag("published"),
                area: text("area").unwrap_or_default(),
                required_permission,
                version: 0,
                permission_held: found.try_get("permission_held").map_err(read)?,
                offered: flag("offeredToAgents"),
                form_factor: text("formFactor").unwrap_or_else(|| "standard".to_owned()),
            }),
        };
        let ticket = self.check(subject, &proof)?;
        let Some(header) = proof.visible(observation.granted) else {
            return Err(not_found());
        };
        let bounds = effective(&observation.ceilings, &proof.requests).map_err(|e| broken(&e))?;
        let definition = row.get("definition").cloned().unwrap_or(Value::Null);
        let canonical = to_canonical_string(&definition);
        if canonical.len() as u64 > bounds.limits.max_bytes {
            return Err(broken("the packaged definition is over the limit"));
        }
        let hash = sha256_hex(canonical.as_bytes());
        let body = render_document(subject, name, header, &definition, &hash, &proof, &observation, &bounds);
        self.still_holds(subject, &ticket)?;
        tx.commit().await.map_err(|e| ApiError::busy(&e))?;
        self.still_holds(subject, &ticket)?;
        Ok(Rendered { body })
    }

    /// `POST /api/ui-view-validations`: a save's checks, nothing written.
    #[allow(clippy::too_many_arguments)]
    pub async fn validate(
        &self,
        subject: &Subject,
        registry: &SystemCollectionRegistry,
        definition: &Value,
        published: bool,
        area: Area,
        form_factor: Option<&str>,
        deadline: Instant,
    ) -> Result<Report, ApiError> {
        let (mut tx, observation) = self.open(subject, deadline).await?;
        let proof = prove(
            &mut tx,
            subject,
            "",
            observation.granted,
            AUTHOR,
            self.authorization.registry().setup_grade(),
        )
        .await?;
        let ticket = self.check(subject, &proof)?;
        if !proof.extra_held {
            return Err(ApiError::forbidden("Validating a view needs CUSTOMIZE_APPLICATION"));
        }
        let bounds = effective(&observation.ceilings, &proof.requests).map_err(|e| broken(&e))?;
        if to_canonical_string(definition).len() as u64 > bounds.limits.max_bytes {
            return Err(too_large());
        }
        // C13: a caller without MANAGE_WORKFLOWS learns no flow name here.
        let flows_known =
            crate::author::holds_now(&mut Tx::Tenant(&mut tx), subject.tenant, subject.user, MANAGE_WORKFLOWS)
                .await
                .map_err(ApiError::from)?;
        // Kn-dev spec p6/06 C15: nor a direct action without the read of the manifests.
        let operations_known = crate::author::holds_now(
            &mut Tx::Tenant(&mut tx),
            subject.tenant,
            subject.user,
            MODULE_OPERATIONS_READ,
        )
        .await
        .map_err(ApiError::from)?;
        let known = Known {
            flows: flows_known,
            operations: operations_known,
            // Kn-dev spec p8/09 R18: the `metrics` rows are `VIEW_SETUP`'s to read, as the
            // manifests are; any other caller is answered "exists, any dimensions".
            metrics: operations_known,
            applying: None,
            platform: self.authorization.platform_module_routes().map(|routes| &**routes),
        };
        let catalog = TenantCatalog::load(&mut Tx::Tenant(&mut tx), registry, &bounds, definition, &known, None)
            .await
            .map_err(ApiError::from)?;
        // Kn-dev spec ops/ui-portability R10: the validation reports what a write would refuse.
        let required_renderers = crate::portability::required(&mut Tx::Tenant(&mut tx))
            .await
            .map_err(ApiError::from)?;
        // Kn-dev spec p8/02 W3: a watch view is checked against `watch` alone.
        let required_renderers = core_views::portability::required_for(form_factor, &required_renderers);
        let report = core_views::validate(&Input {
            definition,
            published,
            area,
            catalog: &catalog,
            limits: bounds.limits,
            required_renderers: &required_renderers,
            existing: false,
            report_layout: false,
        });
        self.still_holds(subject, &ticket)?;
        tx.commit().await.map_err(|e| ApiError::busy(&e))?;
        Ok(report)
    }

    /// The writable session of `ui-views` and `setting-values`: the same fences with metadata
    /// exclusive, then the same proof, and the ceilings as the write's evidence.
    pub(crate) async fn begin_write(&self, subject: &Subject) -> Result<WriteSession<'_>, ApiError> {
        let deadline = Instant::now() + WRITE_BUDGET;
        let mut preparing = self
            .write
            .begin_with_export_guards(
                &subject.scope,
                &[ExportWriteTarget::existing(
                    subject.scope.clone(),
                    ExportGuardMode::RowExclusive,
                )],
                deadline,
            )
            .await
            .map_err(|e| ApiError::busy(&e))?;
        let row = sqlx::query(OBSERVE)
            .bind(LIMIT_KEYS.to_vec())
            .bind(subject.tenant.as_uuid())
            .bind(subject.user)
            .fetch_optional(preparing.conn())
            .await
            .map_err(|e| ApiError::busy(&e))?;
        let observation = observation(row)?;
        let mut tx = preparing
            .narrow(kn_db::NodeBinding::root("core-authz:views"))
            .await
            .map_err(|e| ApiError::busy(&e))?;
        let proof = prove(
            &mut tx,
            subject,
            "",
            observation.granted,
            AUTHOR,
            self.authorization.registry().setup_grade(),
        )
        .await?;
        let ticket = self.check(subject, &proof)?;
        Ok(WriteSession {
            tx,
            ceilings: observation.ceilings,
            version: ticket.version(),
            granted: observation.granted,
            deadline,
        })
    }
}

/// The view ceilings of a package or config apply (spec p2/31; kn-dev spec p4/08 C13: a module's
/// `ui-views` rows): the fixed observation [`Views::begin_write`] makes, on the apply's preparing
/// transaction under its locks, so the view hook's limits are the same platform values.
pub(crate) async fn apply_ceilings<'c, E>(conn: E) -> Result<ViewCeilings, ApiError>
where
    E: sqlx::Executor<'c, Database = sqlx::Postgres>,
{
    let row = sqlx::query(OBSERVE)
        .bind(LIMIT_KEYS.to_vec())
        .bind(Uuid::nil())
        .bind(Uuid::nil())
        .fetch_optional(conn)
        .await
        .map_err(|e| ApiError::busy(&e))?;
    Ok(observation(row)?.ceilings)
}

/// A [`Views::begin_write`] session.
pub(crate) struct WriteSession<'a> {
    /// The transaction, fenced and proven.
    pub(crate) tx: TenantTx<'a>,
    /// The view ceilings, the write's evidence.
    pub(crate) ceilings: ViewCeilings,
    /// The authorization version the proof was checked at.
    pub(crate) version: core_model::AuthorizationVersion,
    /// Whether the caller holds the platform-admin grant.
    pub(crate) granted: bool,
    /// When kn-db stops running the session's statements ([`WRITE_BUDGET`] after it began).
    /// A write that fails past it ran out of time: a retryable `503`, never a `500`.
    pub(crate) deadline: Instant,
}

fn observation(row: Option<sqlx::postgres::PgRow>) -> Result<Observation, ApiError> {
    let row = row.ok_or_else(|| broken("the global head is missing"))?;
    let read = |e: sqlx::Error| ApiError::busy(&e);
    let definitions: Value = row.try_get("definitions").map_err(read)?;
    Ok(Observation {
        head: Head {
            incarnation: row.try_get("incarnation").map_err(read)?,
            revision: row.try_get("revision").map_err(read)?,
            schema_epoch: row.try_get("schema_epoch").map_err(read)?,
        },
        ceilings: ceilings(&definitions).map_err(|e| broken(&e))?,
        granted: row.try_get("granted").map_err(read)?,
    })
}

fn too_large() -> ApiError {
    ApiError::at(
        StatusCode::PAYLOAD_TOO_LARGE,
        "VIEW_TOO_LARGE",
        "The definition is over the limit",
        "/data/attributes/definition",
    )
}

#[allow(clippy::too_many_arguments)]
fn render_document(
    subject: &Subject,
    name: &str,
    header: &Header,
    definition: &Value,
    hash: &str,
    proof: &Proof,
    observation: &Observation,
    bounds: &Effective,
) -> Value {
    let limits = &bounds.limits;
    let area = area_name(area_of(&header.area));
    json!({
        "data": {
            "type": VIEW_RENDERS,
            "id": name,
            "attributes": {
                "contractVersion": 1,
                "viewVersion": header.version,
                "area": area,
                "contentHash": hash,
                "definition": definition,
            },
            "meta": {
                "viewStamp": {
                    "viewId": header.id,
                    "viewVersion": header.version,
                    "tenantId": subject.tenant.as_uuid(),
                    "subjectId": subject.user,
                    "tenantIncarnation": proof.incarnation,
                    "globalIncarnation": observation.head.incarnation,
                    "authzRevision": proof.revision.to_string(),
                    "catalogGeneration": proof.catalog.to_string(),
                    "limitGeneration": proof.limit.to_string(),
                    "globalGeneration": observation.head.revision.to_string(),
                    "schemaEpoch": observation.head.schema_epoch,
                },
                "effectiveLimits": {
                    "maxBytes": limits.max_bytes,
                    "maxNodes": limits.max_nodes,
                    "maxDepth": limits.max_depth,
                    "maxSources": limits.max_sources,
                    "maxActions": limits.max_actions,
                    "maxSourceConcurrency": limits.max_source_concurrency,
                    "maxSourcePageSize": limits.max_source_page_size,
                    "maxBindingSegments": limits.max_binding_segments,
                    "sourceTimeoutMs": limits.source_timeout_ms,
                    "maxActionsPerEvent": limits.max_actions_per_event,
                },
            },
        },
    })
}

/// The tenant's catalog and routes, read on the caller's transaction.
struct TenantCatalog<'a> {
    components: BTreeMap<String, Descriptor>,
    routes: BTreeSet<String>,
    collections: BTreeMap<String, Vec<CollectionField>>,
    /// Per collection, its derived fields the user cannot edit (kn-dev spec p8/16 R26).
    fixed: BTreeMap<String, BTreeSet<String>>,
    /// The flows the definition names that exist; `None` when the caller may not learn flow
    /// names, so every name answers as found (C13: no name oracle).
    flows: Option<BTreeSet<String>>,
    /// The direct actions the definition's `module` invokes name that the tenant offers; `None`
    /// when the caller may not learn them, so every well-formed one answers as found (kn-dev spec
    /// p6/06 C15, as C13 for flows).
    operations: Option<BTreeSet<String>>,
    /// The module routes the definition's `module-route` sources name that the tenant serves
    /// (kn-dev spec p4/16 G1); `None` when the caller may not learn them, as for direct actions.
    module_routes: Option<BTreeMap<(String, String), ModuleRoute>>,
    /// The metrics the definition's `metric` sources name that exist, active or not, with their
    /// dimensions (kn-dev spec p8/09 R18); `None` when the caller may not learn them.
    metrics: Option<BTreeMap<String, Metric>>,
    /// The workspace's reports the definition's `kn.report` nodes name (kn-dev spec p11/07 R2).
    /// `None` when its author may not learn of them.
    reports: Option<BTreeMap<String, Reported>>,
    /// The settings a page's paths are checked against (kn-dev spec p8/40 R25, R26).
    path_limits: PathLimits,
    registry: &'a SystemCollectionRegistry,
}

/// What the caller may learn, and the module version an apply installs.
struct Known<'k> {
    /// Whether flow names (C13).
    flows: bool,
    /// Whether direct actions (kn-dev spec p6/06 C15).
    operations: bool,
    /// Whether metric names and dimensions (kn-dev spec p8/09 R18).
    metrics: bool,
    /// The module a package apply installs and its version's direct actions: its install row is
    /// written after the package's rows, so its own views are checked against these alone.
    applying: Option<Applying<'k>>,
    /// The routes distribution platform modules serve every tenant (kn-dev spec p4/16), when
    /// wired.
    platform: Option<&'k dyn PlatformModuleRoutes>,
}

/// The module a package apply installs, with its version's direct actions and readable routes
/// (kn-dev spec p6/06 C15, p4/16 G1).
#[derive(Clone, Copy)]
struct Applying<'k> {
    module: &'k str,
    operations: &'k BTreeSet<String>,
    /// Readable route key → `*` segments.
    routes: &'k BTreeMap<String, usize>,
}

/// Whether the shell's `adapter` offers `operation` (kn-dev spec p6/06 C15): `flow.launch`, or a
/// `module` operation of the tool-key form that `operations` holds. `operations` is `None` for a
/// caller who may not learn direct actions: every well-formed one answers as found.
fn offered(operations: Option<&BTreeSet<String>>, adapter: &str, operation: &str) -> bool {
    match adapter {
        core_views::FLOW_ADAPTER => operation == core_views::FLOW_LAUNCH,
        core_views::MODULE_ADAPTER => {
            module_of(operation).is_some() && operations.is_none_or(|operations| operations.contains(operation))
        }
        _ => false,
    }
}

/// `<moduleId>.<key>`: a direct action's tool key, split at its first dot (spec p5/16 C1).
fn module_of(operation: &str) -> Option<&str> {
    operation
        .split_once('.')
        .filter(|(module, key)| !module.is_empty() && !key.is_empty())
        .map(|(module, _)| module)
}

/// Kn-dev spec p8/40 R26: the platform's include and formula path settings, on the check's own
/// transaction. A tenant may set the formula depth.
async fn path_limits(tx: &mut Tx<'_, '_>, tenant: TenantId) -> Result<PathLimits, WriteError> {
    let query = sqlx::query_as::<_, (String, Value)>(
        "SELECT d.key, COALESCE(t.value, p.value, d.default_value) FROM setting_definition d \
         LEFT JOIN setting_platform_value p ON p.key = d.key AND p.scope = 'platform' \
         LEFT JOIN setting_value t ON t.key = d.key AND t.scope = 'tenant' AND t.tenant_id = $1 \
         WHERE d.key IN ('query.include.max-paths', 'query.include.max-depth', 'formulas.related.max-depth')",
    )
    .bind(tenant.as_uuid());
    let rows = on_conn!(tx, |conn| query.fetch_all(conn).await).map_err(WriteError::Database)?;
    let mut limits = PathLimits::default();
    for (key, value) in rows {
        let Some(value) = value.as_u64().and_then(|value| usize::try_from(value).ok()) else {
            continue;
        };
        match key.as_str() {
            "query.include.max-paths" => limits.paths = value,
            "query.include.max-depth" => limits.depth = value,
            _ => limits.formula_depth = value,
        }
    }
    Ok(limits)
}

impl<'a> TenantCatalog<'a> {
    /// The catalog a check of `definition` reads, on `tx`; with `end`, the names and fields a
    /// config plan writes or removes laid over the stored ones (kn-dev spec p8/17 R10). The
    /// components and module routes are stored only: a plan does not write them.
    async fn load(
        tx: &mut Tx<'_, '_>,
        registry: &'a SystemCollectionRegistry,
        bounds: &Effective,
        definition: &Value,
        known: &Known<'_>,
        end: Option<&PlanEnd<'_>>,
    ) -> Result<Self, WriteError> {
        let tenant = tx
            .tenant()
            .ok_or_else(|| WriteError::Internal("a view catalog read needs a tenant".into()))?;
        // One over the bound, so a catalog over it is seen, not truncated.
        let most = i64::try_from(bounds.catalog_components.saturating_add(1)).unwrap_or(i64::MAX);
        let query = sqlx::query_scalar::<_, Value>(COMPONENTS)
            .bind(tenant.as_uuid())
            .bind(most);
        let rows = on_conn!(tx, |conn| query.fetch_all(conn).await).map_err(WriteError::Database)?;
        let bytes: u64 = rows.iter().map(|row| to_canonical_string(row).len() as u64).sum();
        if rows.len() as u64 > bounds.catalog_components || bytes > bounds.catalog_bytes {
            return Err(WriteError::Unavailable {
                code: "VIEW_CATALOG_UNAVAILABLE",
                detail: "The component catalog is over its limit".to_owned(),
                retry_after_secs: 5,
            });
        }
        let components = rows
            .iter()
            .filter_map(Descriptor::from_record)
            .map(|descriptor| (descriptor.key.clone(), descriptor))
            .collect();
        let query = sqlx::query_scalar::<_, String>(ROUTES).bind(tenant.as_uuid());
        let routes = on_conn!(tx, |conn| query.fetch_all(conn).await).map_err(WriteError::Database)?;
        let routes = laid_over(end, "ui-routes", routes.into_iter().collect());
        let mut collections = BTreeMap::new();
        let mut fixed = BTreeMap::new();
        // Each further round loads the next target on a record block's path (kn-dev specs p8/29 R3,
        // p8/40 R25). A name is asked for once, so the rounds end.
        let paths = record_paths(definition);
        let mut asked = BTreeSet::new();
        let mut names = record_collections(definition);
        while !names.is_empty() {
            for name in std::mem::take(&mut names) {
                if !asked.insert(name.clone()) {
                    continue;
                }
                if let Some(end) = end {
                    if let Some(user) = end.state.collection(&name, end.stored) {
                        collections.insert(name, end_fields(&user, registry));
                        continue;
                    }
                    if end.state.removed("collections", &name) {
                        continue;
                    }
                }
                if let Some(schema) = collection_schema::schema(tx, registry, &name).await? {
                    collections.insert(name.clone(), collection_fields(&schema));
                    fixed.insert(name, fixed_fields(&schema));
                }
            }
            names = missing_targets(&paths, &collections)
                .into_iter()
                .filter(|name| !asked.contains(name))
                .collect();
        }
        let named: Vec<String> = core_views::flow_launches(definition)
            .into_iter()
            .filter_map(|(_, flow)| flow.map(str::to_owned))
            .collect();
        let flows = if !known.flows {
            None
        } else if named.is_empty() {
            Some(BTreeSet::new())
        } else {
            let query = sqlx::query_scalar::<_, String>(FLOWS)
                .bind(tenant.as_uuid())
                .bind(named);
            let found = on_conn!(tx, |conn| query.fetch_all(conn).await).map_err(WriteError::Database)?;
            Some(laid_over(end, "flows", found.into_iter().collect()))
        };
        let operations = if known.operations {
            Some(Self::operations(tx, tenant, definition, known.applying.map(|a| (a.module, a.operations))).await?)
        } else {
            None
        };
        // Who may learn direct actions may learn the routes the tenant serves (VIEW_SETUP).
        let module_routes = if known.operations {
            Some(Self::module_routes(tx, tenant, definition, known.applying, known.platform).await?)
        } else {
            None
        };
        let reports = if known.metrics {
            Some(Self::reports(tx, tenant, definition, end).await?)
        } else {
            None
        };
        let metrics = if known.metrics {
            let mut metrics = Self::metrics(tx, tenant, definition).await?;
            if let Some(end) = end {
                let (_, removed) = end.state.names("metrics");
                metrics.retain(|name, _| !removed.contains(name));
                for (name, content) in end.state.items("metrics") {
                    metrics.insert(
                        name.to_owned(),
                        Metric {
                            dimensions: Some(dimensions_of(content.get("dimensions"))),
                        },
                    );
                }
            }
            Some(metrics)
        } else {
            None
        };
        Ok(Self {
            components,
            routes,
            collections,
            fixed,
            path_limits: path_limits(tx, tenant).await?,
            flows,
            operations,
            module_routes,
            metrics,
            reports,
            registry,
        })
    }

    /// The workspace's reports among the definition's `kn.report` nodes (kn-dev spec p11/07 R2), as
    /// metrics are matched: one query bound to the names the definition uses ([`REPORTS`]), with
    /// what `end` writes or removes over it.
    async fn reports(
        tx: &mut Tx<'_, '_>,
        tenant: TenantId,
        definition: &Value,
        end: Option<&PlanEnd<'_>>,
    ) -> Result<BTreeMap<String, Reported>, WriteError> {
        let named: BTreeSet<&str> = core_views::report_blocks(definition)
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        if named.is_empty() {
            return Ok(BTreeMap::new());
        }
        let of = |keys: Option<&Value>| Reported {
            parameters: Some(
                keys.and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|key| key.as_str().map(str::to_owned))
                    .collect(),
            ),
        };
        let query = sqlx::query_as::<_, (String, Value)>(REPORTS)
            .bind(tenant.as_uuid())
            .bind(named.iter().copied().collect::<Vec<_>>());
        let rows = on_conn!(tx, |conn| query.fetch_all(conn).await).map_err(WriteError::Database)?;
        let mut reports: BTreeMap<String, Reported> =
            rows.into_iter().map(|(name, keys)| (name, of(Some(&keys)))).collect();
        if let Some(end) = end {
            let (_, removed) = end.state.names("reports");
            reports.retain(|name, _| !removed.contains(name));
            for (name, content) in end.state.items("reports") {
                let parameters = content
                    .get("definition")
                    .and_then(|definition| definition.get("parameters"));
                let keys = parameters.and_then(Value::as_array).into_iter().flatten();
                let keys: Vec<Value> = keys.filter_map(|one| one.get("key").cloned()).collect();
                reports.insert(name.to_owned(), of(Some(&Value::Array(keys))));
            }
        }
        Ok(reports)
    }

    /// The metrics among the definition's `metric` sources (kn-dev spec p8/09 R18), active or not,
    /// as flows are matched: one query bound to the names the definition uses ([`METRICS`]). A
    /// dimension is its `field`; a malformed `dimensions` value declares none.
    async fn metrics(
        tx: &mut Tx<'_, '_>,
        tenant: TenantId,
        definition: &Value,
    ) -> Result<BTreeMap<String, Metric>, WriteError> {
        let named: Vec<String> = core_views::metric_sources(definition)
            .into_iter()
            .map(str::to_owned)
            .collect();
        if named.is_empty() {
            return Ok(BTreeMap::new());
        }
        let query = sqlx::query_as::<_, (String, Option<Value>)>(METRICS)
            .bind(tenant.as_uuid())
            .bind(named);
        let rows = on_conn!(tx, |conn| query.fetch_all(conn).await).map_err(WriteError::Database)?;
        Ok(rows
            .into_iter()
            .map(|(name, dimensions)| {
                let dimensions = dimensions_of(dimensions.as_ref());
                (
                    name,
                    Metric {
                        dimensions: Some(dimensions),
                    },
                )
            })
            .collect())
    }

    /// The routes among the definition's `module-route` sources (kn-dev spec p4/16 G1). A route of
    /// the module `applying` installs is that version's alone; any other is read from the active
    /// installs' served routes ([`MODULE_ROUTES`]), in one query bound to the modules named, and a
    /// module with no such row from the routes `platform` serves every tenant (kn-dev spec p4/16:
    /// a distribution platform module has no install row), as the manifest's `moduleRoutes` lists
    /// them.
    async fn module_routes(
        tx: &mut Tx<'_, '_>,
        tenant: TenantId,
        definition: &Value,
        applying: Option<Applying<'_>>,
        platform: Option<&dyn PlatformModuleRoutes>,
    ) -> Result<BTreeMap<(String, String), ModuleRoute>, WriteError> {
        let mut found = BTreeMap::new();
        let mut asked = BTreeSet::new();
        let wanted = core_views::module_route_sources(definition);
        for (module, route) in &wanted {
            match applying {
                Some(apply) if apply.module == *module => {
                    if let Some(stars) = apply.routes.get(*route) {
                        found.insert(
                            ((*module).to_owned(), (*route).to_owned()),
                            ModuleRoute {
                                stars: Some(*stars),
                                readable: true,
                            },
                        );
                    }
                }
                _ => {
                    asked.insert((*module).to_owned());
                }
            }
        }
        if asked.is_empty() {
            return Ok(found);
        }
        let query = sqlx::query_as::<_, (String, String, Value)>(MODULE_ROUTES)
            .bind(tenant.as_uuid())
            .bind(asked.iter().cloned().collect::<Vec<_>>());
        let mut rows = on_conn!(tx, |conn| query.fetch_all(conn).await).map_err(WriteError::Database)?;
        let installed: BTreeSet<&str> = rows.iter().map(|(module, _, _)| module.as_str()).collect();
        let uninstalled: Vec<String> = asked
            .iter()
            .filter(|module| !installed.contains(module.as_str()))
            .cloned()
            .collect();
        if let Some(platform) = platform.filter(|_| !uninstalled.is_empty()) {
            let served = platform
                .served(Some(&uninstalled))
                .await
                .map_err(|e| WriteError::Unavailable {
                    code: "DATABASE_BUSY",
                    detail: format!("The platform module routes cannot be read: {e}"),
                    retry_after_secs: 1,
                })?;
            rows.extend(served.into_iter().filter(|(module, _, _)| uninstalled.contains(module)));
        }
        for (module, key, stored) in rows {
            if !wanted.iter().any(|(m, r)| *m == module && *r == key) {
                continue;
            }
            let methods = stored["methods"].as_array().map(Vec::as_slice).unwrap_or_default();
            let path = stored["path"].as_str().unwrap_or_default();
            let route = ModuleRoute::of(
                path,
                methods.iter().filter_map(Value::as_str),
                stored["auth"].as_str().unwrap_or_default(),
                stored["kind"].as_str(),
            );
            found.insert((module, key), route);
        }
        Ok(found)
    }

    /// The direct actions among the definition's `module` invokes (kn-dev spec p6/06 C15). An
    /// operation of the module `applying` installs is that version's alone, whatever an older
    /// install row says; any other is read on the caller's transaction ([`MODULE_OPERATIONS`]),
    /// in one query bound to the names the definition uses.
    async fn operations(
        tx: &mut Tx<'_, '_>,
        tenant: TenantId,
        definition: &Value,
        applying: Option<(&str, &BTreeSet<String>)>,
    ) -> Result<BTreeSet<String>, WriteError> {
        let mut found = BTreeSet::new();
        let mut asked = Vec::new();
        for operation in core_views::module_invokes(definition) {
            let Some(module) = module_of(operation) else {
                continue;
            };
            match applying {
                Some((installing, keys)) if installing == module => {
                    if keys.contains(operation) {
                        found.insert(operation.to_owned());
                    }
                }
                _ => asked.push(operation.to_owned()),
            }
        }
        if !asked.is_empty() {
            let query = sqlx::query_scalar::<_, String>(MODULE_OPERATIONS)
                .bind(tenant.as_uuid())
                .bind(asked);
            found.extend(on_conn!(tx, |conn| query.fetch_all(conn).await).map_err(WriteError::Database)?);
        }
        Ok(found)
    }
}

/// A metric's dimensions: each one's `field`; a malformed `dimensions` value declares none.
fn dimensions_of(dimensions: Option<&Value>) -> Vec<String> {
    dimensions
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|dimension| dimension.get("field")?.as_str().map(str::to_owned))
        .collect()
}

/// A config plan's end state as a view check reads it (kn-dev spec p8/17 R10).
pub(crate) struct PlanEnd<'p> {
    /// The stored items with the plan's laid over them, its deletes taken out.
    pub state: core_metadata::plan_checks::EndState<'p>,
    /// The stored user collections, by name.
    pub stored: &'p BTreeMap<String, core_storage::definition::UserCollection>,
}

/// `stored` names of `kind`, with a plan's end state laid over them.
fn laid_over(end: Option<&PlanEnd<'_>>, kind: &'static str, mut stored: BTreeSet<String>) -> BTreeSet<String> {
    if let Some(end) = end {
        let (present, removed) = end.state.names(kind);
        stored.retain(|name| !removed.contains(name));
        stored.extend(present);
    }
    stored
}

/// The facts of an end-state user collection's active fields, as [`collection_fields`] gives a
/// stored one's: the storage facts come from the field type the served definition resolves
/// against, `registry`'s catalog with the collection's own tenant types (kn-dev spec p8/15 R1).
fn end_fields(
    user: &core_storage::definition::UserCollection,
    registry: &SystemCollectionRegistry,
) -> Vec<CollectionField> {
    use core_catalogs::StorageType;
    let catalog = user.catalog(registry.catalog());
    user.fields
        .iter()
        .filter(|field| field.active)
        .map(|field| {
            let attributes = &field.attributes;
            let entry = catalog.get(&field.type_key);
            let formula = entry.is_some_and(|entry| entry.computed) || attributes.formula.is_some();
            let storage = entry.and_then(|entry| entry.storage_type);
            let many = entry.is_some_and(|entry| entry.storage_config.as_ref().is_some_and(|config| config.many));
            let codec = entry.and_then(|entry| entry.codec);
            // Kn-dev spec p8/16 R20: the server fills a derived field the user cannot edit.
            let derived = attributes.system_maintained
                || attributes.rollup.is_some()
                || attributes.auto_number.is_some()
                || attributes.derive.as_ref().is_some_and(|derive| !derive.editable);
            CollectionField {
                name: field.name.clone(),
                type_key: field.type_key.clone(),
                must_supply: field.required && !derived && attributes.default.is_none() && !formula,
                references: field.reference_target.clone(),
                numeric: !formula
                    && !many
                    && matches!(
                        storage,
                        Some(StorageType::Integer | StorageType::Float | StorageType::Decimal)
                    ),
                ordered: !formula
                    && !attributes.encrypted
                    && storage.is_some_and(|storage| {
                        core_catalogs::filter::Operator::Gt.applies_to_field(storage, many, codec)
                    }),
                stored: !formula && !derived,
                formula,
                value_type: Some(end_value_type(attributes, storage, many, codec.is_some())),
                protected: attributes.encrypted,
                conditional: attributes.applicable_when.is_some(),
            }
        })
        .collect()
}

/// An end-state field's formula type, as [`CollectionFormulas::logical_type`] types a stored one.
fn end_value_type(
    attributes: &core_storage::definition::FieldAttributes,
    storage: Option<core_catalogs::StorageType>,
    many: bool,
    codec: bool,
) -> ValueType {
    use core_catalogs::StorageType;
    if let Some(formula) = &attributes.formula {
        return serde_json::from_value(json!(formula.return_type)).unwrap_or(ValueType::Text);
    }
    if many {
        return ValueType::Json;
    }
    match storage {
        _ if codec => ValueType::Text,
        Some(StorageType::Integer | StorageType::Float | StorageType::Decimal) => ValueType::Number,
        Some(StorageType::Boolean) => ValueType::Boolean,
        Some(StorageType::Date) => ValueType::Date,
        Some(StorageType::Datetime) => ValueType::Datetime,
        Some(StorageType::Money) => ValueType::Money,
        Some(StorageType::Json | StorageType::Bytes | StorageType::Vector) => ValueType::Json,
        _ => ValueType::Text,
    }
}

/// The facts of `schema`'s fields (spec p2/34 R6, R11). A system-maintained or defaulted field
/// needs no control for a form to save, nor does a derived field the user cannot edit: the server
/// fills it (kn-dev spec p8/16 R20). Kn-dev spec p8/15 R1: the storage facts come from the
/// served definition too: its JSON Schema property's `type` (`integer` or `number` for integer,
/// float and decimal storage, a catalog entry over them included; a formula's is an `anyOf`) and
/// `readOnly` (a rollup's and an auto-number's, which resolve as system-maintained), and the
/// field's `operators` (`gt`: what `_aggregate`'s `minOf` and `maxOf` take) and `computed` (a
/// formula, which no filter or measure takes).
fn collection_fields(schema: &Value) -> Vec<CollectionField> {
    let fields = schema["fields"].as_array().map(Vec::as_slice).unwrap_or_default();
    fields
        .iter()
        .filter_map(|field| {
            let flag = |name: &str| field[name].as_bool().unwrap_or(false);
            let name = field["name"].as_str()?;
            let property = &schema["schema"]["properties"][name];
            let types: Vec<&str> = match &property["type"] {
                Value::String(one) => vec![one.as_str()],
                Value::Array(many) => many.iter().filter_map(Value::as_str).collect(),
                _ => Vec::new(),
            };
            let formula = flag("computed");
            Some(CollectionField {
                name: name.to_owned(),
                type_key: field["type"].as_str().unwrap_or_default().to_owned(),
                must_supply: flag("required")
                    && !flag("systemMaintained")
                    && !flag("readOnly")
                    && !derived_fixed(field)
                    && field.get("default").is_none(),
                references: field["reference"]["target"].as_str().map(str::to_owned),
                numeric: !formula && types.iter().any(|kind| matches!(*kind, "integer" | "number")),
                ordered: !formula
                    && field["operators"]
                        .as_array()
                        .is_some_and(|operators| operators.iter().any(|op| op["name"] == "gt")),
                stored: !formula
                    && !flag("systemMaintained")
                    && !flag("readOnly")
                    && property["readOnly"] != Value::Bool(true),
                formula,
                value_type: Some(served_value_type(field, &types)),
                protected: flag("encrypted"),
                conditional: field.get("applicableWhen").is_some_and(|when| !when.is_null()),
            })
        })
        .collect()
}

/// A served field's formula type: its `returnType`, else its property's JSON type, as
/// kn-ui-core types it from the same definition (`record_form::formula_schema`).
fn served_value_type(field: &Value, types: &[&str]) -> ValueType {
    if let Ok(declared) = serde_json::from_value::<ValueType>(field["returnType"].clone()) {
        return declared;
    }
    let of = |kind: &str| types.contains(&kind);
    match field["type"].as_str() {
        _ if of("integer") || of("number") => ValueType::Number,
        _ if of("boolean") => ValueType::Boolean,
        Some("DATE") => ValueType::Date,
        Some("DATETIME") => ValueType::Datetime,
        _ if of("object") || of("array") => ValueType::Json,
        _ => ValueType::Text,
    }
}

/// Whether `field` is derived and not editable (kn-dev spec p8/16 R20): its served `derive` is an
/// object, as a caller who may not read its sources is still served `{editable}` (R18).
fn derived_fixed(field: &Value) -> bool {
    let derive = &field[core_metadata::derive::ATTRIBUTE];
    derive.is_object() && derive["editable"] != Value::Bool(true)
}

/// The names of `schema`'s derived fields the user cannot edit (kn-dev spec p8/16 R26).
fn fixed_fields(schema: &Value) -> BTreeSet<String> {
    let fields = schema["fields"].as_array().map(Vec::as_slice).unwrap_or_default();
    fields
        .iter()
        .filter(|field| derived_fixed(field))
        .filter_map(|field| field["name"].as_str().map(str::to_owned))
        .collect()
}

impl Catalog for TenantCatalog<'_> {
    fn component(&self, key: &str) -> Option<&Descriptor> {
        self.components.get(key)
    }

    fn route(&self, name: &str) -> bool {
        self.routes.contains(name)
    }

    /// The shell's adapters: `flow` with its one operation, `flow.launch` (kn-dev spec p3/12 C13),
    /// and `module`, whose operations are the tenant's direct actions (kn-dev spec p6/06 C15). The
    /// `service` adapter comes with its owning slice (spec p2/29 Q2).
    fn adapter(&self, adapter: &str, operation: &str) -> bool {
        offered(self.operations.as_ref(), adapter, operation)
    }

    fn flow(&self, name: &str) -> bool {
        self.flows.as_ref().is_none_or(|flows| flows.contains(name))
    }

    /// The route as the tenant serves it (kn-dev spec p4/16 G1). A caller who may not learn the
    /// served routes is answered "readable, any params" for every well-formed name.
    fn module_route(&self, module: &str, route: &str) -> Option<ModuleRoute> {
        match &self.module_routes {
            None => Some(ModuleRoute {
                stars: None,
                readable: true,
            }),
            Some(routes) => routes.get(&(module.to_owned(), route.to_owned())).copied(),
        }
    }

    /// The metric as the tenant has it (kn-dev spec p8/09 R18). A caller who may not learn metrics
    /// is answered "exists, any dimensions" for every well-formed name.
    fn metric(&self, name: &str) -> Option<Metric> {
        match &self.metrics {
            None => Some(Metric { dimensions: None }),
            Some(metrics) => metrics.get(name).cloned(),
        }
    }

    /// The report as the workspace has it (kn-dev spec p11/07 R2). Who may not learn of reports is
    /// answered "exists, any parameters".
    fn report(&self, name: &str) -> Option<Reported> {
        match &self.reports {
            None => Some(Reported::default()),
            Some(reports) => reports.get(name).cloned(),
        }
    }

    fn field_type(&self, collection: &str, field: &str) -> Option<ValueType> {
        let collection = self.registry.get(collection)?;
        CollectionFormulas::logical_schema(collection)
            .get(field)
            .map(|field| field.value_type)
    }

    fn collection_fields(&self, collection: &str) -> Option<&[CollectionField]> {
        self.collections.get(collection).map(Vec::as_slice)
    }

    fn path_limits(&self) -> PathLimits {
        self.path_limits
    }

    fn derived_fixed(&self, collection: &str, field: &str) -> bool {
        self.fixed.get(collection).is_some_and(|fixed| fixed.contains(field))
    }
}

/// `definition`'s diagnostics as the write's refusal.
fn refusal(report: &Report) -> Vec<FieldError> {
    report
        .diagnostics
        .iter()
        .filter(|item| item.severity == Severity::Error)
        .map(|item| {
            let mut meta = Map::new();
            meta.insert("diagnostic".to_owned(), json!(item.code));
            if !item.formula.is_empty() {
                meta.insert("diagnostics".to_owned(), json!(item.formula));
            }
            FieldError::new(
                &format!("definition{}", item.pointer),
                "VIEW_INVALID",
                item.message.clone(),
            )
            .with_meta(meta)
        })
        .collect()
}

/// The ceilings of a write: its proof, or the owning platform transaction's fixed read.
async fn write_ceilings(context: &HookContext<'_>, tx: &mut Tx<'_, '_>) -> Result<ViewCeilings, WriteError> {
    if let Some(ceilings) = context.user_authorization.and_then(|evidence| evidence.view_ceilings()) {
        return Ok(ceilings.clone());
    }
    let Tx::PlatformFor(platform, _) = tx else {
        return Err(WriteError::Internal("a view write without its proof".into()));
    };
    let row = sqlx::query(OBSERVE)
        .bind(LIMIT_KEYS.to_vec())
        .bind(Uuid::nil())
        .bind(Uuid::nil())
        .fetch_optional(platform.conn())
        .await?;
    let observation = observation(row).map_err(|e| WriteError::Internal(e.code().to_owned()))?;
    Ok(observation.ceilings)
}

/// The tenant's requests, on the write's own transaction.
async fn requests(tx: &mut Tx<'_, '_>) -> Result<Value, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("a view write needs a tenant".into()))?;
    let query = sqlx::query_scalar::<_, Value>(
        "SELECT COALESCE(jsonb_object_agg(key, value), '{}'::jsonb) FROM setting_value \
         WHERE tenant_id = $1 AND scope = 'tenant' AND key = ANY($2)",
    )
    .bind(tenant.as_uuid())
    .bind(LIMIT_KEYS.to_vec());
    on_conn!(tx, |conn| query.fetch_one(conn).await).map_err(WriteError::Database)
}

/// `ui-views`: a save runs the validator, under the fences the gate already holds.
#[derive(Debug, Default)]
pub struct ViewDefinition {
    /// The routes distribution platform modules serve every tenant (kn-dev spec p4/16).
    platform: Option<Arc<dyn PlatformModuleRoutes>>,
}

impl ValidatorHook for ViewDefinition {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            // Kn-dev spec p8/10 R2: only an `app` or `portal` view of form factor `standard` may be
            // offered to agents. Nothing else of the definition is checked here: kn-mcp's catalog
            // checks it at show time.
            if let Some(error) = offer_problem(after) {
                return Err(WriteError::View {
                    status: 422,
                    errors: vec![error],
                });
            }
            let ceilings = write_ceilings(&context, tx).await?;
            let bounds = effective(&ceilings, &requests(tx).await?).map_err(WriteError::Internal)?;
            let null = Value::Null;
            let definition = after.get("definition").unwrap_or(&null);
            // Kn-dev spec p6/06 C15: a user writer learns whether a `module` invoke names a direct
            // action only with the read of the manifests; every other writer is the platform's.
            let operations = match context.actor {
                core_metadata::Actor::User { tenant_id, user_id, .. } => {
                    crate::author::holds_now(tx, *tenant_id, *user_id, MODULE_OPERATIONS_READ).await?
                }
                core_metadata::Actor::Guest { .. } => false,
                core_metadata::Actor::PlatformAdmin { .. } | core_metadata::Actor::Platform(_) => true,
            };
            let apply = context.pipeline.apply();
            let known = Known {
                // A write that adds or changes a flow.launch passed the author limit first (C13).
                flows: true,
                operations,
                // Kn-dev spec p8/09 R18: strict for every writer. A `ui-views` writer holds
                // CUSTOMIZE_APPLICATION, which writes `metrics` rows too, so names are no secret.
                metrics: true,
                // The module this package apply installs, with its version's direct actions.
                applying: apply.and_then(|apply| {
                    Some(Applying {
                        module: apply.module()?,
                        operations: apply.direct_actions(),
                        routes: apply.readable_routes(),
                    })
                }),
                platform: self.platform.as_deref(),
            };
            let catalog = TenantCatalog::load(tx, context.registry, &bounds, definition, &known, None).await?;
            // Kn-dev spec ops/ui-portability R8, R10: every write runs the full check.
            let required_renderers = crate::portability::required(tx).await?;
            judge_view(after, before.is_some(), &bounds, &catalog, &required_renderers).map(|()| Vec::new())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `after` holds the stored definition, `published`, `area`, `name` and `formFactor` on an
        // update that does not send them, and the diagnostics echo the definition. The limits are
        // in every render.
        StoredRead::each(
            &Trigger::AnyUpdate,
            UI_VIEWS,
            &[
                "definition",
                "published",
                "area",
                "name",
                "formFactor",
                "offeredToAgents",
            ],
        )
    }
}

/// The checks of one `ui-views` row past its offer (kn-dev spec p8/17 C3: the save's hook and a
/// config plan share them): the size limit, `core_views::validate` with the portability renderers
/// and the outlet's rules, against `catalog`.
fn judge_view(
    after: &Record,
    existing: bool,
    bounds: &Effective,
    catalog: &TenantCatalog<'_>,
    required_renderers: &[String],
) -> Result<(), WriteError> {
    let null = Value::Null;
    let definition = after.get("definition").unwrap_or(&null);
    if to_canonical_string(definition).len() as u64 > bounds.limits.max_bytes {
        return Err(WriteError::View {
            status: 413,
            errors: vec![FieldError::new(
                "definition",
                "VIEW_TOO_LARGE",
                "The definition is over the limit",
            )],
        });
    }
    let published = after.get("published").and_then(Value::as_bool).unwrap_or(false);
    let area = area_of(after.get("area").and_then(Value::as_str).unwrap_or("app"));
    // A watch view (kn-dev spec p8/02 W3) against `watch` instead of the required renderers.
    let form_factor = after.get("formFactor").and_then(Value::as_str);
    let required_renderers = core_views::portability::required_for(form_factor, required_renderers);
    let report = core_views::validate(&Input {
        definition,
        published,
        area,
        catalog,
        limits: bounds.limits,
        required_renderers: &required_renderers,
        existing,
        report_layout: false,
    });
    if !report.valid() {
        return Err(WriteError::View {
            status: 422,
            errors: refusal(&report),
        });
    }
    // Spec p2/41 R24: the outlet's rules, and the published chrome keeps its one outlet.
    let chrome = published && after.get("name").and_then(Value::as_str) == Some(core_views::CHROME_VIEW);
    match core_views::outlet_problem(definition, area, chrome, catalog) {
        Some(problem) => Err(WriteError::View {
            status: 400,
            errors: vec![FieldError::new("definition", CHROME_OUTLET, problem)],
        }),
        None => Ok(()),
    }
}

/// What a config plan's check of its `ui-views` items reads besides the end state (kn-dev spec
/// p8/17 R13): the apply's ceilings, read under the plan's locks, and what the caller may learn.
pub(crate) struct PlanViews<'p> {
    /// The platform's ceilings.
    pub ceilings: &'p ViewCeilings,
    /// The caller holds `MODULE_OPERATIONS_READ` (on the meet for a delegated caller).
    pub operations: bool,
    /// The routes distribution platform modules serve every tenant, when wired.
    pub platform: Option<&'p dyn PlatformModuleRoutes>,
    /// The distribution's module ids, whose prefixes name reserved views.
    pub modules: &'p [String],
}

/// Kn-dev spec p8/17 R9: the save checks of one `ui-views` item a config plan writes, as the apply
/// would run them for this caller, against the plan's end state. `before` is the stored row on
/// update. The refusal is the apply's `WriteError`.
pub(crate) async fn plan_problems(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    collection: &Collection,
    plan: &PlanViews<'_>,
    end: &PlanEnd<'_>,
    before: Option<&Record>,
    after: &Record,
) -> Result<(), WriteError> {
    if let Some(error) = name_problem(true, registry, collection, plan.modules, before, after) {
        return Err(WriteError::Validation(vec![error]));
    }
    if let Some(error) = offer_problem(after) {
        return Err(WriteError::View {
            status: 422,
            errors: vec![error],
        });
    }
    let bounds = effective(plan.ceilings, &requests(tx).await?).map_err(WriteError::Internal)?;
    let known = Known {
        flows: true,
        operations: plan.operations,
        metrics: true,
        applying: None,
        platform: plan.platform,
    };
    let null = Value::Null;
    let definition = after.get("definition").unwrap_or(&null);
    let catalog = TenantCatalog::load(tx, registry, &bounds, definition, &known, Some(end)).await?;
    let required_renderers = crate::portability::required(tx).await?;
    judge_view(after, before.is_some(), &bounds, &catalog, &required_renderers)?;
    // `assigned-view`: the end state's active slot assignments that name this view.
    let slots: Vec<Record> = end.state.items("ui-slot-assignments").into_values().cloned().collect();
    match crate::slots::assigned_problems(&slots, before, after) {
        errors if errors.is_empty() => Ok(()),
        errors => Err(WriteError::Validation(errors)),
    }
}

/// The code of an offer R2 refuses (kn-dev spec p8/10).
pub const VIEW_NOT_OFFERABLE: &str = "VIEW_NOT_OFFERABLE";

/// Kn-dev spec p8/10 R2: a row offered to agents must be of area `app` or `portal` (any other
/// stored value reads as setup) and of form factor `standard` (absent counts).
pub(crate) fn offer_problem(after: &Record) -> Option<FieldError> {
    if after.get("offeredToAgents").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let area = area_of(after.get("area").and_then(Value::as_str).unwrap_or("app"));
    let standard = after
        .get("formFactor")
        .and_then(Value::as_str)
        .is_none_or(|value| value == "standard");
    if area == Area::Setup {
        return Some(FieldError::new(
            "offeredToAgents",
            VIEW_NOT_OFFERABLE,
            "Only a view of area app or portal may be offered to agents",
        ));
    }
    (!standard).then(|| {
        FieldError::new(
            "offeredToAgents",
            VIEW_NOT_OFFERABLE,
            "A watch view cannot be offered to agents",
        )
    })
}

/// `ui-views` names under `core.` or an embedded module's prefix (spec p2/41 R29): only a package
/// install or a reset creates one, so a tenant cannot take over a seeded name and reset finds its
/// row. An API caller's create of one is refused.
#[derive(Debug, Default)]
pub struct ViewName {
    /// The ids of the distribution's modules (kn-dev spec p4/07 C28: the distribution set).
    modules: Vec<String>,
}

/// Whether `after` is the embedded package's view `name`: its definition, area and flags as packaged.
fn is_packaged_content(
    registry: &SystemCollectionRegistry,
    collection: &Collection,
    name: &str,
    after: &Record,
) -> bool {
    core_metadata::packaged::rows(registry, collection)
        .into_iter()
        .find(|row| row.get("name").and_then(Value::as_str) == Some(name))
        .is_some_and(|packaged| {
            ["definition", "area", "published", "active"]
                .iter()
                .all(|field| packaged.get(*field) == after.get(*field))
        })
}

impl ValidatorHook for ViewName {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let api = context.actor.is_api_caller();
            let problem = name_problem(api, context.registry, context.collection, &self.modules, before, after);
            Ok(problem.into_iter().collect())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `after` holds the stored name on an update that does not send it.
        StoredRead::each(&Trigger::AnyUpdate, UI_VIEWS, &["name"])
    }
}

/// Spec p2/41 R29 for one `ui-views` write (kn-dev spec p8/17 C3: the save's hook and a config
/// plan share it): an API caller's new name under `core.` or a distribution module's prefix is
/// reserved, except a create of the packaged content (a user-run reset, spec p2/41 R21).
fn name_problem(
    api: bool,
    registry: &SystemCollectionRegistry,
    collection: &Collection,
    modules: &[String],
    before: Option<&Record>,
    after: &Record,
) -> Option<FieldError> {
    let name = after.get("name").and_then(Value::as_str).unwrap_or_default();
    let kept = before.and_then(|row| row.get("name")).and_then(Value::as_str) == Some(name);
    if !api || kept || !core_views::is_reserved_view_name(name, modules) {
        return None;
    }
    if before.is_none() && is_packaged_content(registry, collection, name, after) {
        return None;
    }
    Some(FieldError::new(
        "name",
        NAME_RESERVED,
        "This view name is reserved for packages",
    ))
}

/// `setting-values`: a tenant request above the ceiling is refused when the write holds the
/// proof. The settings service's own write has none: its value is clamped at every read.
#[derive(Debug, Default)]
pub struct LimitRequest;

impl ValidatorHook for LimitRequest {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(key) = after.get("key").and_then(Value::as_str) else {
                return Ok(Vec::new());
            };
            let ceiling = context
                .user_authorization
                .and_then(|evidence| evidence.view_ceilings())
                .and_then(|ceilings| ceilings.get(key));
            let (Some(ceiling), Some(value)) = (ceiling, after.get("value").and_then(Value::as_u64)) else {
                return Ok(Vec::new());
            };
            if value > *ceiling {
                return Ok(vec![FieldError::new(
                    "value",
                    "VALIDATION_FAILED",
                    format!("The platform allows at most {ceiling}"),
                )]);
            }
            Ok(Vec::new())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `after` holds the stored key and value on an update that does not send them.
        StoredRead::each(&Trigger::AnyUpdate, "setting-values", &["key", "value"])
    }
}

/// This module's hooks. `modules`: the ids of the distribution's modules, whose prefixes are
/// reserved view names (spec p2/41 R29); `platform`: the routes distribution platform modules
/// serve, which a view's `module-route` source may name (kn-dev spec p4/16).
pub fn hooks(
    builder: HooksBuilder,
    modules: &[String],
    platform: Option<Arc<dyn PlatformModuleRoutes>>,
) -> HooksBuilder {
    let names = ViewName {
        modules: modules.to_vec(),
    };
    builder
        .validator(UI_VIEWS, "view-name", Arc::new(names))
        .validator(UI_VIEWS, "view-definition", Arc::new(ViewDefinition { platform }))
        .validator("setting-values", "view-limit-request", Arc::new(LimitRequest))
}

/// The two routes admit no query parameter.
pub(crate) const NONE: Policy = Policy::NONE;

pub(crate) fn no_store(mut response: Response, value: &'static str) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(value));
    response
}

pub(crate) fn subject(caller: &crate::caller::Caller, slug: String) -> Subject {
    Subject {
        tenant: caller.tenant.id,
        scope: caller.tenant.scope(),
        slug,
        user: caller.principal.user_id,
        assignment: Some(caller.binding.assignment),
        at_root: caller.binding.is_root(caller.tenant.id.as_uuid()),
    }
}

/// The names of the tenant's views of area `setup`: any stored value but exactly `app` or `portal`
/// reads as setup, so a bad SQL value fails closed (spec p2/41, kn-dev spec p5/10). Names only:
/// definitions stay out of a manifest read.
pub(crate) async fn setup_views(tx: &mut TenantTx<'_>) -> Result<Vec<String>, core_metadata::WriteError> {
    sqlx::query_scalar("SELECT name FROM ui_view WHERE area IS DISTINCT FROM 'app' AND area IS DISTINCT FROM 'portal'")
        .fetch_all(tx.conn())
        .await
        .map_err(core_metadata::WriteError::Database)
}

fn manifest_view(row: &Record) -> Option<&str> {
    let target = row.get("target")?;
    if target.get("kind")?.as_str()? != "view" {
        return None;
    }
    target.get("ref")?.as_str()
}

/// Checks static view targets of routes, slots and the watch views (kn-dev spec p8/02 W3)
/// together using the render's admission
/// (annex §2). A denied target must not leak its ref or title.
pub(crate) async fn filter_manifest_targets<const N: usize>(
    views: Option<&Views>,
    caller: &crate::caller::Caller,
    slug: &str,
    rows: [Vec<Record>; N],
) -> Result<[Vec<Record>; N], ApiError> {
    let names: std::collections::BTreeSet<&str> = rows.iter().flatten().filter_map(manifest_view).collect();
    if names.is_empty() {
        return Ok(rows);
    }
    let views = views.ok_or_else(|| broken("not wired"))?;
    let subject = subject(caller, slug.to_owned());
    let refs: Vec<&str> = names.into_iter().collect();
    let (mut tx, observation) = views.open(&subject, Instant::now() + BUDGET).await?;
    let proofs = proof_rows(
        &mut tx,
        &subject,
        &refs,
        false,
        observation.granted,
        AUTHOR,
        views.authorization.registry().setup_grade(),
    )
    .await?;
    let mut admitted = std::collections::BTreeSet::new();
    // All rows come from one SQL statement and carry the same tenant/subject evidence.
    let ticket = views.check(&subject, &decode_proof(&proofs[0])?)?;
    for row in &proofs {
        if decode_proof(row)?.visible(observation.granted).is_some() {
            let name: String = row.try_get("view_name").map_err(|e| ApiError::busy(&e))?;
            admitted.insert(name);
        }
    }
    views.still_holds(&subject, &ticket)?;
    tx.commit().await.map_err(|e| ApiError::busy(&e))?;
    Ok(rows.map(|group| {
        group
            .into_iter()
            .filter(|row| manifest_view(row).is_none_or(|name| admitted.contains(name)))
            .collect()
    }))
}

/// `GET /{slug}/api/ui-views/{name}/render`.
pub(crate) async fn render(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path((slug, name)): Path<(String, String)>,
) -> Response {
    let answer = render_view(&state, &head, slug, &name).await;
    no_store(
        answer.unwrap_or_else(|error| error.into_response()),
        "private, no-store",
    )
}

async fn render_view(state: &AuthzState, head: &RequestHead, slug: String, name: &str) -> Result<Response, ApiError> {
    let deadline = Instant::now() + BUDGET;
    let caller = state.auth.signed_in(head).await?;
    // Kn-dev spec p5/01 C11, p8/05 C11: the view admission proves the caller's own profile, so a
    // module acting for the caller renders no view; the refusal is every admission refusal's.
    if caller.principal.delegation.is_some() {
        return Err(not_found());
    }
    let views = state.views.as_ref().ok_or_else(|| broken("not wired"))?;
    let links = LinkBuilder::new(&slug);
    let mut body = views.render(&subject(&caller, slug), name, deadline).await?.body;
    body["data"]["links"] = json!({"self": links.path(&["ui-views", name, "render"])});
    Ok(document(StatusCode::OK, body))
}

/// `POST /{slug}/api/ui-view-validations`.
pub(crate) async fn validate(
    State(state): State<AuthzState>,
    head: RequestHead,
    Path(slug): Path<String>,
    body: axum::body::Bytes,
) -> Result<Response, ApiError> {
    let deadline = Instant::now() + BUDGET;
    let caller = state.auth.signed_in(&head).await?;
    // Kn-dev spec p5/01 C11, p8/05 C11: the author proof reads the caller's own profile, so a
    // module acting for the caller validates no view, whatever both sides hold.
    if caller.principal.delegation.is_some() {
        return Err(ApiError::forbidden("A module acting for the caller validates no view"));
    }
    let views = state.views.as_ref().ok_or_else(|| broken("not wired"))?;
    let request: Value = serde_json::from_slice(&body).map_err(|_| ApiError::invalid("The body is not JSON"))?;
    // A foreign type is `409 TYPE_CONFLICT`, as on every create (spec p2/40).
    resource_object_value(request.clone(), Target::Create(VIEW_VALIDATIONS))?;
    let attributes = &request["data"]["attributes"];
    let Some(definition) = attributes.get("definition") else {
        return Err(ApiError::at(
            StatusCode::BAD_REQUEST,
            "INVALID_REQUEST",
            "A definition is required",
            "/data/attributes/definition",
        ));
    };
    let published = attributes.get("published").and_then(Value::as_bool).unwrap_or(false);
    let area = area_of(attributes.get("area").and_then(Value::as_str).unwrap_or("app"));
    // Kn-dev spec p8/02 W3: the `ui-views` row's `formFactor`, `standard` when absent.
    let form_factor = match attributes.get("formFactor") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) if value == "standard" || value == "watch" => Some(value.as_str()),
        Some(_) => {
            return Err(ApiError::at(
                StatusCode::BAD_REQUEST,
                "INVALID_REQUEST",
                "formFactor is standard or watch",
                "/data/attributes/formFactor",
            ));
        }
    };
    let report = views
        .validate(
            &subject(&caller, slug),
            state.pipeline.registry(),
            definition,
            published,
            area,
            form_factor,
            deadline,
        )
        .await?;
    let diagnostics: Vec<Value> = report
        .diagnostics
        .iter()
        .map(|item| {
            json!({
                "severity": if item.severity == Severity::Error { "error" } else { "warning" },
                "code": item.code,
                "pointer": item.pointer,
                "message": item.message,
            })
        })
        .collect();
    let body = json!({"data": {
        "type": VIEW_VALIDATIONS,
        "id": Uuid::now_v7(),
        "attributes": {"valid": report.valid(), "diagnostics": diagnostics},
    }});
    Ok(no_store(document(StatusCode::CREATED, body), "no-store"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn definitions(default: u64, platform: Value) -> Value {
        Value::Array(
            LIMIT_KEYS
                .iter()
                .map(|key| {
                    json!({"key": key, "schema": {"maximum": 1000}, "default": default, "exposure": "admin",
                           "owner": "core", "allowedScopes": ["platform", "tenant"], "platform": platform})
                })
                .collect(),
        )
    }

    #[test]
    fn effective_is_the_lower_of_request_and_ceiling_and_no_key_widens() {
        let rows = ceilings(&definitions(500, json!(100))).unwrap();
        assert_eq!(rows["ui.views.max-nodes"], 100);
        let lowered = effective(&rows, &json!({"ui.views.max-nodes": 7})).unwrap();
        assert_eq!(lowered.limits.max_nodes, 7);
        let clamped = effective(&rows, &json!({"ui.views.max-nodes": 900})).unwrap();
        assert_eq!(
            clamped.limits.max_nodes, 100,
            "a later platform lowering clamps an old request"
        );
        assert!(effective(&rows, &json!({"ui.views.max-nodes": "7"})).is_err());
        assert!(effective(&rows, &json!({"ui.views.max-nodes": 0})).is_err());
    }

    /// Kn-dev specs p8/29 R3, p8/40 R25: the check's catalog also loads each target a record
    /// block's path follows, one hop at a time, and nothing for a name that is not a reference.
    #[test]
    fn path_targets_are_loaded() {
        let field = |name: &str, references: Option<&str>| CollectionField {
            name: name.to_owned(),
            references: references.map(str::to_owned),
            ..CollectionField::default()
        };
        let mut collections = BTreeMap::from([(
            "shifts".to_owned(),
            vec![field("person", Some("people")), field("notes", None)],
        )]);
        let definition = |kind: &str, props: Value| {
            json!({"nodes": [{"kind": "component", "type": "kn.record-detail",
                "props": {"collection": "shifts"},
                "slots": {"body": [{"kind": "component", "type": kind, "props": props}]}}]})
        };
        let missing = |definition: &Value, collections: &BTreeMap<String, Vec<CollectionField>>| {
            missing_targets(&record_paths(definition), collections)
                .into_iter()
                .collect::<Vec<_>>()
        };
        let person = definition("kn.related-record", json!({"field": "person"}));
        assert_eq!(missing(&person, &collections), ["people"]);
        for name in ["notes", "gone"] {
            let other = definition("kn.related-record", json!({"field": name}));
            assert!(missing(&other, &collections).is_empty(), "{name}");
        }

        let deep = [
            definition("kn.record-header", json!({"metaFields": ["person.team.name"]})),
            definition(
                "kn.record-header",
                json!({"metaFields": [{"path": "person.team.name"}]}),
            ),
            definition(
                "kn.record-header",
                json!({"metaFields": [{"label": "Team", "formula": "UPPER(person.team.name)"}]}),
            ),
            definition("kn.related-record", json!({"field": "person", "fields": ["team.name"]})),
        ];
        for definition in &deep {
            assert_eq!(missing(definition, &collections), ["people"], "{definition}");
        }
        collections.insert("people".to_owned(), vec![field("team", Some("teams"))]);
        for definition in &deep {
            assert_eq!(missing(definition, &collections), ["teams"], "{definition}");
        }
        collections.insert("teams".to_owned(), vec![field("name", None)]);
        for definition in &deep {
            assert!(missing(definition, &collections).is_empty(), "{definition}");
        }
        // A list's own collection is loaded only for its paths.
        let list = |columns: Value| {
            json!({"nodes": [{"kind": "component", "type": "kn.record-list",
                "props": {"collection": "visits", "columns": columns}}]})
        };
        assert_eq!(missing(&list(json!(["person.name"])), &collections), ["visits"]);
        assert!(missing(&list(json!(["name"])), &collections).is_empty());
    }

    #[test]
    fn a_definition_off_the_fixed_shape_breaks_the_proof() {
        let mut rows = definitions(500, Value::Null);
        assert!(ceilings(&rows).is_ok());
        rows[3]["exposure"] = json!("client");
        assert!(ceilings(&rows).is_err());
        let mut rows = definitions(500, json!(2000));
        assert!(ceilings(&rows).is_err(), "over its own schema maximum");
        rows.as_array_mut().unwrap().truncate(11);
        assert!(ceilings(&definitions(500, Value::Null)).is_ok());
        assert!(ceilings(&rows).is_err(), "a missing key cannot turn a bound off");
    }

    /// Kn-dev spec p9/05 R24, R17: below the root a visible view of area `setup` (any stored
    /// area but `app` or `portal`) is not admitted, to a render or a watch; `app` and `portal`
    /// views are, as at the root, which admits every visible view (R28).
    #[test]
    fn setup_views_are_the_roots() {
        let header = |area: &str| Header {
            id: Uuid::now_v7(),
            active: true,
            published: true,
            area: area.to_owned(),
            required_permission: None,
            version: 1,
            permission_held: true,
            offered: false,
            form_factor: "standard".to_owned(),
        };
        let tenant = TenantId::from_uuid(Uuid::now_v7()).unwrap();
        let subject = |at_root: bool| Subject {
            tenant,
            scope: TenantScope::new(tenant, kn_db::SchemaName::parse("t_test").unwrap()),
            slug: "acme".to_owned(),
            user: Uuid::now_v7(),
            assignment: Some(Uuid::now_v7()),
            at_root,
        };
        let none = BTreeSet::new();
        for area in ["setup", "other", ""] {
            assert!(
                !admitted_at(&subject(false), &header(area), "v", &none),
                "{area} below the root"
            );
            assert!(
                admitted_at(&subject(true), &header(area), "v", &none),
                "{area} at the root"
            );
        }
        for area in ["app", "portal"] {
            assert!(
                admitted_at(&subject(false), &header(area), "v", &none),
                "{area} below the root"
            );
            assert!(admitted_at(&subject(true), &header(area), "v", &none));
        }
    }

    /// Kn-dev spec p9/13 R2: below the root a `setup` view renders only as the target or the
    /// chrome of a `setup` route the manifest lists at the binding (`nodeAdmin` and a permission
    /// held), decided by the manifest's own functions; the setup bit is still required.
    #[test]
    fn setup_view_at_a_node_needs_an_offered_route() {
        let registry = collections_registry();
        let route = |name: &str, view: &str, permission: &str, node_admin: bool| {
            let row = json!({
                "name": name, "path": format!("/{name}"), "area": "setup", "chrome": "setup",
                "target": {"kind": "view", "ref": view}, "title": name,
                "permissions": [permission], "enabled": true, "sortOrder": 0, "nodeAdmin": node_admin,
            });
            row.as_object().unwrap().clone()
        };
        let routes = vec![
            route("core.org.nodes", "core.org.nodes", "MANAGE_ORG_TREE", true),
            route("core.users", "core.users", "MANAGE_USERS", false),
        ];
        let setup_views: Vec<String> = ["core.org.nodes", "core.users", "core.chrome.setup"]
            .map(str::to_owned)
            .to_vec();
        let offered = |held: &'static [&'static str]| {
            offered_views(&registry, routes.clone(), &[], &setup_views, "INTERNAL", |p| {
                held.contains(&p)
            })
        };
        let node_admin = offered(&["MANAGE_ORG_TREE", "MANAGE_USERS"]);
        assert_eq!(
            node_admin,
            ["core.chrome.setup", "core.org.nodes"].map(str::to_owned).into(),
            "the node-admin route's target and its chrome; never a route without nodeAdmin"
        );
        assert!(
            offered(&[]).is_empty(),
            "a route without its permissions admits nothing"
        );
        assert!(offered(&["MANAGE_USERS"]).is_empty());
        assert!(
            offered_views(&registry, routes.clone(), &[], &setup_views, "PORTAL", |_| true).is_empty(),
            "a type the setup area is closed to gets no route"
        );

        let header = Header {
            id: Uuid::now_v7(),
            active: true,
            published: true,
            area: "setup".to_owned(),
            required_permission: None,
            version: 1,
            permission_held: true,
            offered: false,
            form_factor: "standard".to_owned(),
        };
        let tenant = TenantId::from_uuid(Uuid::now_v7()).unwrap();
        let node = Subject {
            tenant,
            scope: TenantScope::new(tenant, kn_db::SchemaName::parse("t_test").unwrap()),
            slug: "acme".to_owned(),
            user: Uuid::now_v7(),
            assignment: Some(Uuid::now_v7()),
            at_root: false,
        };
        assert!(admitted_at(&node, &header, "core.org.nodes", &node_admin));
        assert!(admitted_at(&node, &header, "core.chrome.setup", &node_admin));
        assert!(!admitted_at(&node, &header, "core.users", &node_admin));
        assert!(!admitted_at(&node, &header, "core.org.nodes", &BTreeSet::new()));

        // The setup bit is still required: without it the view is not visible at all.
        let proof = |setup_access: bool| Proof {
            tenant_status: "ACTIVE".to_owned(),
            revision: 1,
            user_status: Some("ACTIVE".to_owned()),
            user_type: Some("INTERNAL".to_owned()),
            profile: None,
            incarnation: Uuid::now_v7(),
            catalog: 1,
            limit: 1,
            api_access: true,
            extra_held: false,
            view_setup: true,
            setup_access,
            requests: json!({}),
            header: Some(header.clone()),
        };
        assert!(proof(true).visible(false).is_some());
        assert!(proof(false).visible(false).is_none(), "the setup bit is still required");
    }

    fn collections_registry() -> core_model::SystemCollectionRegistry {
        let files: Vec<(&str, &str)> = core_model::package::CORE_FILES
            .iter()
            .filter(|(path, _)| !path.starts_with("platform/"))
            .copied()
            .collect();
        let package = core_model::Package::parse(
            &files,
            &core_model::kernel::collections(),
            core_model::package::CORE_VERSION,
        )
        .unwrap();
        core_model::SystemCollectionRegistry::build(
            package,
            Vec::new(),
            &[],
            core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
        )
        .unwrap()
    }

    #[test]
    fn any_stored_area_but_app_reads_as_setup() {
        assert_eq!(area_of("app"), Area::App);
        assert_eq!(area_of("portal"), Area::Portal);
        for stored in ["setup", "APP", "PORTAL", "", "other"] {
            assert_eq!(area_of(stored), Area::Setup);
        }
    }

    /// Kn-dev spec p5/10 C16: a `PORTAL` caller renders `portal` views only; an `INTERNAL` caller
    /// previews them only with `VIEW_SETUP`.
    #[test]
    fn a_portal_caller_renders_only_portal_views() {
        for area in [Area::App, Area::Setup, Area::Portal] {
            assert_eq!(
                opened(area, Some("PORTAL"), true, true),
                area == Area::Portal,
                "{area:?}"
            );
            assert_eq!(
                opened(area, Some("INTERNAL"), false, false),
                area == Area::App,
                "{area:?}"
            );
        }
        assert!(opened(Area::Portal, Some("INTERNAL"), true, false));
        assert!(
            !opened(Area::Portal, Some("INTERNAL"), false, true),
            "setup access is not VIEW_SETUP"
        );
        assert!(opened(Area::Setup, Some("INTERNAL"), false, true));
        assert!(!opened(Area::Portal, Some("SERVICE"), true, true));
        assert!(!opened(Area::Portal, None, true, true));
    }

    /// Kn-dev spec p6/06 C15: `module` offers the direct actions read for the definition, and
    /// to a caller who may not learn them, every well-formed key (no oracle); `service` nothing.
    #[test]
    fn the_module_adapter_offers_the_direct_actions_read() {
        let read: BTreeSet<String> = ["acc-assist.summarize".to_owned()].into();
        assert!(offered(Some(&read), "module", "acc-assist.summarize"));
        for operation in [
            "acc-assist.sync",
            "acc-other.summarize",
            "acc-assist",
            ".summarize",
            "acc-assist.",
        ] {
            assert!(!offered(Some(&read), "module", operation), "{operation}");
        }
        assert!(offered(None, "module", "acc-ghost.anything"));
        assert!(!offered(None, "module", "nodot"));
        assert!(offered(Some(&BTreeSet::new()), "flow", "flow.launch"));
        assert!(!offered(Some(&BTreeSet::new()), "flow", "flow.other"));
        assert!(!offered(None, "service", "acc-assist.summarize"));
        assert!(!offered(None, "flow", "acc-assist.summarize"));
    }

    /// Kn-dev spec p8/13 R21: a `required` field with a condition is required whenever it applies,
    /// so a published form must still place it; a defaulted one need not.
    #[test]
    fn required_conditional_field_must_be_placed() {
        let schema = json!({"fields": [
            {"name": "ssn", "required": true, "applicableWhen": "country = \"US\""},
            {"name": "state", "required": true, "applicableWhen": "country = \"US\"", "default": "CA"},
        ]});
        let fields = collection_fields(&schema);
        assert!(fields[0].must_supply);
        assert!(!fields[1].must_supply);
    }

    /// Kn-dev spec p8/16 R20: the server fills a derived field the user cannot edit, so a
    /// published form need not place it even when it is required; an editable one it must. A
    /// caller served only `{editable}` (R18) learns the same.
    #[test]
    fn non_editable_derived_field_need_not_be_placed() {
        let schema = json!({"fields": [
            {"name": "netTotal", "required": true, "derive": {"expression": "listPrice * quantity"}},
            {"name": "hidden", "required": true, "derive": {"editable": false}},
            {"name": "listPrice", "required": true, "derive": {"expression": "1", "editable": true}},
        ]});
        let fields = collection_fields(&schema);
        assert!(!fields[0].must_supply);
        assert!(!fields[1].must_supply);
        assert!(fields[2].must_supply);
        assert_eq!(
            fixed_fields(&schema),
            BTreeSet::from(["netTotal".to_owned(), "hidden".to_owned()])
        );
    }

    /// Kn-dev spec p8/15 R1: a field's storage facts from the served definition. A decimal is
    /// numeric, ordered and stored; a rollup is read-only in the JSON Schema; a formula is none
    /// of them; text admits `gt` without being numeric.
    #[test]
    fn grid_facts_come_from_the_served_definition() {
        let gt = json!([{"name": "eq"}, {"name": "gt"}]);
        let schema = json!({
            "fields": [
                {"name": "hours", "operators": gt},
                {"name": "rolled", "operators": gt},
                {"name": "total", "computed": true, "readOnly": true},
                {"name": "title", "operators": gt},
            ],
            "schema": {"properties": {
                "hours": {"type": ["number", "null"]},
                "rolled": {"type": "number", "readOnly": true},
                "total": {"anyOf": [{"type": "number"}, {"type": "null"}], "readOnly": true},
                "title": {"type": "string"},
            }},
        });
        let facts: Vec<(bool, bool, bool, bool)> = collection_fields(&schema)
            .iter()
            .map(|field| (field.numeric, field.ordered, field.stored, field.formula))
            .collect();
        assert_eq!(
            facts,
            [
                (true, true, true, false),
                (true, true, false, false),
                (false, false, false, true),
                (false, true, true, false),
            ]
        );
    }
}
