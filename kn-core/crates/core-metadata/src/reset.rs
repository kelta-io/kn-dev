//! The reset engine (spec p2/41 → Recovery, R21, R26, R27, D7; spec p2/31 R23, R33): a package
//! row back to the embedded content of this binary. One engine serves the API
//! (`POST /api/admin/config/item-resets` and the cross-tenant route), `kn ui reset` and p2/31's
//! `reset` step, whose provenance write is [`provenance::record_reset`].
//!
//! - Every write goes through [`Pipeline`] with the caller's [`Request`], so every stage the actor
//!   is subject to runs, validators included, and each row gets its version and `ConfigChanged`.
//! - The per-tenant fence of annex p2/29 §3 (export, UI input, metadata) comes first, before any
//!   row lock ([`fence`]); the caller commits the returned events through the outbox.
//! - A tenant-edited package row returns to the embedded content and its provenance is clean
//!   again; a deleted one is re-created and recorded `CREATED` (D7); an unedited one is
//!   unchanged. An `ADOPTED`, `bundle:<name>` or tenant row is [`ResetError::NotAvailable`].
//! - Scope `admin-ui` resets every modified or deleted `core` and module row of the admin set in
//!   one transaction; a collision with an enabled tenant row refuses the whole reset, or, with
//!   `disable_colliding`, disables that tenant row (and every enabled tenant redirect naming it)
//!   and resets a package row outside the set that names it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use core_model::ui_routes::pattern_of;
use core_model::{Collection, SystemCollectionRegistry};
use kn_outbox::PendingReceipt;
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::config::{self, ConfigTypes, Ownership, PlatformRows, Snapshot};
use crate::error::{FieldError, WriteError};
use crate::graph::{Edge, Graph, NodeId};
use crate::packaged::{self, Packaged};
use crate::pipeline::{Pipeline, Precondition, Request};
use crate::protection::Protected;
use crate::provenance::{self, content_hash, package_provenance};
use crate::store::{Record, Tx, on_conn};

/// `409 RESET_NOT_AVAILABLE`: this binary holds no packaged content the row's package owns.
pub const RESET_NOT_AVAILABLE: &str = "RESET_NOT_AVAILABLE";
/// The field code of a reference the packaged content needs and the tenant no longer has.
pub const REFERENCE: &str = "reference";
/// The field code of a packaged route whose URLs an enabled tenant route already takes.
pub const ROUTE_COLLISION: &str = "routePathCollision";
/// The field code of a packaged menu whose region an enabled tenant menu already takes.
pub const MENU_COLLISION: &str = "menuRegionTaken";

/// The seven `ui-*` types: the admin set's types, and all a cross-tenant reset may touch.
pub const UI_TYPES: [&str; 7] = [
    "ui-routes",
    "ui-setup-categories",
    "ui-menus",
    "ui-slot-assignments",
    "ui-views",
    "ui-messages",
    "ui-themes",
];

const UI_ROUTES: &str = "ui-routes";
const UI_MENUS: &str = "ui-menus";

/// What to reset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// One row, by config type and natural key.
    One {
        /// The config type.
        config_type: String,
        /// The natural key.
        key: String,
    },
    /// Every modified or deleted package row of the admin set.
    AdminUi {
        /// Disable a colliding tenant row instead of refusing.
        disable_colliding: bool,
    },
}

/// What happened to one row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ResetAction {
    /// Back to the packaged content.
    Updated,
    /// Re-created from the packaged content.
    Created,
    /// Already the packaged content.
    Unchanged,
    /// A colliding tenant row, now `enabled: false`.
    Disabled,
}

impl ResetAction {
    /// The answer's and the report's value.
    pub fn as_str(self) -> &'static str {
        match self {
            ResetAction::Updated => "updated",
            ResetAction::Created => "created",
            ResetAction::Unchanged => "unchanged",
            ResetAction::Disabled => "disabled",
        }
    }
}

/// One reported row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetItem {
    /// The config type.
    pub config_type: String,
    /// The natural key.
    pub key: String,
    /// What happened.
    pub action: ResetAction,
}

/// The result of a reset.
#[derive(Debug, Default)]
pub struct Outcome {
    /// Every row the reset looked at, ordered by (config type, key).
    pub items: Vec<ResetItem>,
    /// The events to commit with the transaction.
    pub pending: Vec<PendingReceipt>,
}

impl Outcome {
    /// Whether any row changed.
    pub fn changed(&self) -> bool {
        self.items.iter().any(|i| i.action != ResetAction::Unchanged)
    }
}

/// Why a reset refused. Nothing is written in any case: the caller rolls back.
#[derive(Debug, thiserror::Error)]
pub enum ResetError {
    /// `409 RESET_NOT_AVAILABLE`.
    #[error("{config_type} {key}: this binary holds no packaged content for it")]
    NotAvailable {
        /// The config type.
        config_type: String,
        /// The natural key.
        key: String,
    },
    /// `404`: no such row, and no package row of that key.
    #[error("{config_type} {key}: not found")]
    NotFound {
        /// The config type.
        config_type: String,
        /// The natural key.
        key: String,
    },
    /// `422` with pointers: the packaged content cannot be written here (a missing reference, a
    /// collision, a validator); `row` names the row that failed.
    #[error("{} {}: {}", row.kind, row.key, errors.iter().map(FieldError::code).collect::<Vec<_>>().join(", "))]
    Invalid {
        /// The row.
        row: NodeId,
        /// The errors, by field.
        errors: Vec<FieldError>,
    },
    /// Any other refusal of a stage, or a database error.
    #[error(transparent)]
    Write(WriteError),
}

impl From<WriteError> for ResetError {
    fn from(error: WriteError) -> Self {
        ResetError::Write(error)
    }
}

impl From<kn_db::DbError> for ResetError {
    fn from(error: kn_db::DbError) -> Self {
        ResetError::Write(error.into())
    }
}

/// Whether `content` of `kind` belongs to the admin set (spec p2/41 → Reset).
pub fn in_admin_set(kind: &str, content: &serde_json::Map<String, Value>) -> bool {
    let text = |field: &str| content.get(field).and_then(Value::as_str);
    match kind {
        "ui-routes" => text("area") == Some("setup"),
        "ui-views" | "ui-slot-assignments" | "ui-messages" => text("area") != Some("app"),
        "ui-menus" => {
            content.get("ownerId").is_none_or(Value::is_null) && matches!(text("region"), Some("setup" | "user"))
        }
        "ui-setup-categories" | "ui-themes" => true,
        _ => false,
    }
}

/// The per-tenant fence (annex p2/29 §3; R27): export, UI input, then metadata, before any row
/// lock. A guard the transaction already holds is not taken again.
///
/// # Errors
/// A lock timeout or a platform transaction with no tenant.
pub async fn fence(tx: &mut Tx<'_, '_>) -> Result<(), WriteError> {
    match tx {
        Tx::Tenant(t) => {
            if !t.has_export_write_guard() {
                t.export_write_guard(kn_db::ExportGuardMode::RowExclusive).await?;
            }
            if !t.has_ui_input_guard() {
                t.ui_input_shared().await?;
            }
            if !t.has_security_metadata_guard() {
                let tenant = t.tenant();
                t.security_metadata_exclusive(tenant).await?;
            }
        }
        Tx::PlatformFor(t, tenant) => {
            // The owner declared its export footprint at its start ([`begin_platform`]).
            if !t.has_ui_input_guard() {
                t.ui_input_shared().await?;
            }
            if !t.has_security_metadata_guard(*tenant) {
                t.security_metadata_exclusive(*tenant).await?;
            }
        }
        Tx::Platform(_) => return Err(WriteError::Internal("a reset runs for one tenant".into())),
    }
    Ok(())
}

/// The label of a platform reset's transaction (`kn ui reset`, the cross-tenant route).
pub const RESET_TX: &str = "ui-reset";

/// A platform transaction for resets in `tenant`, with its export footprint declared first, as
/// a package install's (the view validator reads the platform ceilings on it).
///
/// # Errors
/// A database error, or no such tenant.
pub async fn begin_platform(db: &kn_db::Db, tenant: kn_db::TenantId) -> Result<kn_db::PlatformTx<'_>, WriteError> {
    let mut tx = db.begin_platform(RESET_TX).await?;
    let schema: Option<String> = sqlx::query_scalar("SELECT data_schema FROM tenant WHERE id = $1")
        .bind(tenant.as_uuid())
        .fetch_optional(tx.conn())
        .await?;
    let schema = schema.ok_or(WriteError::NotFound)?;
    let schema = kn_db::SchemaName::parse(&schema).map_err(|e| WriteError::Internal(e.to_string()))?;
    let target = kn_db::ExportWriteTarget::existing(
        kn_db::TenantScope::new(tenant, schema),
        kn_db::ExportGuardMode::RowExclusive,
    );
    tx.export_write_guards(None, &[target]).await?;
    Ok(tx)
}

/// `kn ui reset`'s request: `Actor::Platform("ui-reset")`, `changeSource` `SYSTEM` (R22).
pub fn platform_request<'a>() -> Request<'a> {
    Request::platform(crate::actor::PlatformWriter::UI_RESET, None, None)
}

/// The tenant `slug` names, for `kn ui reset` (one labelled platform read).
///
/// # Errors
/// A database error.
pub async fn tenant_by_slug(db: &kn_db::Db, slug: &str) -> Result<Option<kn_db::TenantId>, WriteError> {
    let mut tx = db.begin_platform(RESET_TX).await?;
    let id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM tenant WHERE slug = $1")
        .bind(slug)
        .fetch_optional(tx.conn())
        .await?;
    tx.commit().await?;
    id.map(kn_db::TenantId::from_uuid)
        .transpose()
        .map_err(|e| WriteError::Internal(e.to_string()))
}

/// One provenance row of the tenant.
#[derive(Clone, Debug)]
struct Recorded {
    package: String,
    kind: String,
    key: String,
    resource: Uuid,
    ownership: Option<Ownership>,
}

async fn recorded(tx: &mut Tx<'_, '_>, kinds: &[String]) -> Result<Vec<Recorded>, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("a reset runs for one tenant".into()))?;
    let query = sqlx::query_as::<_, (String, String, String, Uuid, String)>(
        "SELECT package_key, resource_type, natural_key, resource_id, ownership FROM package_resource_live \
         WHERE tenant_id = $1 AND resource_type = ANY($2) ORDER BY resource_type, natural_key, package_key",
    )
    .bind(tenant.as_uuid())
    .bind(kinds);
    let rows = on_conn!(tx, |conn| query.fetch_all(conn).await)?;
    Ok(rows
        .into_iter()
        .map(|(package, kind, key, resource, ownership)| Recorded {
            package,
            kind,
            key,
            resource,
            ownership: Ownership::parse(&ownership),
        })
        .collect())
}

/// A package row of this binary the tenant deleted (`KEEP_DELETED`): reset re-creates it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deleted {
    /// The row's type and natural key.
    pub node: NodeId,
    /// Its package provenance (`core`, `module:<id>`).
    pub provenance: String,
    /// Its packaged item form: what a reset re-creates.
    pub content: serde_json::Map<String, Value>,
}

/// The package rows of `kind` the tenant deleted that this binary can re-create, by key: recorded
/// `CREATED`, absent from `snapshot` (by id and by key), with embedded content (spec p2/41 →
/// Recovery: the recovery screen offers Reset for them).
///
/// # Errors
/// A database error, or a transaction with no tenant.
pub async fn deleted_rows(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    snapshot: &Snapshot,
    kind: &str,
) -> Result<Vec<Deleted>, WriteError> {
    let present: BTreeSet<Uuid> = snapshot.items.values().map(|i| i.id).collect();
    let mut found: BTreeMap<NodeId, Deleted> = BTreeMap::new();
    for row in recorded(tx, &[kind.to_owned()]).await? {
        let node = NodeId::new(&row.kind, &row.key);
        if present.contains(&row.resource) || snapshot.items.contains_key(&node) || found.contains_key(&node) {
            continue;
        }
        let provenance = package_provenance(&row.package);
        if let Ok(packaged) = packaged_of(registry, &provenance, row.ownership, &node) {
            found.insert(
                node.clone(),
                Deleted {
                    node,
                    provenance,
                    content: packaged.form,
                },
            );
        }
    }
    Ok(found.into_values().collect())
}

/// One planned write.
#[derive(Debug)]
enum Step {
    Update { node: NodeId, id: Uuid, packaged: Packaged },
    Create { node: NodeId, packaged: Packaged },
    Unchanged { node: NodeId },
    Disable { node: NodeId, id: Uuid },
}

/// Everything a reset reads, in the reset's transaction.
pub struct Inputs<'a> {
    /// The config types.
    pub types: &'a ConfigTypes,
    /// The platform rows (for the snapshot's walk).
    pub platform: &'a dyn PlatformRows,
    /// The types this caller may reset; any other is [`ResetError::NotFound`].
    pub allowed: &'a (dyn Fn(&str) -> bool + Send + Sync),
}

/// Runs a reset of `scope` in `tx` through `pipeline` as `request`'s actor. `precondition` is a
/// one-row reset's `If-Match`, checked on the locked row. Returns what happened and the events
/// to commit; on any error the caller rolls back.
///
/// # Errors
/// See [`ResetError`].
pub async fn reset(
    pipeline: &Pipeline,
    tx: &mut Tx<'_, '_>,
    request: &Request<'_>,
    inputs: &Inputs<'_>,
    scope: &Scope,
    precondition: Precondition<'_>,
) -> Result<Outcome, ResetError> {
    fence(tx).await?;
    let registry = pipeline.registry();
    let snapshot = config::load(tx, inputs.types, pipeline.hooks(), inputs.platform).await?;
    let ui_types: Vec<String> = UI_TYPES
        .iter()
        .filter(|t| registry.get(t).is_some())
        .map(|t| (*t).to_owned())
        .collect();
    let steps = match scope {
        Scope::One { config_type, key } => {
            if !(inputs.allowed)(config_type) || inputs.types.get(config_type).is_none() {
                return Err(ResetError::NotFound {
                    config_type: config_type.clone(),
                    key: key.clone(),
                });
            }
            let provenance = recorded(tx, std::slice::from_ref(config_type)).await?;
            vec![one(registry, &snapshot, &provenance, config_type, key)?]
        }
        Scope::AdminUi { disable_colliding } => {
            let kinds: Vec<String> = ui_types.iter().filter(|t| (inputs.allowed)(t)).cloned().collect();
            let provenance = recorded(tx, &kinds).await?;
            admin_ui(registry, &snapshot, &provenance, &kinds, *disable_colliding)?
        }
    };
    let (steps, judged) = in_order(inputs.types, inputs.platform, &snapshot, steps)?;
    let pipeline = &pipeline.with_judged_cycles(Arc::new(judged));
    let mut ids = ids_of(&snapshot);
    let mut outcome = Outcome::default();
    for step in steps {
        match step {
            Step::Unchanged { node } => outcome.items.push(item(&node, ResetAction::Unchanged)),
            Step::Disable { node, id } => {
                let collection = collection_of(registry, &node.kind)?;
                let mut body = Record::new();
                body.insert("enabled".into(), Value::Bool(false));
                let written = pipeline
                    .update(tx, request, collection, id, body)
                    .await
                    .map_err(|e| invalid(&node, e))?;
                outcome.pending.extend(written.pending);
                outcome.items.push(item(&node, ResetAction::Disabled));
            }
            Step::Update { node, id, packaged } => {
                let collection = collection_of(registry, &node.kind)?;
                let body = body_of(collection, &packaged, &node, &ids)?;
                let written = pipeline
                    .update_if(tx, request, collection, id, body, Protected::default(), precondition)
                    .await
                    .map_err(|e| invalid(&node, e))?;
                let hash = content_hash(collection, &written.record);
                provenance::record_reset(tx, &packaged.package, &node.kind, id, &packaged.version, &hash).await?;
                outcome.pending.extend(written.pending);
                outcome.items.push(item(&node, ResetAction::Updated));
            }
            Step::Create { node, packaged } => {
                let collection = collection_of(registry, &node.kind)?;
                let mut body = body_of(collection, &packaged, &node, &ids)?;
                body.retain(|_, v| !v.is_null());
                let written = pipeline
                    .create(tx, request, collection, body)
                    .await
                    .map_err(|e| invalid(&node, e))?;
                let id = written
                    .record
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .ok_or_else(|| WriteError::Internal("a created row has no id".into()))?;
                let hash = content_hash(collection, &written.record);
                provenance::record_recreated(
                    tx,
                    &packaged.package,
                    &node.kind,
                    &node.key,
                    id,
                    &packaged.version,
                    &hash,
                )
                .await?;
                // A later row of the batch may name this one by id.
                ids.insert((node.kind.clone(), node.key.clone()), id);
                outcome.pending.extend(written.pending);
                outcome.items.push(item(&node, ResetAction::Created));
            }
        }
    }
    // Kn-dev spec p5/02 C3, p5/06: the lockout guard, once, when the reset wrote a type it reads.
    let written: Vec<String> = outcome
        .items
        .iter()
        .filter(|i| i.action != ResetAction::Unchanged)
        .map(|i| i.config_type.clone())
        .collect();
    crate::auth_methods::guard(tx, written.iter().map(String::as_str)).await?;
    outcome
        .items
        .sort_by(|a, b| (&a.config_type, &a.key).cmp(&(&b.config_type, &b.key)));
    Ok(outcome)
}

/// The batch's G5 and its order (spec p2/41 R21). The graph the steps leave is the snapshot's
/// with each written item's references as its packaged content holds them, a re-created item a
/// node again. It must close no cycle of required references through a written item (guard G5,
/// judged here once instead of per write, which reads the whole tenant each time), and the
/// writes run dependencies first, so a re-created route follows the view it targets and a menu
/// the routes it names. Returns the steps in that order (the disables first, as planned) and the
/// items whose G5 it judged.
fn in_order(
    types: &ConfigTypes,
    platform: &dyn PlatformRows,
    snapshot: &Snapshot,
    mut steps: Vec<Step>,
) -> Result<(Vec<Step>, BTreeSet<NodeId>), ResetError> {
    let (position, written) = {
        let mut written = BTreeSet::new();
        let mut packaged: BTreeMap<&NodeId, &Packaged> = BTreeMap::new();
        for step in &steps {
            match step {
                Step::Update { node, packaged: p, .. } | Step::Create { node, packaged: p } => {
                    written.insert(node.clone());
                    packaged.insert(node, p);
                }
                Step::Disable { node, .. } => {
                    written.insert(node.clone());
                }
                Step::Unchanged { .. } => {}
            }
        }
        let item = |kind: &str, value: &str, by_id: bool| -> Option<Value> {
            let key = match by_id {
                true => snapshot.key_of(kind, value).unwrap_or(value),
                false => value,
            };
            let node = NodeId::new(kind, key);
            match packaged.get(&node) {
                Some(p) => Some(Value::Object(p.form.clone())),
                None => snapshot.items.get(&node).map(|i| Value::Object(i.content.clone())),
            }
        };
        let source = config::source(platform, &item);
        let mut edges: Vec<Edge> = snapshot
            .graph
            .edges()
            .iter()
            .filter(|e| !packaged.contains_key(&e.from))
            .cloned()
            .collect();
        for (node, p) in &packaged {
            let found = config::walk(types, &node.kind, &p.form, &source);
            edges.extend(config::item_edges(types, node, &found, &p.form));
        }
        let nodes = snapshot
            .graph
            .nodes()
            .cloned()
            .chain(packaged.keys().map(|n| (*n).clone()));
        let graph = Graph::new(nodes, edges, &|to| platform.row(&to.kind, &to.key).is_some())
            .with_type_order(types.apply_after());
        if let Some((row, error)) = crate::guards::references::required_cycle(&graph, &written) {
            return Err(ResetError::Invalid {
                row,
                errors: vec![error],
            });
        }
        let position: HashMap<NodeId, usize> = graph.order().into_iter().enumerate().map(|(i, n)| (n, i)).collect();
        (position, written)
    };
    steps.sort_by_key(|step| match step {
        Step::Disable { .. } => (0, 0),
        Step::Unchanged { .. } => (1, 0),
        Step::Update { node, .. } | Step::Create { node, .. } => (2, position.get(node).copied().unwrap_or(usize::MAX)),
    });
    Ok((steps, written))
}

fn item(node: &NodeId, action: ResetAction) -> ResetItem {
    ResetItem {
        config_type: node.kind.clone(),
        key: node.key.clone(),
        action,
    }
}

fn collection_of<'r>(registry: &'r SystemCollectionRegistry, kind: &str) -> Result<&'r Collection, WriteError> {
    registry
        .get(kind)
        .ok_or_else(|| WriteError::Internal(format!("no collection {kind}")))
}

/// A stage's field errors become the reset's `422` at that row; anything else stays itself.
fn invalid(node: &NodeId, error: WriteError) -> ResetError {
    match error {
        WriteError::Validation(errors) | WriteError::View { errors, .. } | WriteError::Rule(errors) => {
            ResetError::Invalid {
                row: node.clone(),
                errors,
            }
        }
        other => ResetError::Write(other),
    }
}

/// `(type, key)` → id of every item: a packaged record names references by key.
fn ids_of(snapshot: &Snapshot) -> HashMap<(String, String), Uuid> {
    snapshot
        .items
        .values()
        .map(|i| ((i.node.kind.clone(), i.node.key.clone()), i.id))
        .collect()
}

/// The write body: every item-form field of the packaged content, references resolved here, a
/// null clearing what the tenant added.
fn body_of(
    collection: &Collection,
    packaged: &Packaged,
    node: &NodeId,
    ids: &HashMap<(String, String), Uuid>,
) -> Result<Record, ResetError> {
    let stored = packaged
        .stored(collection, &|target, key| {
            ids.get(&(target.to_owned(), key.to_owned())).copied()
        })
        .map_err(|field| ResetError::Invalid {
            row: node.clone(),
            errors: vec![FieldError::new(
                &field,
                REFERENCE,
                format!("The packaged {field} names a row this tenant no longer has"),
            )],
        })?;
    // Packaged rows are shared rows: the owner is the server's, and no request names it (P1).
    Ok(stored
        .into_iter()
        .filter(|(name, _)| !collection.spec.row_owner_fields().any(|f| f == name))
        .filter(|(name, _)| collection.field(name).is_some_and(config::in_item_form))
        .collect())
}

/// The packaged content a reset of `node` takes, or why there is none.
fn packaged_of(
    registry: &SystemCollectionRegistry,
    provenance: &str,
    ownership: Option<Ownership>,
    node: &NodeId,
) -> Result<Packaged, ResetError> {
    let not_available = || ResetError::NotAvailable {
        config_type: node.kind.clone(),
        key: node.key.clone(),
    };
    let owned = provenance == provenance::CORE_PACKAGE || provenance.starts_with("module:");
    if !owned || ownership != Some(Ownership::Created) {
        return Err(not_available());
    }
    packaged::embedded(registry, provenance, node).ok_or_else(not_available)
}

/// A one-row reset's step.
fn one(
    registry: &SystemCollectionRegistry,
    snapshot: &Snapshot,
    provenance: &[Recorded],
    kind: &str,
    key: &str,
) -> Result<Step, ResetError> {
    let node = NodeId::new(kind, key);
    if let Some(item) = snapshot.items.get(&node) {
        let packaged = packaged_of(registry, &item.provenance, item.ownership, &node)?;
        return Ok(if item.modified {
            Step::Update {
                node,
                id: item.id,
                packaged,
            }
        } else {
            Step::Unchanged { node }
        });
    }
    let Some(row) = provenance.iter().find(|r| r.kind == kind && r.key == key) else {
        return Err(ResetError::NotFound {
            config_type: kind.to_owned(),
            key: key.to_owned(),
        });
    };
    let packaged = packaged_of(registry, &package_provenance(&row.package), row.ownership, &node)?;
    Ok(Step::Create { node, packaged })
}

/// Scope `admin-ui`'s steps: the package rows of the set to write, and with `disable_colliding`
/// the tenant rows to disable first.
fn admin_ui(
    registry: &SystemCollectionRegistry,
    snapshot: &Snapshot,
    provenance: &[Recorded],
    kinds: &[String],
    disable_colliding: bool,
) -> Result<Vec<Step>, ResetError> {
    let present: BTreeSet<Uuid> = snapshot.items.values().map(|i| i.id).collect();
    let mut wanted: BTreeMap<NodeId, Step> = BTreeMap::new();
    for row in provenance.iter().filter(|r| kinds.contains(&r.kind)) {
        let node = NodeId::new(&row.kind, &row.key);
        if wanted.contains_key(&node) {
            continue;
        }
        let provenance = package_provenance(&row.package);
        let Ok(packaged) = packaged_of(registry, &provenance, row.ownership, &node) else {
            continue;
        };
        if !in_admin_set(&row.kind, &packaged.form) {
            continue;
        }
        let step = match snapshot.items.get(&node) {
            Some(item) if item.id == row.resource && item.modified => Step::Update {
                node: node.clone(),
                id: item.id,
                packaged,
            },
            Some(item) if item.id == row.resource => Step::Unchanged { node: node.clone() },
            Some(_) => continue,
            None if !present.contains(&row.resource) => Step::Create {
                node: node.clone(),
                packaged,
            },
            None => continue,
        };
        wanted.insert(node, step);
    }
    let mut disable: BTreeMap<NodeId, Uuid> = BTreeMap::new();
    for step in wanted.values() {
        let (Step::Update { node, packaged, .. } | Step::Create { node, packaged }) = step else {
            continue;
        };
        for colliding in collisions(snapshot, node, &packaged.form) {
            if !disable_colliding {
                let (field, code) = if node.kind == UI_MENUS {
                    ("region", MENU_COLLISION)
                } else {
                    ("path", ROUTE_COLLISION)
                };
                return Err(ResetError::Invalid {
                    row: node.clone(),
                    errors: vec![
                        FieldError::new(
                            field,
                            code,
                            format!("The tenant row {} {} takes it", colliding.kind, colliding.key),
                        )
                        .with_meta(serde_json::Map::from_iter([
                            ("configType".to_owned(), json!(colliding.kind)),
                            ("key".to_owned(), json!(colliding.key)),
                        ])),
                    ],
                });
            }
            if let Some(item) = snapshot.items.get(&colliding) {
                disable.insert(colliding, item.id);
            }
        }
    }
    // Transitively: every enabled tenant redirect naming a disabled route, and a package route
    // outside the set naming one (it is reset too, so nothing still names a disabled route).
    let mut extra: BTreeMap<NodeId, Step> = BTreeMap::new();
    let mut frontier: Vec<String> = disable
        .keys()
        .filter(|n| n.kind == UI_ROUTES)
        .map(|n| n.key.clone())
        .collect();
    while let Some(name) = frontier.pop() {
        for item in snapshot.of_type(UI_ROUTES) {
            let target = item.content.get("target");
            let names = target.and_then(|t| t.get("ref")).and_then(Value::as_str) == Some(name.as_str());
            if !names || !enabled(&item.content) {
                continue;
            }
            if item.provenance == config::TENANT {
                if disable.insert(item.node.clone(), item.id).is_none() {
                    frontier.push(item.node.key.clone());
                }
            } else if !wanted.contains_key(&item.node)
                && !extra.contains_key(&item.node)
                && let Ok(packaged) = packaged_of(registry, &item.provenance, item.ownership, &item.node)
            {
                extra.insert(
                    item.node.clone(),
                    Step::Update {
                        node: item.node.clone(),
                        id: item.id,
                        packaged,
                    },
                );
            }
        }
    }
    let mut steps: Vec<Step> = disable
        .into_iter()
        .map(|(node, id)| Step::Disable { node, id })
        .collect();
    steps.extend(extra.into_values());
    steps.extend(wanted.into_values());
    Ok(steps)
}

fn enabled(content: &serde_json::Map<String, Value>) -> bool {
    content.get("enabled").and_then(Value::as_bool).unwrap_or(true)
}

/// The enabled tenant rows the packaged `form` of `node` would collide with: a route matching
/// the same URLs (spec p2/33 R23), or a shared menu of the same closed region (p2/22).
fn collisions(snapshot: &Snapshot, node: &NodeId, form: &serde_json::Map<String, Value>) -> Vec<NodeId> {
    if !enabled(form) {
        return Vec::new();
    }
    let text = |content: &serde_json::Map<String, Value>, field: &str| {
        content.get(field).and_then(Value::as_str).map(str::to_owned)
    };
    let tenant_rows = snapshot
        .of_type(&node.kind)
        .filter(|i| i.provenance == config::TENANT && i.node != *node && enabled(&i.content));
    match node.kind.as_str() {
        UI_ROUTES => {
            let Some(pattern) = text(form, "path").map(|p| pattern_of(&p)) else {
                return Vec::new();
            };
            tenant_rows
                .filter(|i| text(&i.content, "path").map(|p| pattern_of(&p)).as_deref() == Some(pattern.as_str()))
                .map(|i| i.node.clone())
                .collect()
        }
        UI_MENUS => {
            let region = text(form, "region");
            tenant_rows
                .filter(|i| !i.personal && text(&i.content, "region") == region)
                .map(|i| i.node.clone())
                .collect()
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn content(value: Value) -> serde_json::Map<String, Value> {
        match value {
            Value::Object(map) => map,
            _ => unreachable!(),
        }
    }

    #[test]
    fn the_admin_set_is_read_from_the_content() {
        assert!(in_admin_set("ui-routes", &content(json!({"area": "setup"}))));
        assert!(!in_admin_set("ui-routes", &content(json!({"area": "app"}))));
        assert!(in_admin_set("ui-views", &content(json!({"area": "setup"}))));
        assert!(!in_admin_set("ui-views", &content(json!({"area": "app"}))));
        assert!(in_admin_set("ui-messages", &content(json!({"area": "setup"}))));
        assert!(in_admin_set("ui-menus", &content(json!({"region": "user"}))));
        assert!(!in_admin_set("ui-menus", &content(json!({"region": "app"}))));
        assert!(!in_admin_set(
            "ui-menus",
            &content(json!({"region": "user", "ownerId": "x"}))
        ));
        assert!(in_admin_set("ui-setup-categories", &content(json!({}))));
        assert!(in_admin_set("ui-themes", &content(json!({}))));
        assert!(!in_admin_set("profiles", &content(json!({}))));
    }

    #[test]
    fn the_seeded_admin_routes_are_in_the_set() {
        let registry = crate::testing::registry_with(&[], Vec::new());
        let node = NodeId::new("ui-routes", "core.setup-audit");
        let packaged = packaged::embedded(&registry, "core", &node).unwrap();
        assert!(in_admin_set("ui-routes", &packaged.form));
        let root = packaged::embedded(&registry, "core", &NodeId::new("ui-routes", "core.root")).unwrap();
        assert!(!in_admin_set("ui-routes", &root.form));
    }
}
