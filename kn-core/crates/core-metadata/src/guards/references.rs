//! The reference guards of every config type (spec p2/08 → Guards), bound once for each in
//! `kn_core::wiring::bind`. They find references only through the walker.
//!
//! - **Validator** (the last validator of each type): G1 (a by-key or platform target exists;
//!   a by-id target is p1/03 R16's check, which runs first), K1 (the composed key is unique),
//!   G4 (a rename while a by-key reference names the item) and G5 (a cycle of required
//!   references).
//! - **Delete guard** (the first of each type, after p1/03's `403`): G2 (`409 IN_USE` when an
//!   item outside the cascade set has a `restrict` reference into it), and its `prepare`, G3
//!   (the cascade set's other items deleted through the pipeline, dependants first).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use core_model::{Collection, SystemCollectionRegistry};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_outbox::PendingReceipt;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::config::{self, ConfigTypes, KeyCache, PlatformRows, Snapshot};
use crate::definitions::DEFINITIONS;
use crate::error::{FieldError, WriteError};
use crate::graph::{Edge, Graph, NodeId};
use crate::hooks::{DeleteGuard, HookContext, HooksBuilder, ValidatorHook};
use crate::pipeline::Request;
use crate::schema::{Annotation, Found, SchemaFrom};
use crate::store::{self, Record, Tx};

/// The hook name in the binding snapshot.
pub const NAME: &str = "reference-guard";

/// `409` `IN_USE`: other metadata still uses the item (spec p2/05 D8, p2/08 G2, G4).
pub const IN_USE: &str = "IN_USE";

/// `409` `UNIQUE_VIOLATION` (K1).
pub const UNIQUE_VIOLATION: &str = "UNIQUE_VIOLATION";

/// The field error code of G1 and G5.
pub const REFERENCE: &str = "reference";

/// How many dependants `meta.dependants` lists, and the detail names.
const META_DEPENDANTS: usize = 50;
const DETAIL_DEPENDANTS: usize = 5;

/// The reference guards.
pub struct ReferenceGuard {
    platform: Arc<dyn PlatformRows>,
    types: OnceLock<Arc<ConfigTypes>>,
}

impl std::fmt::Debug for ReferenceGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReferenceGuard").finish_non_exhaustive()
    }
}

impl ReferenceGuard {
    /// Guards that read platform rows through `platform`.
    pub fn new(platform: Arc<dyn PlatformRows>) -> Arc<Self> {
        Arc::new(Self {
            platform,
            types: OnceLock::new(),
        })
    }

    /// The config types of `registry`.
    fn config_types(registry: &SystemCollectionRegistry) -> Vec<String> {
        registry
            .collections()
            .iter()
            .filter(|c| crate::schema::is_config_type(c))
            .map(|c| c.name().to_owned())
            .collect()
    }

    /// Binds G2/G3 as a delete guard of every config type of `registry`: bind before any guard
    /// that asks for confirmation.
    pub fn bind_delete_guards(
        self: &Arc<Self>,
        builder: HooksBuilder,
        registry: &SystemCollectionRegistry,
    ) -> HooksBuilder {
        Self::config_types(registry)
            .iter()
            .fold(builder, |b, name| b.delete_guard(name, NAME, self.clone()))
    }

    /// Binds G1, K1, G4 and G5 as a validator of every config type of `registry`: bind after
    /// every other validator.
    pub fn bind_validators(
        self: &Arc<Self>,
        builder: HooksBuilder,
        registry: &SystemCollectionRegistry,
    ) -> HooksBuilder {
        Self::config_types(registry)
            .iter()
            .fold(builder, |b, name| b.validator(name, NAME, self.clone()))
    }

    fn types(&self, context: &HookContext<'_>) -> Arc<ConfigTypes> {
        self.types
            .get_or_init(|| Arc::new(ConfigTypes::new(context.pipeline.registry_arc())))
            .clone()
    }

    async fn snapshot(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        types: &ConfigTypes,
    ) -> Result<Snapshot, WriteError> {
        config::load(tx, types, context.pipeline.hooks(), self.platform.as_ref()).await
    }

    /// The annotations of `record` (stored form) of `collection`, by-id references as ids:
    /// `x-kn-schema-from` targets that are items are read in `tx` (a few passes, for a schema
    /// that leads to another).
    async fn found(
        &self,
        tx: &mut Tx<'_, '_>,
        types: &ConfigTypes,
        cache: &mut KeyCache,
        collection: &Collection,
        record: &Record,
    ) -> Result<Vec<Found>, WriteError> {
        let form = config::item_form(collection, record, &mut |_, id| Some(id.to_owned()));
        let mut items: BTreeMap<(String, String), Option<Value>> = BTreeMap::new();
        for _ in 0..4 {
            let found = {
                let item = |kind: &str, value: &str, _: bool| {
                    items.get(&(kind.to_owned(), value.to_owned())).cloned().flatten()
                };
                let source = config::source(self.platform.as_ref(), &item);
                config::walk(types, collection.name(), &form, &source)
            };
            let wanted: Vec<(String, String, bool)> = schema_from_targets(&found)
                .into_iter()
                .filter(|(kind, value, _)| !items.contains_key(&(kind.clone(), value.clone())))
                .collect();
            if wanted.is_empty() {
                return Ok(found);
            }
            for (kind, value, by_id) in wanted {
                let row = match types.collection(&kind) {
                    Some(target) if by_id => match Uuid::parse_str(&value) {
                        Ok(id) => store::find(tx, target, id, false).await?,
                        Err(_) => None,
                    },
                    Some(target) => cache.find_by_key(tx, types.registry(), target, &value).await?,
                    None => None,
                };
                let content = match (row, types.collection(&kind)) {
                    (Some(row), Some(target)) => Some(Value::Object(config::item_form(target, &row, &mut |_, id| {
                        Some(id.to_owned())
                    }))),
                    _ => None,
                };
                items.insert((kind, value), content);
            }
        }
        let item =
            |kind: &str, value: &str, _: bool| items.get(&(kind.to_owned(), value.to_owned())).cloned().flatten();
        let source = config::source(self.platform.as_ref(), &item);
        Ok(config::walk(types, collection.name(), &form, &source))
    }
}

/// The item targets of the `x-kn-schema-from` annotations of `found`: (type, value, by id).
fn schema_from_targets(found: &[Found]) -> Vec<(String, String, bool)> {
    found
        .iter()
        .filter_map(|f| match &f.annotation {
            Annotation::SchemaFrom(SchemaFrom { reference, .. }) => {
                let parent = f.path.rsplit_once('/').map_or("", |(p, _)| p);
                let sibling = format!("{parent}/{}", crate::schema::json::escape(reference));
                found.iter().find_map(|g| match &g.annotation {
                    Annotation::Ref { reference, value, .. } if g.path == sibling && !reference.platform => {
                        Some((reference.target.clone(), value.clone(), reference.by_id))
                    }
                    _ => None,
                })
            }
            _ => None,
        })
        .collect()
}

/// The root attribute of a JSON pointer into an item form (`/target/ref` → `target`).
fn attribute(path: &str) -> &str {
    path.trim_start_matches('/').split('/').next().unwrap_or_default()
}

/// A field error at `path` (a pointer into the item form).
fn at(path: &str, code: &str, message: String) -> FieldError {
    let mut meta = Map::new();
    meta.insert("field".into(), json!(attribute(path)));
    FieldError {
        field: Some(path.trim_start_matches('/').to_owned()),
        code: Some(code.to_owned()),
        message,
        meta,
    }
}

/// `409 IN_USE` for `node`, used through `edges`; `how` ends the detail after the names.
fn in_use(node: &NodeId, edges: &[&Edge], how: &str) -> WriteError {
    let mut dependants: Vec<(&str, &str, &str)> = edges
        .iter()
        .map(|e| (e.from.kind.as_str(), e.from.key.as_str(), e.path.as_str()))
        .collect();
    dependants.sort_unstable();
    dependants.dedup();
    let mut named: Vec<String> = Vec::new();
    for (kind, key, _) in &dependants {
        let name = format!("{kind} '{key}'");
        if !named.contains(&name) {
            named.push(name);
        }
    }
    let more = named.len().saturating_sub(DETAIL_DEPENDANTS);
    let mut list = named
        .iter()
        .take(DETAIL_DEPENDANTS)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if more > 0 {
        list.push_str(&format!(" and {more} more"));
    }
    let mut meta = Map::new();
    meta.insert(
        "dependants".into(),
        Value::Array(
            dependants
                .iter()
                .take(META_DEPENDANTS)
                .map(|(kind, key, path)| json!({"type": kind, "key": key, "path": path}))
                .collect(),
        ),
    );
    meta.insert("dependantCount".into(), json!(dependants.len()));
    WriteError::Conflict {
        code: IN_USE,
        detail: format!("{node} is used by {list}{how}"),
        meta,
    }
}

impl ReferenceGuard {
    async fn validate_write(
        &self,
        context: HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        before: Option<&Record>,
        after: &Record,
    ) -> Result<Vec<FieldError>, WriteError> {
        let types = self.types(&context);
        let collection = context.collection;
        let kind = collection.name();
        let registry = types.registry();
        let mut cache = KeyCache::default();
        let found = self.found(tx, &types, &mut cache, collection, after).await?;
        let parts = cache.parts(tx, registry, collection, after).await?;
        let separator = collection.spec.natural_key_separator();
        let key = parts.as_ref().map(|p| p.join(separator));
        let mut errors = Vec::new();
        // G1.
        for f in &found {
            let Annotation::Ref { reference, value, .. } = &f.annotation else {
                continue;
            };
            if reference.by_id {
                continue;
            }
            let target_key = if reference.within_self {
                match &key {
                    Some(own) => format!("{own}{}{value}", types.separator(&reference.target)),
                    None => continue,
                }
            } else if let Some(attribute) = &reference.within_attribute {
                let Some(owner_field) = collection.field(attribute) else {
                    continue;
                };
                let Some(owner_value) = after.get(attribute).and_then(Value::as_str) else {
                    continue;
                };
                let owner = if let Some(target) = owner_field.target() {
                    cache.key_of(tx, registry, target, owner_value).await?
                } else {
                    Some(owner_value.to_owned())
                };
                let Some(owner) = owner else {
                    continue;
                };
                format!("{owner}{}{value}", types.separator(&reference.target))
            } else {
                value.clone()
            };
            let exists = if reference.platform {
                self.platform.row(&reference.target, &target_key).is_some()
            } else if reference.target == kind && key.as_deref() == Some(target_key.as_str()) {
                true
            } else {
                match types.collection(&reference.target) {
                    Some(target) => cache.find_by_key(tx, registry, target, &target_key).await?.is_some(),
                    None => false,
                }
            };
            if !exists {
                errors.push(at(
                    &f.path,
                    REFERENCE,
                    format!("{} '{target_key}' does not exist", reference.target),
                ));
            }
        }
        let own_id = after.get("id").and_then(Value::as_str).map(str::to_owned);
        // K1: parts are unique in the database; only a part holding the separator can make two
        // compositions equal.
        if let (Some(parts), Some(key)) = (&parts, &key)
            && parts.iter().any(|p| p.contains(separator))
        {
            for row in store::list(tx, collection).await? {
                if row.get("id").and_then(Value::as_str) == own_id.as_deref() {
                    continue;
                }
                let other = cache.parts(tx, registry, collection, &row).await?;
                if other.is_some_and(|o| o.join(separator) == *key) {
                    let mut meta = Map::new();
                    meta.insert("fields".into(), json!(collection.natural_key()));
                    return Err(WriteError::Conflict {
                        code: UNIQUE_VIOLATION,
                        detail: format!("{kind} '{key}' already exists"),
                        meta,
                    });
                }
            }
        }
        let old_key = match before {
            Some(before) => cache
                .parts(tx, registry, collection, before)
                .await?
                .map(|p| p.join(separator)),
            None => None,
        };
        let renamed = old_key.is_some() && old_key != key;
        let cycles_possible = types.may_close_required_cycle(kind)
            && found.iter().any(
                |f| matches!(&f.annotation, Annotation::Ref { reference, required: true, .. } if !reference.platform),
            );
        if !(renamed || cycles_possible) || key.is_none() {
            return Ok(errors);
        }
        let snapshot = self.snapshot(&context, tx, &types).await?;
        // G4.
        if let (true, Some(old)) = (renamed, &old_key) {
            let node = NodeId::new(kind, old);
            let by_key: Vec<&Edge> = snapshot
                .graph
                .edges()
                .iter()
                .filter(|e| e.to == node && e.by_key && e.from != node)
                .collect();
            if !by_key.is_empty() {
                return Err(in_use(&node, &by_key, " by key; change them first"));
            }
        }
        // G5.
        if cycles_possible && let Some(key) = &key {
            let node = NodeId::new(kind, key);
            let old = NodeId::new(kind, old_key.as_deref().unwrap_or(key));
            // The item's references as keys.
            let keyed: Vec<Found> = found
                .iter()
                .cloned()
                .map(|mut f| {
                    if let Annotation::Ref { reference, value, .. } = &mut f.annotation
                        && reference.by_id
                        && let Some(k) = snapshot.key_of(&reference.target, value)
                    {
                        *value = k.to_owned();
                    }
                    f
                })
                .collect();
            let form = config::item_form(collection, after, &mut |target, id| {
                snapshot.key_of(target, id).map(str::to_owned)
            });
            let own = crate::graph::edges_of_item(&node, &keyed, &|t| types.separator(t), &form);
            let mut nodes: BTreeSet<NodeId> = snapshot.graph.nodes().filter(|n| **n != old).cloned().collect();
            nodes.insert(node.clone());
            let mut edges: Vec<Edge> = snapshot
                .graph
                .edges()
                .iter()
                .filter(|e| e.from != old)
                .cloned()
                .map(|mut e| {
                    if e.to == old {
                        e.to = node.clone();
                    }
                    e
                })
                .collect();
            edges.extend(own.iter().cloned());
            let graph = Graph::new(nodes, edges, &|_| true);
            for e in own.iter().filter(|e| e.required && !e.platform) {
                if let Some(path) = graph.required_path(&e.to, &node) {
                    let mut cycle = vec![node.to_string()];
                    cycle.extend(path.iter().map(ToString::to_string));
                    errors.push(at(
                        &e.path,
                        REFERENCE,
                        format!("Reference cycle: {}", cycle.join(" → ")),
                    ));
                    break;
                }
            }
        }
        Ok(errors)
    }

    /// The node of `record`, the snapshot and the cascade set (G2, G3).
    async fn cascade(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        record: &Record,
    ) -> Result<Option<(Snapshot, NodeId, BTreeSet<NodeId>)>, WriteError> {
        let types = self.types(context);
        let snapshot = self.snapshot(context, tx, &types).await?;
        let kind = context.collection.name();
        let Some(key) = record
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| snapshot.key_of(kind, id))
            .map(str::to_owned)
        else {
            return Ok(None);
        };
        let node = NodeId::new(kind, &key);
        let set = snapshot.graph.cascade_set(&node);
        Ok(Some((snapshot, node, set)))
    }
}

impl ValidatorHook for ReferenceGuard {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        self.validate_write(context, tx, before, after).boxed()
    }
}

impl DeleteGuard for ReferenceGuard {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            // A cascade's own deletes: the root checked the whole set. A personal row is no
            // config item, and nothing restricts its delete (spec p2/22 P5).
            if *context.actor == DEFINITIONS || crate::personal::is_personal(context.collection, record) {
                return Ok(());
            }
            let Some((snapshot, node, set)) = self.cascade(&context, tx, record).await? else {
                return Ok(());
            };
            let restricting = snapshot.graph.restricting(&set);
            if restricting.is_empty() {
                Ok(())
            } else {
                Err(in_use(&node, &restricting, "; change or delete them first"))
            }
        }
        .boxed()
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            if *context.actor == DEFINITIONS || crate::personal::is_personal(context.collection, record) {
                return Ok(Vec::new());
            }
            let Some((snapshot, node, set)) = self.cascade(&context, tx, record).await? else {
                return Ok(Vec::new());
            };
            let request = Request {
                actor: &DEFINITIONS,
                correlation_id: context.correlation_id,
                client: None,
            };
            let mut pending = Vec::new();
            // Dependants first: the reverse of the graph's order.
            let order: Vec<NodeId> = snapshot.graph.order();
            for other in order.iter().rev().filter(|n| set.contains(n) && **n != node) {
                let (Some(item), Some(collection)) = (snapshot.items.get(other), context.registry.get(&other.kind))
                else {
                    continue;
                };
                let written = context.pipeline.delete(tx, &request, collection, item.id, true).await?;
                pending.extend(written.pending);
            }
            Ok(pending)
        }
        .boxed()
    }
}
