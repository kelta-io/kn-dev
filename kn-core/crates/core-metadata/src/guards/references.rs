//! The reference guards of every config type (spec p2/08 → Guards), bound once for each in
//! `kn_core::wiring::bind`. They find references only through the walker.
//!
//! - **Validator** (the last validator of each type): G1 (a by-key or platform target exists;
//!   a by-id target is p1/03 R16's check, which runs first), K1 (the composed key is unique),
//!   G4 (a rename while a by-key reference names the item) and G5 (a cycle of required
//!   references).
//! - **Delete guard** (the first of each type, after p1/03's `403`): G2 (`409 IN_USE` when an
//!   item outside the cascade set has a `restrict` reference into it), and its `prepare`, G3
//!   (the cascade set's other items deleted through the pipeline, dependants first, once the
//!   `clear` references into the set are emptied).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use core_model::{Collection, OnDelete, SystemCollectionRegistry};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_outbox::PendingReceipt;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::actor::PlatformWriter;
use crate::config::{self, CORE_PACKAGE, ConfigTypes, KeyCache, PlatformRows, Snapshot};
use crate::definitions::DEFINITIONS;
use crate::error::{FieldError, WriteError};
use crate::graph::{Edge, Graph, NodeId};
use crate::hooks::{DeleteGuard, HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use crate::pipeline::Request;
use crate::schema::{Annotation, Found, Ref, SchemaFrom};

/// The type attribute of a credential (kn-dev spec p3/05 C2), which `credentialTypes` checks.
const CREDENTIAL_TYPE: &str = "credentialType";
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
    /// What each config type's guards read, from the schemas of the registry they bind to.
    reads: OnceLock<BTreeMap<String, Vec<StoredRead>>>,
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
            reads: OnceLock::new(),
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
        self.reads.get_or_init(|| declared_reads(registry));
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
        self.reads.get_or_init(|| declared_reads(registry));
        Self::config_types(registry)
            .iter()
            .fold(builder, |b, name| b.validator(name, NAME, self.clone()))
    }

    /// What the guards bound to `collection` read on the triggers `wanted` keeps.
    fn reads_of(&self, collection: &Collection, wanted: fn(&Trigger) -> bool) -> Vec<StoredRead> {
        self.reads
            .get()
            .and_then(|reads| reads.get(collection.name()))
            .into_iter()
            .flatten()
            .filter(|read| wanted(&read.trigger))
            .cloned()
            .collect()
    }

    fn types(&self, context: &HookContext<'_>) -> Arc<ConfigTypes> {
        self.types
            .get_or_init(|| Arc::new(ConfigTypes::new(context.pipeline.registry_arc())))
            .clone()
    }

    /// The platform rows this write reads: the apply's frozen map, else the live ones (spec
    /// p2/31 R30).
    fn rows<'a>(&'a self, context: &HookContext<'a>) -> &'a dyn PlatformRows {
        match context.pipeline.apply().and_then(|apply| apply.definitions()) {
            Some(frozen) => frozen,
            None => self.platform.as_ref(),
        }
    }

    async fn snapshot(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        types: &ConfigTypes,
    ) -> Result<Snapshot, WriteError> {
        config::load(tx, types, context.pipeline.hooks(), self.rows(context)).await
    }

    /// The annotations of `record` (stored form) of `collection`, by-id references as ids:
    /// `x-kn-schema-from` targets that are items are read in `tx` (a few passes, for a schema
    /// that leads to another).
    async fn found(
        &self,
        platform: &dyn PlatformRows,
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
                let source = config::source(platform, &item);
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
        let source = config::source(platform, &item);
        Ok(config::walk(types, collection.name(), &form, &source))
    }
}

/// Stored fields: (collection, field).
type Stored = BTreeSet<(String, String)>;

/// What an item's natural key reads: the key's fields and, for a reference part, its target's.
fn key_fields(registry: &SystemCollectionRegistry, name: &str) -> Stored {
    let mut stored = Stored::new();
    let mut pending = vec![name.to_owned()];
    let mut seen = BTreeSet::new();
    while let Some(kind) = pending.pop() {
        let Some(collection) = registry.get(&kind).filter(|_| seen.insert(kind.clone())) else {
            continue;
        };
        for part in collection.natural_key() {
            pending.extend(collection.field(&part).and_then(|f| f.target()).map(str::to_owned));
            stored.insert((kind.clone(), part));
        }
    }
    stored
}

/// What the generated schemas of a registry's config types say about their references.
struct DeclaredTypes<'r> {
    registry: &'r SystemCollectionRegistry,
    /// Every reference of each type, by the attribute that holds it.
    references: BTreeMap<String, Vec<(String, Ref)>>,
    /// The attributes each type requires.
    required: BTreeMap<String, BTreeSet<String>>,
    /// The types each type's required attributes may reference.
    required_targets: BTreeMap<String, BTreeSet<String>>,
}

impl<'r> DeclaredTypes<'r> {
    fn new(registry: &'r SystemCollectionRegistry) -> Self {
        let mut types = Self {
            registry,
            references: BTreeMap::new(),
            required: BTreeMap::new(),
            required_targets: BTreeMap::new(),
        };
        for collection in registry
            .collections()
            .iter()
            .filter(|c| crate::schema::is_config_type(c))
        {
            let schema = crate::schema::config_type_schema(collection, CORE_PACKAGE);
            let name = collection.name().to_owned();
            let required = schema.get("required").and_then(Value::as_array).into_iter().flatten();
            types.required.insert(
                name.clone(),
                required.filter_map(Value::as_str).map(str::to_owned).collect(),
            );
            types
                .required_targets
                .insert(name.clone(), config::required_targets(&schema));
            types
                .references
                .insert(name, crate::schema::declared_references(&schema));
        }
        types
    }

    /// Every item reference between config types: (type, attribute, reference).
    fn item_references(&self) -> impl Iterator<Item = (&str, &str, &Ref)> {
        self.references
            .iter()
            .flat_map(|(kind, references)| references.iter().map(move |(a, r)| (kind.as_str(), a.as_str(), r)))
            .filter(|(_, _, reference)| !reference.platform && self.references.contains_key(&reference.target))
    }

    /// The natural key of an item of `kind`, and `attribute`, which holds a reference.
    fn dependant(&self, kind: &str, attribute: &str) -> Stored {
        let mut stored = key_fields(self.registry, kind);
        stored.insert((kind.to_owned(), attribute.to_owned()));
        stored
    }

    /// G1: a by-key reference is tested on every write of it and, from the merged row, on every
    /// update; its error echoes the value, which a scope composes with the owner's key.
    fn g1(&self, name: &str, reads: &mut Vec<StoredRead>) {
        for (attribute, reference) in self.references.get(name).into_iter().flatten() {
            if reference.by_id {
                continue;
            }
            let target = if !reference.platform && self.references.contains_key(&reference.target) {
                key_fields(self.registry, &reference.target)
            } else {
                Stored::new()
            };
            add(reads, &Trigger::Field(attribute.clone()), &target);
            let mut update = target;
            update.insert((name.to_owned(), attribute.clone()));
            if reference.within_self {
                update.extend(key_fields(self.registry, name));
            }
            if let Some(owner) = &reference.within_attribute {
                update.insert((name.to_owned(), owner.clone()));
                let owner = self
                    .registry
                    .get(name)
                    .and_then(|c| c.field(owner))
                    .and_then(|f| f.target());
                update.extend(owner.into_iter().flat_map(|t| key_fields(self.registry, t)));
            }
            add(reads, &Trigger::AnyUpdate, &update);
        }
    }

    /// K1 and G4: writing a part of the key compares it with the other items' keys, and a rename
    /// names the old key and the items that hold it by key.
    fn key_writes(&self, name: &str, reads: &mut Vec<StoredRead>) {
        let mut stored = key_fields(self.registry, name);
        for (kind, attribute, reference) in self.item_references() {
            if reference.target == name && !reference.by_id {
                stored.extend(self.dependant(kind, attribute));
            }
        }
        for part in self
            .registry
            .get(name)
            .map(Collection::natural_key)
            .into_iter()
            .flatten()
        {
            add(reads, &Trigger::Field(part), &stored);
        }
    }

    /// G5: a required reference of a type on a cycle follows required references, and the error
    /// names the items of the cycle.
    fn cycles(&self, name: &str, reads: &mut Vec<StoredRead>) {
        if !config::reaches(&self.required_targets, name, name) {
            return;
        }
        let required = |kind: &str, attribute: &str| self.required.get(kind).is_some_and(|r| r.contains(attribute));
        let mut stored = Stored::new();
        for (kind, attribute, _) in self.item_references() {
            if (kind == name || config::reaches(&self.required_targets, name, kind)) && required(kind, attribute) {
                stored.extend(self.dependant(kind, attribute));
            }
        }
        for (kind, attribute, _) in self.item_references() {
            if kind == name && required(kind, attribute) {
                add(reads, &Trigger::Field(attribute.to_owned()), &stored);
            }
        }
    }

    /// G2: a delete reads the cascade edges into the item and the `restrict` edges into the
    /// cascade set, and its refusal names the item and those dependants.
    fn delete(&self, name: &str, reads: &mut Vec<StoredRead>) {
        let mut stored = key_fields(self.registry, name);
        let mut set = BTreeSet::from([name.to_owned()]);
        loop {
            let more: Vec<String> = self
                .item_references()
                .filter(|(kind, _, r)| {
                    r.on_delete == OnDelete::Cascade && set.contains(&r.target) && !set.contains(*kind)
                })
                .map(|(kind, _, _)| kind.to_owned())
                .collect();
            if more.is_empty() {
                break;
            }
            set.extend(more);
        }
        for (kind, attribute, reference) in self.item_references() {
            if set.contains(&reference.target) {
                match reference.on_delete {
                    OnDelete::Cascade | OnDelete::Clear => {
                        stored.insert((kind.to_owned(), attribute.to_owned()));
                    }
                    OnDelete::Restrict => stored.extend(self.dependant(kind, attribute)),
                }
            }
        }
        add(reads, &Trigger::Delete, &stored);
    }
}

fn add(reads: &mut Vec<StoredRead>, trigger: &Trigger, stored: &Stored) {
    reads.extend(stored.iter().map(|(c, f)| StoredRead::new(trigger.clone(), c, f)));
}

/// What the guards of each config type of `registry` read (spec p2/24 §1). An item's references
/// are known from the generated schemas, so these are the same for every tenant.
fn declared_reads(registry: &SystemCollectionRegistry) -> BTreeMap<String, Vec<StoredRead>> {
    let types = DeclaredTypes::new(registry);
    types
        .references
        .keys()
        .map(|name| {
            let mut reads = Vec::new();
            types.g1(name, &mut reads);
            types.key_writes(name, &mut reads);
            types.cycles(name, &mut reads);
            types.delete(name, &mut reads);
            (name.clone(), reads)
        })
        .collect()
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

/// G5 for a batch of writes (spec p2/41 R21): the first item of `written` with a required
/// reference that `graph`, the graph the whole batch leaves, leads back to it, and that
/// reference's error, as [`ReferenceGuard`]'s own G5 answers it for one write.
pub(crate) fn required_cycle(graph: &Graph, written: &BTreeSet<NodeId>) -> Option<(NodeId, FieldError)> {
    for node in written {
        let required = graph
            .edges()
            .iter()
            .filter(|e| &e.from == node && e.required && !e.platform);
        for edge in required {
            if let Some(path) = graph.required_path(&edge.to, node) {
                let mut cycle = vec![node.to_string()];
                cycle.extend(path.iter().map(ToString::to_string));
                let error = at(&edge.path, REFERENCE, format!("Reference cycle: {}", cycle.join(" → ")));
                return Some((node.clone(), error));
            }
        }
    }
    None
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
        let found = self
            .found(self.rows(&context), tx, &types, &mut cache, collection, after)
            .await?;
        let parts = cache.parts(tx, registry, collection, after).await?;
        let separator = collection.spec.natural_key_separator();
        let key = parts.as_ref().map(|p| p.join(separator));
        let mut errors = Vec::new();
        // G1.
        for f in &found {
            let Annotation::Ref {
                reference,
                value,
                scope,
                ..
            } = &f.annotation
            else {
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
            } else if reference.within_member.is_some() {
                // Kn-dev spec p3/07 C2: no member, no key to test; the member's own reference
                // answers for it.
                let Some(owner) = scope else {
                    continue;
                };
                format!("{owner}{}{value}", types.separator(&reference.target))
            } else {
                value.clone()
            };
            // A tenant target that is no config type but has a natural key (`users` by email,
            // kn-dev spec p3/11 C2) is no node of the graph: it is read by key, in an apply too.
            let keyed = || {
                registry
                    .get(&reference.target)
                    .filter(|target| !target.natural_key().is_empty())
            };
            let exists = if reference.platform {
                self.rows(&context).row(&reference.target, &target_key).is_some()
            } else if let Some(apply) = context.pipeline.apply()
                && types.collection(&reference.target).is_some()
            {
                // The apply's key map: no read per reference (spec p2/31 R33).
                (reference.target == kind && key.as_deref() == Some(target_key.as_str()))
                    || apply.id_of(&NodeId::new(&reference.target, &target_key)).is_some()
            } else if reference.target == kind && key.as_deref() == Some(target_key.as_str()) {
                true
            } else {
                match types.collection(&reference.target).or_else(keyed) {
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
                continue;
            }
            // Kn-dev spec p3/05 C12: a reference that names the credential types it accepts.
            if let Some(accepted) = &reference.credential_types {
                let target_type = if reference.platform {
                    self.rows(&context)
                        .row(&reference.target, &target_key)
                        .and_then(|row| row.get(CREDENTIAL_TYPE).and_then(Value::as_str).map(str::to_owned))
                } else {
                    match types.collection(&reference.target) {
                        Some(target) => cache
                            .find_by_key(tx, registry, target, &target_key)
                            .await?
                            .and_then(|row| row.get(CREDENTIAL_TYPE).and_then(Value::as_str).map(str::to_owned)),
                        None => None,
                    }
                };
                // A credential the same apply creates later is judged when it exists (its own
                // write), so only a known type that is not accepted refuses.
                if let Some(target_type) = target_type
                    && !accepted.contains(&target_type)
                {
                    errors.push(at(
                        &f.path,
                        REFERENCE,
                        format!(
                            "{} '{target_key}' has type {target_type}; this reference accepts {}",
                            reference.target,
                            accepted.join(", ")
                        ),
                    ));
                }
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
        // A shared row that becomes somebody's own (kn-dev spec p11/07 R2) is gone for whatever names
        // it, as one that is renamed is.
        let taken = before.is_some_and(|before| !crate::personal::is_personal(collection, before))
            && crate::personal::is_personal(collection, after);
        let renamed = old_key.is_some() && (old_key != key || taken);
        // A reset's batch judged G5 for this item against the graph the batch leaves (spec p2/41
        // R21), so the write does not read the whole tenant again.
        let judged = key
            .as_deref()
            .is_some_and(|key| context.pipeline.judged_cycles(&NodeId::new(kind, key)));
        let cycles_possible = !judged
            && types.may_close_required_cycle(kind)
            && found.iter().any(
                |f| matches!(&f.annotation, Annotation::Ref { reference, required: true, .. } if !reference.platform),
            );
        // An apply's plan judged G4 and G5 against the desired graph (spec p2/31 R16, R33).
        if !(renamed || cycles_possible) || key.is_none() || context.pipeline.apply().is_some() {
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
            let mut own = crate::graph::edges_of_item(&node, &keyed, &|t| types.separator(t), &form);
            own.extend(crate::graph::view_edges(&node, &form));
            own.extend(crate::graph::api_edges(&node, &form));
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

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        self.reads_of(collection, |trigger| *trigger != Trigger::Delete)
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
            // config item, and nothing restricts its delete (spec p2/22 P5). An apply's plan
            // judged it against the desired graph (spec p2/31 R19, R33).
            if *context.actor == DEFINITIONS
                || crate::personal::is_personal(context.collection, record)
                || context.pipeline.apply().is_some()
            {
                return Ok(());
            }
            let Some((snapshot, node, set)) = self.cascade(&context, tx, record).await? else {
                return Ok(());
            };
            let mut restricting = snapshot.graph.restricting(&set);
            restricting.retain(|edge| edge.on_delete != OnDelete::Clear);
            if restricting.is_empty() {
                Ok(())
            } else {
                Err(in_use(&node, &restricting, "; change or delete them first"))
            }
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        self.reads_of(collection, |trigger| *trigger == Trigger::Delete)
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
            let request = Request::platform(PlatformWriter::DEFINITIONS, context.correlation_id, None);
            let mut pending = Vec::new();
            // The members the plan listed, from the apply's map: no load per delete.
            if let Some(apply) = context.pipeline.apply() {
                let id = record
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|s| Uuid::parse_str(s).ok());
                let Some(root) = id.and_then(|id| apply.node_of(context.collection.name(), id)) else {
                    return Ok(pending);
                };
                for (member, id) in apply.cascade_of(&root) {
                    let Some(collection) = context.registry.get(&member.kind) else {
                        continue;
                    };
                    let written = context.pipeline.delete(tx, &request, collection, id, true).await?;
                    pending.extend(written.pending);
                }
                return Ok(pending);
            }
            let Some((snapshot, node, set)) = self.cascade(&context, tx, record).await? else {
                return Ok(Vec::new());
            };
            // Kn-dev spec p11/02 R5: what only pointed at the item stays, without it.
            for edge in snapshot.graph.restricting(&set) {
                let (Some(item), Some(collection)) =
                    (snapshot.items.get(&edge.from), context.registry.get(&edge.from.kind))
                else {
                    continue;
                };
                let body = Record::from_iter([(edge.path.trim_start_matches('/').to_owned(), Value::Null)]);
                let written = context.pipeline.update(tx, &request, collection, item.id, body).await?;
                pending.extend(written.pending);
            }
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
