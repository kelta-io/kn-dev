//! Config types and their items (spec p2/08): the types a tenant configures, each item's form,
//! natural key, provenance and tree membership, and the graph of one tenant's items.
//!
//! - **Config type**: a system collection (kernel or package) of kind `config` and tenancy
//!   `tenant` ([`crate::schema::is_config_type`]). [`ConfigTypes`] holds each one's generated
//!   schema, built once from the registry.
//! - **Item form** (F1–F6, [`item_form`]): the attributes only, without the audit, system-
//!   maintained, derived and server-only fields, by-id references as their target's natural key,
//!   nulls left out.
//! - **Snapshot** ([`load`]): every item of every config type of the transaction's tenant, with
//!   its key, form, provenance and the [`Graph`] of their references (found by the walker,
//!   never by property name).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use core_catalogs::StorageType;
use core_model::{Collection, Field, SystemCollectionRegistry};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::{Map, Value};
use std::sync::Arc;
use uuid::Uuid;

use crate::error::WriteError;
use crate::graph::{Graph, NodeId};
use crate::hooks::{Hooks, Rows};
use crate::natural_key::natural_key;
use crate::schema::{self, Found, Ref, SchemaSource};
use crate::store::{self, Record, Tx, on_conn};

pub use crate::provenance::{CORE_PACKAGE, Ownership, PLATFORM, TENANT, in_tree, modified, package_provenance};

/// One tenant's `package_resource` rows: `(type, resource id)` to the row.
pub type ProvenanceMap = HashMap<(String, Uuid), ProvenanceRow>;

/// What the item needs of one `package_resource` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProvenanceRow {
    /// `package_key`.
    pub package: String,
    /// `content_hash`.
    pub hash: Option<String>,
    /// `ownership`.
    pub ownership: Option<Ownership>,
}

/// The platform rows a config item may reference (`x-kn-ref` with `scope: "platform"`), read
/// where they live (e.g. setting definitions in the settings registry), as JSON objects.
pub trait PlatformRows: Send + Sync {
    /// The row `key` of platform resource `resource`, if it exists.
    fn row(&self, resource: &str, key: &str) -> Option<Value>;

    /// Whether `record` of config type `kind` is platform-managed, so in no tree for any caller
    /// (spec p2/31 C14: `protected` and platform-exposure setting values).
    fn platform_managed(&self, _kind: &str, _record: &Record) -> bool {
        false
    }

    /// Whether `record` of config type `kind` is a value of a `guard` setting (spec p2/31 R49).
    fn guard_setting(&self, _kind: &str, _record: &Record) -> bool {
        false
    }
}

/// No platform rows: every platform reference is missing.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoPlatformRows;

impl PlatformRows for NoPlatformRows {
    fn row(&self, _resource: &str, _key: &str) -> Option<Value> {
        None
    }
}

/// One config type.
#[derive(Clone, Debug)]
pub struct ConfigType {
    /// The type (its collection's name).
    pub name: String,
    /// The package that defines it (`core`, `module:<id>`).
    pub package: String,
    /// The generated schema.
    pub schema: Value,
    /// The schema's `$id`.
    pub schema_id: String,
    /// The lower-case hex SHA-256 of the schema's canonical compact form.
    pub schema_hash: String,
    resources: schema::json::Resources,
}

/// Every config type of a registry, by name.
#[derive(Clone, Debug)]
pub struct ConfigTypes {
    registry: Arc<SystemCollectionRegistry>,
    types: BTreeMap<String, ConfigType>,
    cyclic: BTreeSet<String>,
}

impl ConfigTypes {
    /// The config types of `registry`, with their schemas.
    pub fn new(registry: Arc<SystemCollectionRegistry>) -> Self {
        let types = registry
            .collections()
            .iter()
            .filter(|c| schema::is_config_type(c))
            .map(|c| {
                let schema = schema::config_type_schema(c, CORE_PACKAGE);
                let config_type = ConfigType {
                    name: c.name().to_owned(),
                    package: CORE_PACKAGE.to_owned(),
                    schema_id: schema::config_type_id(c.name()),
                    schema_hash: schema::schema_hash(&schema),
                    resources: schema::json::Resources::new([&schema]),
                    schema,
                };
                (c.name().to_owned(), config_type)
            })
            .collect::<BTreeMap<String, ConfigType>>();
        let edges: BTreeMap<String, BTreeSet<String>> = types
            .values()
            .map(|t| (t.name.clone(), required_targets(&t.schema)))
            .collect();
        let cyclic = types.keys().filter(|t| reaches(&edges, t, t)).cloned().collect();
        Self {
            registry,
            types,
            cyclic,
        }
    }

    /// Every type's name.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.types.keys().map(String::as_str)
    }

    /// Whether an item of `name` may close a cycle of required references: the type is on a
    /// cycle of the types its required properties may reference (guard G5 runs only then).
    pub fn may_close_required_cycle(&self, name: &str) -> bool {
        self.cyclic.contains(name)
    }

    /// The registry.
    pub fn registry(&self) -> &SystemCollectionRegistry {
        &self.registry
    }

    /// Config type `name`.
    pub fn get(&self, name: &str) -> Option<&ConfigType> {
        self.types.get(name)
    }

    /// Every config type, by name.
    pub fn iter(&self) -> impl Iterator<Item = &ConfigType> {
        self.types.values()
    }

    /// The collection of config type `name`.
    pub fn collection(&self, name: &str) -> Option<&Collection> {
        self.types.get(name).and_then(|_| self.registry.get(name))
    }

    /// The types each type's items are written after (`CollectionSpec::apply_after`), for
    /// [`Graph::with_type_order`].
    pub fn apply_after(&self) -> BTreeMap<String, Vec<String>> {
        self.registry
            .collections()
            .iter()
            .filter(|c| !c.spec.apply_after.is_empty())
            .map(|c| (c.name().to_owned(), c.spec.apply_after.clone()))
            .collect()
    }

    /// The natural-key separator of `name` (`:` for a type this registry does not know).
    pub fn separator(&self, name: &str) -> String {
        self.registry
            .get(name)
            .map_or(":", |c| c.spec.natural_key_separator())
            .to_owned()
    }
}

/// The tenant types the required properties of `schema` may reference, at any depth (a
/// property that `$ref`s an embedded schema may reference what that schema does).
pub(crate) fn required_targets(schema: &Value) -> BTreeSet<String> {
    fn collect(value: &Value, out: &mut BTreeSet<String>, refs: &mut bool) {
        match value {
            Value::Object(map) => {
                if let Some(r) = map.get("x-kn-ref")
                    && r.get("scope").and_then(Value::as_str) != Some("platform")
                    && let Some(t) = r.get("type").and_then(Value::as_str)
                {
                    out.insert(t.to_owned());
                }
                if map.contains_key("$ref") {
                    *refs = true;
                }
                map.values().for_each(|v| collect(v, out, refs));
            }
            Value::Array(items) => items.iter().for_each(|v| collect(v, out, refs)),
            _ => {}
        }
    }
    let mut out = BTreeSet::new();
    let mut refs = false;
    let required = schema
        .get("required")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for name in required.iter().filter_map(Value::as_str) {
        if let Some(property) = schema.pointer(&format!("/properties/{}", schema::json::escape(name))) {
            collect(property, &mut out, &mut refs);
        }
    }
    if refs && let Some(defs) = schema.get("$defs") {
        collect(defs, &mut out, &mut false);
    }
    out
}

/// Whether `to` is reachable from `from` in one or more steps.
pub(crate) fn reaches(edges: &BTreeMap<String, BTreeSet<String>>, from: &str, to: &str) -> bool {
    let mut seen = BTreeSet::new();
    let mut stack: Vec<&str> = edges.get(from).into_iter().flatten().map(String::as_str).collect();
    while let Some(at) = stack.pop() {
        if at == to {
            return true;
        }
        if seen.insert(at) {
            stack.extend(edges.get(at).into_iter().flatten().map(String::as_str));
        }
    }
    false
}

/// Whether `field` is an attribute of the item form (F2: no audit, system-maintained, derived
/// or server-only field; no `id` or tenant column).
pub fn in_item_form(field: &Field) -> bool {
    !field.audit
        && !field.spec.system_maintained
        && !field.spec.derived
        && !field.spec.server_only
        && field.name() != "id"
        && field.name() != "tenantId"
}

/// The item form of `record` (stored form) of `collection` (F1–F6): the attributes of
/// [`in_item_form`] fields, in field order, nulls left out; a by-id reference's value is
/// `reference_key(target, id)`, or the id itself when that is `None` (a missing target).
pub fn item_form(
    collection: &Collection,
    record: &Record,
    reference_key: &mut dyn FnMut(&str, &str) -> Option<String>,
) -> Map<String, Value> {
    let mut form = Map::new();
    for field in collection.fields.iter().filter(|f| in_item_form(f)) {
        let Some(value) = record.get(field.name()).filter(|v| !v.is_null()) else {
            continue;
        };
        let value = match (field.target(), value) {
            (Some(target), Value::String(id)) => Value::String(reference_key(target, id).unwrap_or_else(|| id.clone())),
            _ => value.clone(),
        };
        form.insert(field.name().to_owned(), value);
    }
    form
}

/// The schema at `pointer` in a referenced row (an `x-kn-schema-from` target).
pub fn schema_at(row: &Value, pointer: &str) -> Option<Value> {
    row.pointer(pointer)
        .filter(|s| s.is_object() || s.is_boolean())
        .cloned()
}

/// One item of a snapshot.
#[derive(Clone, Debug)]
pub struct Item {
    /// `(type, key)`.
    pub node: NodeId,
    /// The row's id.
    pub id: Uuid,
    /// The stored row.
    pub record: Record,
    /// The item form.
    pub content: Map<String, Value>,
    /// `core`, `module:<id>`, `bundle:<name>`, `platform` or `tenant`.
    pub provenance: String,
    /// A package row's ownership (spec p2/31 R23).
    pub ownership: Option<Ownership>,
    /// A package row the tenant changed.
    pub modified: bool,
    /// A modified package row whose embedded content moved since it was installed (spec p2/41 R25).
    pub package_update: bool,
    /// The item belongs to one user.
    pub personal: bool,
    /// The item is in the tenant's tree.
    pub in_tree: bool,
    /// The walker's annotations of the item form.
    pub found: Vec<Found>,
}

/// Every item of every config type of one tenant, and their graph.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// The items, by `(type, key)`.
    pub items: BTreeMap<NodeId, Item>,
    /// The graph.
    pub graph: Graph,
    keys: HashMap<(String, String), String>,
}

impl Snapshot {
    /// The key of row `id` of `kind`, if it is an item.
    pub fn key_of(&self, kind: &str, id: &str) -> Option<&str> {
        self.keys.get(&(kind.to_owned(), id.to_owned())).map(String::as_str)
    }

    /// The items of `kind`, by key.
    pub fn of_type<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = &'a Item> {
        self.items.values().filter(move |i| i.node.kind == kind)
    }
}

/// The loaded rows, for ownership checks.
struct LoadedRows<'a>(&'a HashMap<(String, String), &'a Record>);

impl Rows for LoadedRows<'_> {
    fn get(&self, collection: &str, id: &str) -> Option<&Record> {
        self.0.get(&(collection.to_owned(), id.to_owned())).copied()
    }
}

/// The schema source of a walk over a set of item forms: a platform row through `platform`, an
/// item by its key through `item` (by-key) or its id (by-id).
pub fn source<'a>(
    platform: &'a dyn PlatformRows,
    item: &'a dyn Fn(&str, &str, bool) -> Option<Value>,
) -> impl Fn(&Ref, &str, &str) -> Option<Value> + 'a {
    move |reference: &Ref, value: &str, pointer: &str| {
        let row = if reference.platform {
            platform.row(&reference.target, value)
        } else {
            item(&reference.target, value, reference.by_id)
        }?;
        schema_at(&row, pointer)
    }
}

/// The walker's annotations of item form `content` of `kind`.
pub fn walk(types: &ConfigTypes, kind: &str, content: &Map<String, Value>, source: &SchemaSource<'_>) -> Vec<Found> {
    walk_form(types, kind, &Value::Object(content.clone()), source)
}

/// [`walk`] over an item form already held as a value.
fn walk_form(types: &ConfigTypes, kind: &str, form: &Value, source: &SchemaSource<'_>) -> Vec<Found> {
    match types.get(kind) {
        Some(t) => schema::walk_prepared(&t.schema, form, source, t.resources.clone()),
        None => Vec::new(),
    }
}

/// The graph edges of item `node`: its item form `content` and the walker's annotations of it
/// (`found`), as [`load`] builds each item's.
pub fn item_edges(
    types: &ConfigTypes,
    node: &NodeId,
    found: &[Found],
    content: &Map<String, Value>,
) -> Vec<crate::graph::Edge> {
    let mut edges = crate::graph::edges_of_item(node, found, &|t| types.separator(t), content);
    edges.extend(crate::formulas::reference_edges(
        node,
        content,
        &types.separator("fields"),
    ));
    edges.extend(crate::graph::view_edges(node, content));
    edges.extend(crate::graph::api_edges(node, content));
    edges
}

/// The edges of field item `node` to the fields its derivation looks up in other collections (kn-dev
/// spec p8/16 R2), which the item alone does not name: `form` answers another item's form. A field
/// that is no item (a system collection's) has no edge; the derivation's own check judges it.
pub fn lookup_edges<'a>(
    types: &ConfigTypes,
    node: &NodeId,
    content: &Map<String, Value>,
    form: &dyn Fn(&NodeId) -> Option<&'a Map<String, Value>>,
) -> Vec<crate::graph::Edge> {
    const FIELDS: &str = "fields";
    let text = |item: &Map<String, Value>, name: &str| item.get(name).and_then(Value::as_str).map(str::to_owned);
    let mut edges = related_edges(types, node, content, form);
    let lookups = content
        .get(crate::derive::ATTRIBUTE)
        .and_then(|derive| derive.get("lookups"))
        .and_then(Value::as_object)
        .filter(|_| node.kind == FIELDS);
    let (Some(lookups), Some(owner)) = (lookups, text(content, "collectionId")) else {
        return edges;
    };
    let separator = types.separator(FIELDS);
    let field = |collection: &str, name: &str| NodeId::new(FIELDS, &format!("{collection}{separator}{name}"));
    edges.extend(lookups.iter().filter_map(|(name, lookup)| {
        let lookup = lookup.as_object()?;
        let target = text(
            form(&field(&owner, &text(lookup, "reference")?))?,
            "referenceCollectionId",
        )?;
        let to = field(&target, &text(lookup, "field")?);
        form(&to)?;
        Some(crate::graph::Edge {
            from: node.clone(),
            to,
            platform: false,
            path: format!("/derive/lookups/{name}/field"),
            on_delete: core_model::OnDelete::Restrict,
            required: false,
            missing: false,
            by_key: true,
            replace_on_change: false,
        })
    }));
    edges
}

/// The edges of a field or validation rule item `node` to the fields its paths read past its own
/// reference (kn-dev spec p8/40 R51): each reference on the way and the end. A field that is no item
/// (a system collection's) has no edge; the item's own check judges the path.
fn related_edges<'a>(
    types: &ConfigTypes,
    node: &NodeId,
    content: &Map<String, Value>,
    form: &dyn Fn(&NodeId) -> Option<&'a Map<String, Value>>,
) -> Vec<crate::graph::Edge> {
    let member = |attribute: &str| content.get(attribute).and_then(|value| value.get("expression"));
    let expressions = match node.kind.as_str() {
        "fields" => vec![
            (member("formula"), "/formula/expression"),
            (member(crate::derive::ATTRIBUTE), "/derive/expression"),
        ],
        core_model::VALIDATION_RULES => vec![(content.get("errorConditionFormula"), "/errorConditionFormula")],
        _ => return Vec::new(),
    };
    let Some(owner) = content.get("collectionId").and_then(Value::as_str) else {
        return Vec::new();
    };
    let separator = types.separator("fields");
    let mut edges = Vec::new();
    for (expression, at) in expressions {
        let Some(expression) = expression.and_then(Value::as_str).filter(|e| e.contains('.')) else {
            continue;
        };
        for path in crate::rules::field_refs(expression).unwrap_or_default() {
            let mut collection = owner.to_owned();
            for (index, name) in path.split('.').enumerate() {
                let to = NodeId::new("fields", &format!("{collection}{separator}{name}"));
                let Some(field) = form(&to) else { break };
                if index > 0 {
                    edges.push(crate::graph::Edge {
                        from: node.clone(),
                        to,
                        platform: false,
                        path: at.to_owned(),
                        on_delete: core_model::OnDelete::Restrict,
                        required: false,
                        missing: false,
                        by_key: true,
                        replace_on_change: false,
                    });
                }
                match field.get("referenceCollectionId").and_then(Value::as_str) {
                    Some(target) => collection = target.to_owned(),
                    None => break,
                }
            }
        }
    }
    edges
}

/// Whether item form `content` of `kind` is valid against the type's schema.
pub fn valid_item(types: &ConfigTypes, kind: &str, content: &Map<String, Value>) -> bool {
    types
        .get(kind)
        .is_some_and(|t| schema::json::is_valid(&t.resources, &t.schema_id, &t.schema, &Value::Object(content.clone())))
}

/// The natural keys of `rows` (`(type, id)` → key), resolving by-id parts through each other.
fn keys_of(types: &ConfigTypes, rows: &BTreeMap<String, Vec<Record>>) -> HashMap<(String, String), String> {
    let mut keys: HashMap<(String, String), String> = HashMap::new();
    // Each pass keys the rows whose by-id parts are keyed; a chain of n types needs n passes.
    for _ in 0..=rows.len() {
        let mut progress = false;
        for (kind, records) in rows {
            let Some(collection) = types.collection(kind) else {
                continue;
            };
            for record in records {
                let Some(id) = record.get("id").and_then(Value::as_str) else {
                    continue;
                };
                if keys.contains_key(&(kind.clone(), id.to_owned())) {
                    continue;
                }
                let key = natural_key(collection, record, &mut |target, value| {
                    keys.get(&(target.to_owned(), value.as_str()?.to_owned())).cloned()
                });
                if let Some(key) = key {
                    keys.insert((kind.clone(), id.to_owned()), key);
                    progress = true;
                }
            }
        }
        if !progress {
            break;
        }
    }
    keys
}

/// The `package_resource` rows of the transaction's tenant.
async fn provenance_rows(tx: &mut Tx<'_, '_>) -> Result<ProvenanceMap, WriteError> {
    let rows = provenance_read(tx, i64::MAX).await?;
    Ok(provenance_map(rows))
}

/// The provenance rows, or `None` past `limit` (a configuration export's bounded read).
pub(crate) async fn provenance_at_most(tx: &mut Tx<'_, '_>, limit: usize) -> Result<Option<ProvenanceMap>, WriteError> {
    let bound = i64::try_from(limit).unwrap_or(i64::MAX - 1);
    let rows = provenance_read(tx, bound + 1).await?;
    Ok((rows.len() <= limit).then(|| provenance_map(rows)))
}

type ProvenanceRead = (String, String, Uuid, Option<String>, String);

async fn provenance_read(tx: &mut Tx<'_, '_>, limit: i64) -> Result<Vec<ProvenanceRead>, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("config items are read in a tenant transaction".into()))?;
    let query = sqlx::query_as::<_, ProvenanceRead>(
        "SELECT package_key, resource_type, resource_id, content_hash, ownership FROM package_resource_live \
         WHERE tenant_id = $1 \
         ORDER BY package_key, resource_type, natural_key LIMIT $2",
    )
    .bind(tenant.as_uuid())
    .bind(limit);
    Ok(on_conn!(tx, |conn| query.fetch_all(conn).await)?)
}

fn provenance_map(rows: Vec<ProvenanceRead>) -> ProvenanceMap {
    let mut map = HashMap::new();
    for (package, kind, id, hash, ownership) in rows {
        map.entry((kind, id)).or_insert(ProvenanceRow {
            package,
            hash,
            ownership: Ownership::parse(&ownership),
        });
    }
    map
}

/// Every config item of the transaction's tenant, with its provenance (ownership checks from
/// `hooks`) and the graph; platform references are checked against `platform`.
pub async fn load(
    tx: &mut Tx<'_, '_>,
    types: &ConfigTypes,
    hooks: &Hooks,
    platform: &dyn PlatformRows,
) -> Result<Snapshot, WriteError> {
    let mut rows: BTreeMap<String, Vec<Record>> = BTreeMap::new();
    for t in types.iter() {
        if let Some(collection) = types.collection(&t.name) {
            rows.insert(t.name.clone(), store::list_shared(tx, collection).await?);
        }
    }
    let provenance = provenance_rows(tx).await?;
    Ok(build(types, hooks, platform, rows, &provenance))
}

/// [`load`] over rows already read.
pub fn build(
    types: &ConfigTypes,
    hooks: &Hooks,
    platform: &dyn PlatformRows,
    rows: BTreeMap<String, Vec<Record>>,
    provenance: &ProvenanceMap,
) -> Snapshot {
    // Kn-dev spec p9/08 C14: an org node's row is data, never an item or a graph node; `load`
    // never reads one, and rows from any other caller lose theirs here.
    let mut rows = rows;
    for (kind, records) in &mut rows {
        if let Some(collection) = types.collection(kind)
            && let Some(node) = collection.spec.node_field.as_deref()
        {
            records.retain(|r| r.get(node).is_none_or(Value::is_null));
        }
    }
    let keys = keys_of(types, &rows);
    let by_id: HashMap<(String, String), &Record> = rows
        .iter()
        .flat_map(|(kind, records)| {
            records.iter().filter_map(move |r| {
                let id = r.get("id")?.as_str()?.to_owned();
                Some(((kind.clone(), id), r))
            })
        })
        .collect();
    let loaded = LoadedRows(&by_id);
    // `(type, key)` → id: a packaged record names its references by key (spec p2/41 R25).
    let ids: HashMap<(&str, &str), Uuid> = keys
        .iter()
        .filter_map(|((kind, id), key)| Some(((kind.as_str(), key.as_str()), Uuid::parse_str(id).ok()?)))
        .collect();
    // Item forms first: an `x-kn-schema-from` walk reads another item's form.
    // Every row of the tenant passes through here on each plan and apply, so the rows and forms
    // are borrowed, and each is copied or moved into its item once.
    let mut forms: BTreeMap<NodeId, (Uuid, &Record, Value)> = BTreeMap::new();
    for (kind, records) in &rows {
        let Some(collection) = types.collection(kind) else {
            continue;
        };
        for record in records {
            let Some(id) = record.get("id").and_then(Value::as_str) else {
                continue;
            };
            let (Some(key), Ok(uuid)) = (keys.get(&(kind.clone(), id.to_owned())), Uuid::parse_str(id)) else {
                tracing::warn!(collection = %kind, id, "a config row without a natural key is not an item");
                continue;
            };
            let content = item_form(collection, record, &mut |target, id| {
                keys.get(&(target.to_owned(), id.to_owned())).cloned()
            });
            forms.insert(NodeId::new(kind, key), (uuid, record, Value::Object(content)));
        }
    }
    let item = |kind: &str, value: &str, by_id: bool| -> Option<Value> {
        let key = if by_id {
            keys.get(&(kind.to_owned(), value.to_owned()))?.clone()
        } else {
            value.to_owned()
        };
        forms.get(&NodeId::new(kind, &key)).map(|(_, _, form)| form.clone())
    };
    let source = source(platform, &item);
    let mut judged = Vec::with_capacity(forms.len());
    let mut edges = Vec::new();
    for (node, (id, record, form)) in &forms {
        let Value::Object(content) = form else {
            unreachable!("an item form is an object");
        };
        let found = walk_form(types, &node.kind, form, &source);
        edges.extend(item_edges(types, node, &found, content));
        edges.extend(lookup_edges(types, node, content, &|n| {
            forms.get(n).and_then(|(_, _, form)| form.as_object())
        }));
        let collection = types.collection(&node.kind);
        let mut package_update = false;
        let (provenance, ownership, modified) = match provenance.get(&(node.kind.clone(), *id)) {
            Some(row) => {
                let current = collection
                    .map(|c| crate::provenance::content_hash(c, record))
                    .unwrap_or_default();
                let provenance = package_provenance(&row.package);
                // A hash recorded under R28's previous rule still reads as unmodified (p3/04 B13).
                let recorded = match collection {
                    Some(c) if crate::provenance::recorded_by_legacy_rule(c, record, row.hash.as_deref()) => {
                        Some(current.as_str())
                    }
                    _ => row.hash.as_deref(),
                };
                let modified = modified(recorded, &current);
                if modified && let Some(collection) = collection {
                    let packaged = crate::packaged::embedded(types.registry(), &provenance, node)
                        .and_then(|p| p.stored_hash(collection, &|target, key| ids.get(&(target, key)).copied()));
                    package_update =
                        crate::provenance::package_update(row.ownership, recorded, &current, packaged.as_deref());
                }
                (provenance, row.ownership, modified)
            }
            None => {
                let owned = hooks
                    .of(&node.kind)
                    .ownership
                    .iter()
                    .any(|(_, check)| check.platform_owned(record, &loaded));
                ((if owned { PLATFORM } else { TENANT }).to_owned(), None, false)
            }
        };
        // kn-dev spec p9/08 C14: an org node's row is never in a tree either.
        let personal = collection.is_some_and(|c| {
            c.spec
                .row_owner_fields()
                .any(|f| record.get(f).is_some_and(|v| !v.is_null()))
        });
        // Spec p2/08 Tree membership, p2/31 R7: a tree names only what a plan may write, so a
        // `readOnly` type's rows stay out even when a seed change reads them `modified`.
        let in_tree = in_tree(&provenance, modified, personal)
            && collection.is_some_and(|c| !c.spec.read_only)
            && !platform.platform_managed(&node.kind, record);
        judged.push((
            provenance,
            ownership,
            modified,
            package_update,
            personal,
            in_tree,
            found,
        ));
    }
    drop(source);
    let items: BTreeMap<NodeId, Item> = forms
        .into_iter()
        .zip(judged)
        .map(|((node, (id, record, form)), judged)| {
            let (provenance, ownership, modified, package_update, personal, in_tree, found) = judged;
            let Value::Object(content) = form else {
                unreachable!("an item form is an object");
            };
            let item = Item {
                node: node.clone(),
                id,
                record: record.clone(),
                content,
                provenance,
                ownership,
                modified,
                package_update,
                personal,
                in_tree,
                found,
            };
            (node, item)
        })
        .collect();
    let graph = Graph::new(items.keys().cloned(), edges, &|to| {
        platform.row(&to.kind, &to.key).is_some()
    })
    .with_type_order(types.apply_after());
    Snapshot { items, graph, keys }
}

// ---- Keys read in a transaction (the guards) ----------------------------------------------------

/// The natural keys of rows read in one transaction, by `(collection, id)`.
#[derive(Debug, Default)]
pub struct KeyCache {
    keys: HashMap<(String, Uuid), Option<String>>,
}

impl KeyCache {
    /// The key parts of `record` of `collection`, by-id parts read in `tx` (each target once).
    pub fn parts<'a>(
        &'a mut self,
        tx: &'a mut Tx<'_, '_>,
        registry: &'a SystemCollectionRegistry,
        collection: &'a Collection,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Option<Vec<String>>, WriteError>> {
        async move {
            let mut targets: HashMap<(String, String), String> = HashMap::new();
            for name in collection.natural_key() {
                let Some(target) = collection.field(&name).and_then(Field::target) else {
                    continue;
                };
                let Some(id) = record.get(&name).and_then(Value::as_str) else {
                    return Ok(None);
                };
                let Some(key) = self.key_of(tx, registry, target, id).await? else {
                    return Ok(None);
                };
                targets.insert((target.to_owned(), id.to_owned()), key);
            }
            Ok(crate::natural_key::parts(collection, record, &mut |target, value| {
                targets.get(&(target.to_owned(), value.as_str()?.to_owned())).cloned()
            }))
        }
        .boxed()
    }

    /// The natural key of row `id` of `collection`, if it exists.
    pub fn key_of<'a>(
        &'a mut self,
        tx: &'a mut Tx<'_, '_>,
        registry: &'a SystemCollectionRegistry,
        collection: &'a str,
        id: &'a str,
    ) -> BoxFuture<'a, Result<Option<String>, WriteError>> {
        async move {
            let (Some(target), Ok(uuid)) = (registry.get(collection), Uuid::parse_str(id)) else {
                return Ok(None);
            };
            if let Some(known) = self.keys.get(&(collection.to_owned(), uuid)) {
                return Ok(known.clone());
            }
            let key = match store::find(tx, target, uuid, false).await? {
                Some(row) => self
                    .parts(tx, registry, target, &row)
                    .await?
                    .map(|p| p.join(target.spec.natural_key_separator())),
                None => None,
            };
            self.keys.insert((collection.to_owned(), uuid), key.clone());
            Ok(key)
        }
        .boxed()
    }

    /// The row of `collection` whose natural key is `key`, if any. A one-part text key is one
    /// lookup; any other key is compared with every row's (keys are never parsed, K2).
    pub async fn find_by_key(
        &mut self,
        tx: &mut Tx<'_, '_>,
        registry: &SystemCollectionRegistry,
        collection: &Collection,
        key: &str,
    ) -> Result<Option<Record>, WriteError> {
        let names = collection.natural_key();
        if let [name] = names.as_slice()
            && let Some(field) = collection.field(name)
            && field.target().is_none()
            && matches!(field.storage(), StorageType::String | StorageType::Text)
        {
            return Ok(store::find_by(tx, collection, name, &Value::String(key.to_owned()))
                .await?
                .into_iter()
                .next());
        }
        for row in store::list_shared(tx, collection).await? {
            let parts = self.parts(tx, registry, collection, &row).await?;
            if parts.is_some_and(|p| p.join(collection.spec.natural_key_separator()) == key) {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests;
