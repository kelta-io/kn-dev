//! `GET /api/collections/{name}/schema` (spec p1/07 → Schema endpoint contract, R23): today's
//! plain-JSON shape, active fields only, in field order, server-only fields left out. A user
//! collection's list starts with its four audit fields (C16). Spec p1/11 adds what the shell's
//! catalog blocks need in the same call (kn-protocol `collection-schema.v1`): the collection's
//! `readOnly` and `displayField`, and per field its label, `unique`, `immutable` and the
//! client-side checks of its `constraints`. Spec p2/08 C12 adds the collection's `kind` and
//! `tenancy` (a user collection: `data`, `tenant`). Spec p2/05: `unique` includes the field type's own
//! `unique`; companions are columns, not fields, so the list leaves them out.
//!
//! Spec p2/10 K1: `schema`, the collection's JSON Schema written by spec p2/08's generator
//! ([`crate::schema::collection_schema`]; a config type's is its config type schema, K3), and
//! `schemaHash`, the SHA-256 of its canonical compact form. [`all`] is every active collection's,
//! sorted by name (K5).

use std::collections::{BTreeMap, BTreeSet};

use core_catalogs::FieldTypeCatalog;
use core_model::kernel::{COLLECTIONS, FIELDS};
use core_model::spec::{Kind, Tenancy};
use core_model::{Collection, Lifecycle, SystemCollectionRegistry};
use core_storage::definition::{self, UserCollection};
use serde_json::{Map, Value, json};

use crate::config::CORE_PACKAGE;
use crate::definitions::tenant_tx;
use crate::error::WriteError;
use crate::schema;
use crate::store::{self, Record, Tx};

/// `404` code of an unknown or inactive collection.
pub const COLLECTION_NOT_FOUND: &str = "COLLECTION_NOT_FOUND";

/// The `constraints` keys the client checks, and the name each has in the schema.
const CHECKS: [(&str, &str); 5] = [
    ("minLength", "minLength"),
    ("maxLength", "maxLength"),
    ("pattern", "pattern"),
    ("minValue", "minimum"),
    ("maxValue", "maximum"),
];

fn active(record: &Record) -> bool {
    record.get("active").and_then(Value::as_bool).unwrap_or(true)
}

/// The `collections` and `fields` collections of `registry`.
fn kernel(registry: &SystemCollectionRegistry) -> Result<(&Collection, &Collection), WriteError> {
    let collections = registry
        .get(COLLECTIONS)
        .ok_or_else(|| WriteError::Internal("no collections collection".into()))?;
    let fields = registry
        .get(FIELDS)
        .ok_or_else(|| WriteError::Internal("no fields collection".into()))?;
    Ok((collections, fields))
}

/// The field-type catalog the transaction's tenant resolves against (spec p2/05).
async fn catalog_of(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
) -> Result<Option<FieldTypeCatalog>, WriteError> {
    match tx.tenant() {
        Some(_) => Ok(Some(crate::fields::tenant_catalog(registry, tx).await?)),
        None => Ok(None),
    }
}

/// The attributes of collection `name`; `None` when no active collection has that name.
pub async fn schema(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    name: &str,
) -> Result<Option<Value>, WriteError> {
    Ok(get(tx, registry, name).await?.map(|definition| definition.attributes))
}

/// The active collection's schema and the metadata rows used to construct it.
pub async fn get(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    name: &str,
) -> Result<Option<Definition>, WriteError> {
    definition_where(tx, registry, name, active).await
}

/// The attributes of collection `name` whether or not it is active: what defining a collection
/// answers, since a definition may create it inactive. `None` only when no collection has that name.
pub async fn schema_of_defined(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    name: &str,
) -> Result<Option<Value>, WriteError> {
    Ok(definition_where(tx, registry, name, |_| true)
        .await?
        .map(|definition| definition.attributes))
}

/// One related list the parent collection opted into (kn-dev spec p8/23 R1, R3).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RelatedList {
    /// The child collection.
    pub collection: String,
    /// Its label: the entry's `label`, else the child collection's display name.
    pub display_name: String,
    /// The child's reference field.
    pub field: String,
    /// The entry's other members as stored (`label`, `columns`, `sortField`, `sortDirection`,
    /// `limit`, `edit`), served as written.
    pub options: Map<String, Value>,
}

/// The related lists of collection `name`: the entries of its `relatedLists`, in its order, whose
/// child is an active user collection and whose field is an active reference field of it (a
/// reverse reference the parent does not list is none, R3). The caller's access is core-authz's
/// to apply. Two reads: the parent's row, then the child collections at once.
pub async fn related_lists(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    name: &str,
) -> Result<Vec<RelatedList>, WriteError> {
    let (collections, fields) = kernel(registry)?;
    let parents = store::find_by(tx, collections, "name", &json!(name)).await?;
    let stored: Vec<Value> = parents
        .iter()
        .find(|row| active(row))
        .map(stored_lists)
        .unwrap_or_default();
    if stored.is_empty() {
        return Ok(Vec::new());
    }
    let rows = store::find_by(tx, fields, "referenceTarget", &json!(name)).await?;
    let ids: std::collections::BTreeSet<uuid::Uuid> = rows
        .iter()
        .filter(|row| references(row))
        .filter_map(|row| row.get("collectionId").and_then(Value::as_str))
        .filter_map(|id| uuid::Uuid::parse_str(id).ok())
        .collect();
    let ids: Vec<uuid::Uuid> = ids.into_iter().collect();
    let children: BTreeMap<String, Record> = store::find_ids(tx, collections, &ids)
        .await?
        .into_iter()
        .filter_map(|row| Some((row.get("id")?.as_str()?.to_owned(), row)))
        .collect();
    Ok(related_of(&stored, rows.iter(), |id| children.get(id)))
}

/// The `relatedLists` entries a `collections` row stores.
fn stored_lists(row: &Record) -> Vec<Value> {
    row.get("relatedLists")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Whether field row `row` is a related list's reference: active, a relationship, not
/// system-maintained.
fn references(row: &Record) -> bool {
    let flag = |key: &str| row.get(key).and_then(Value::as_bool).unwrap_or(false);
    active(row) && !flag("systemMaintained") && row.get("relationshipType").is_some_and(|v| !v.is_null())
}

/// The related lists of `stored` (the parent's `relatedLists`), each matched to one of the
/// reference rows `rows` (each targets the parent), the child of each found by its id with
/// `child`; an inactive or system child is none. In the parent's order (kn-dev spec p8/23 R3).
fn related_of<'a>(
    stored: &[Value],
    rows: impl Iterator<Item = &'a Record>,
    child: impl Fn(&str) -> Option<&'a Record>,
) -> Vec<RelatedList> {
    let candidates: Vec<RelatedList> = rows
        .filter(|row| references(row))
        .filter_map(|row| {
            let id = row.get("collectionId").and_then(Value::as_str)?;
            let child = child(id).filter(|child| active(child) && !is_system(child))?;
            Some(RelatedList {
                collection: name_of(child).to_owned(),
                display_name: child
                    .get("displayName")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| name_of(child))
                    .to_owned(),
                field: row.get("name").and_then(Value::as_str).unwrap_or_default().to_owned(),
                options: Map::new(),
            })
        })
        .collect();
    stored
        .iter()
        .filter_map(|entry| {
            let entry = entry.as_object()?;
            let collection = entry.get("collection")?.as_str()?;
            let field = entry.get("field")?.as_str()?;
            let mut list = candidates
                .iter()
                .find(|c| c.collection == collection && c.field == field)?
                .clone();
            if let Some(label) = entry.get("label").and_then(Value::as_str) {
                list.display_name = label.to_owned();
            }
            list.options = entry
                .iter()
                .filter(|(key, _)| !matches!(key.as_str(), "collection" | "field"))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            Some(list)
        })
        .collect()
}

async fn definition_where(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    name: &str,
    keep: fn(&Record) -> bool,
) -> Result<Option<Definition>, WriteError> {
    let (collections, fields) = kernel(registry)?;
    let Some(collection) = store::find_by(tx, collections, "name", &json!(name))
        .await?
        .into_iter()
        .find(keep)
    else {
        return Ok(None);
    };
    let id = collection.get("id").cloned().unwrap_or(Value::Null);
    let rows: Vec<Record> = store::find_by(tx, fields, "collectionId", &id).await?;
    let tenant_catalog = catalog_of(tx, registry).await?;
    let user = if is_system(&collection) {
        None
    } else {
        definition::load_by_name(tenant_tx(tx)?, name, false).await?
    };
    build(registry, tenant_catalog.as_ref(), &collection, rows, user.as_ref()).map(Some)
}

/// One collection's definition: its attributes, its `collections` row and its served `fields`
/// rows in field order (the order of the attributes' `fields`).
#[derive(Clone, Debug)]
pub struct Definition {
    /// The `collection-definitions` attributes (collection-schema.v1).
    pub attributes: Value,
    /// The `collections` row.
    pub collection: Record,
    /// The served `fields` rows, in field order.
    pub fields: Vec<Record>,
}

/// What one caller's view of a definition leaves out (spec p2/24 D2).
#[derive(Clone, Debug, Default)]
pub struct DefinitionView {
    /// Field names hidden from the caller.
    pub hidden: std::collections::BTreeSet<String>,
    /// Field names shown as `readOnly: true`.
    pub read_only: std::collections::BTreeSet<String>,
    /// The caller has no read on the collection: its client rules are not for them.
    pub unreadable: bool,
    /// Other collections the caller cannot read whole (kn-dev spec p8/16 R18): the names it may
    /// not read of each, `None` for one it may not read at all. A collection not listed is read
    /// whole.
    pub elsewhere: BTreeMap<String, Option<std::collections::BTreeSet<String>>>,
}

/// `value` without `hidden` names under any `properties` or in any `required` list, and without
/// the mapping of a picklist they control.
fn without_names(value: &mut Value, hidden: &std::collections::BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            if let Some(Value::Object(properties)) = map.get_mut("properties") {
                properties.retain(|name, _| !hidden.contains(name));
            }
            if let Some(Value::Array(required)) = map.get_mut("required") {
                required.retain(|name| name.as_str().is_none_or(|name| !hidden.contains(name)));
            }
            if let Some(Value::Object(dependency)) = map.get_mut("x-kn-picklist").and_then(|p| p.get_mut("dependency"))
                && dependency
                    .get("field")
                    .and_then(Value::as_str)
                    .is_some_and(|controller| hidden.contains(controller))
            {
                dependency.remove("mapping");
            }
            map.values_mut().for_each(|value| without_names(value, hidden));
        }
        Value::Array(items) => items.iter_mut().for_each(|value| without_names(value, hidden)),
        _ => {}
    }
}

/// Whether a client rule reads and points only at what the caller can see (spec p2/26 C7). A field
/// a computed source reads is covered: that field's own visibility follows its closure.
fn shows_rule(rule: &Value, hidden: &std::collections::BTreeSet<String>) -> bool {
    let reads = rule
        .get("errorConditionFormula")
        .and_then(Value::as_str)
        .and_then(crate::rules::field_refs);
    let points = rule.get("errorField").and_then(Value::as_str);
    reads.is_some_and(|reads| reads.is_disjoint(hidden)) && points.is_none_or(|field| !hidden.contains(field))
}

/// The `collection-definitions` attributes as `view` shows them: hidden names leave `fields`,
/// `schema` and its `required` list, a dependent picklist's mapping leaves with a hidden
/// controller, a field's `applicableWhen` leaves when it reads a hidden name (kn-dev spec p8/13), and `schemaHash` is computed over that view (p2/10).
pub fn project(attributes: &mut Value, view: &DefinitionView) {
    if let Some(Value::Array(rules)) = attributes.get_mut("validationRules") {
        rules.retain(|rule| !view.unreadable && shows_rule(rule, &view.hidden));
    }
    // Kn-dev spec p8/23 R9: the header shows only key fields the caller may read.
    if let Some(Value::Array(keys)) = attributes.get_mut("keyFields") {
        keys.retain(|key| key.as_str().is_some_and(|name| !view.hidden.contains(name)));
    }
    if let Some(Value::Array(fields)) = attributes.get_mut("fields") {
        let hidden = |field: &Value| {
            field
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| view.hidden.contains(name))
        };
        fields.retain(|field| !hidden(field));
        // Each reference field's target, for the lookups of a derivation.
        let targets: BTreeMap<String, String> = fields
            .iter()
            .filter_map(|field| {
                let name = field.get("name").and_then(Value::as_str)?;
                let target = field.pointer("/reference/target").and_then(Value::as_str)?;
                Some((name.to_owned(), target.to_owned()))
            })
            .collect();
        for field in fields.iter_mut() {
            let name = field.get("name").and_then(Value::as_str).unwrap_or_default().to_owned();
            let controller = field.pointer("/picklist/dependency/field").and_then(Value::as_str);
            if controller.is_some_and(|controller| view.hidden.contains(controller))
                && let Some(Value::Object(dependency)) = field.pointer_mut("/picklist/dependency")
            {
                dependency.remove("mapping");
            }
            // Kn-dev spec p8/13 R16: a condition is shown only to a caller who can read what it
            // reads; a computed source's own visibility covers its closure.
            let condition_hidden = field
                .get(crate::conditions::ATTRIBUTE)
                .and_then(Value::as_str)
                .is_some_and(|condition| {
                    crate::rules::field_refs(condition).is_none_or(|reads| !reads.is_disjoint(&view.hidden))
                });
            if condition_hidden && let Value::Object(field) = field {
                field.remove(crate::conditions::ATTRIBUTE);
            }
            // Kn-dev spec p8/16 R18: a derivation is shown only to a caller who can read every
            // source; another caller learns only whether the field takes a value.
            if derive_hidden(field, &targets, view)
                && let Some(derive) = field.get_mut(crate::derive::ATTRIBUTE)
            {
                let editable = derive.get("editable").and_then(Value::as_bool).unwrap_or(false);
                *derive = json!({"editable": editable});
            }
            // Kn-dev spec p8/14 R17: a display rule is shown only to a caller who can read what
            // it reads (as a condition, R16 of p8/13).
            hide_display_rules(field, &view.hidden);
            if view.read_only.contains(&name)
                && let Value::Object(field) = field
            {
                field.insert("readOnly".to_owned(), json!(true));
            }
        }
    }
    if let Some(schema) = attributes.get_mut("schema") {
        without_names(schema, &view.hidden);
        let hash = schema::schema_hash(schema);
        attributes["schemaHash"] = json!(hash);
    }
}

/// Leaves out each display rule of `field` that reads a `hidden` name or does not parse; a rule
/// list left empty goes, and so does a display left empty.
fn hide_display_rules(field: &mut Value, hidden: &BTreeSet<String>) {
    let Some(Value::Object(display)) = field.get_mut(crate::value_display::ATTRIBUTE) else {
        return;
    };
    if let Some(Value::Array(rules)) = display.get_mut("rules") {
        rules.retain(|rule| {
            rule.get("when")
                .and_then(Value::as_str)
                .and_then(crate::rules::field_refs)
                .is_some_and(|reads| reads.is_disjoint(hidden))
        });
        if rules.is_empty() {
            display.remove("rules");
        }
    }
    if display.is_empty()
        && let Value::Object(field) = field
    {
        field.remove(crate::value_display::ATTRIBUTE);
    }
}

/// A write-only input of a collection's create that no record stores (kn-dev spec p6/09 C18):
/// what its form needs to hold and send it. A record extension declares its own
/// (`core_api::extension::RecordExtension::served_inputs`); [`serve_inputs`] adds them to the
/// served definition. Nothing reads it back: no answer, history entry or event carries it.
#[derive(Clone, Copy, Debug)]
pub struct InputAttribute {
    /// The attribute's name in a create's `data.attributes`.
    pub name: &'static str,
    /// Its label.
    pub display_name: &'static str,
    /// What it takes.
    pub description: &'static str,
    /// A create needs it.
    pub required: bool,
}

/// `attributes` (a served `collection-definitions` resource's) with `inputs` added: each a
/// `fields` entry of type `JSON` with `writeOnly: true` (a form takes it, no read serves it) and a
/// `writeOnly` property in kn-protocol's property dialect (`config-type-schema.v1` `property`: a
/// `JSON` field's, so no `type`; `x-kn-order` after every served property), left out of
/// `schema.required` since no stored record holds it; the create route checks its shape.
/// `schemaHash` is computed again. An input named like a served field changes nothing, so a
/// field always wins. Run before [`project`], which hashes again over the caller's view.
pub fn serve_inputs(attributes: &mut Value, inputs: &[InputAttribute]) {
    if inputs.is_empty() {
        return;
    }
    let taken: std::collections::BTreeSet<String> = attributes
        .get("fields")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|field| field.get("name").and_then(Value::as_str).map(str::to_owned))
        .collect();
    let fresh = inputs.iter().filter(|input| !taken.contains(input.name));
    for input in fresh {
        if let Some(Value::Array(fields)) = attributes.get_mut("fields") {
            fields.push(json!({
                "name": input.name,
                "displayName": input.display_name,
                "type": "JSON",
                "required": input.required,
                "unique": false,
                "immutable": false,
                "isRelationship": false,
                "description": input.description,
                "systemMaintained": false,
                "writeOnly": true,
            }));
        }
        if let Some(Value::Object(properties)) = attributes.pointer_mut("/schema/properties") {
            let order = properties
                .values()
                .filter_map(|property| property.get("x-kn-order").and_then(Value::as_u64))
                .max()
                .map_or(0, |last| last + 1);
            properties.insert(
                input.name.to_owned(),
                json!({
                    "title": input.display_name,
                    "description": input.description,
                    "writeOnly": true,
                    "x-kn-order": order,
                    "x-kn-field-type": "JSON",
                }),
            );
        }
    }
    if let Some(schema) = attributes.get("schema") {
        let hash = schema::schema_hash(schema);
        attributes["schemaHash"] = json!(hash);
    }
}

/// Whether `field`'s derivation reads a source `view` hides (R18): a field of its own collection
/// its expression reads or a lookup's reference, or a lookup's field of the reference's target.
/// A reference whose target is not served, or an expression that does not parse, hides it.
fn derive_hidden(field: &Value, targets: &BTreeMap<String, String>, view: &DefinitionView) -> bool {
    let Some(derive) = field.get(crate::derive::ATTRIBUTE).filter(|d| !d.is_null()) else {
        return false;
    };
    let lookups = derive.get("lookups").and_then(Value::as_object);
    let Some(reads) = derive
        .get("expression")
        .and_then(Value::as_str)
        .and_then(crate::rules::field_refs)
    else {
        return true;
    };
    let named = |read: &String| lookups.is_some_and(|lookups| lookups.contains_key(read));
    if reads.iter().any(|read| !named(read) && view.hidden.contains(read)) {
        return true;
    }
    lookups.into_iter().flatten().any(|(_, lookup)| {
        let reference = lookup.get("reference").and_then(Value::as_str).unwrap_or_default();
        let target_field = lookup.get("field").and_then(Value::as_str).unwrap_or_default();
        if view.hidden.contains(reference) {
            return true;
        }
        match targets.get(reference) {
            None => true,
            Some(target) => match view.elsewhere.get(target) {
                None => false,
                Some(None) => true,
                Some(Some(hidden)) => hidden.contains(target_field),
            },
        }
    })
}

impl Definition {
    /// The collection's name.
    pub fn name(&self) -> &str {
        name_of(&self.collection)
    }
}

/// The rows the definitions it holds are built from, read once. Reading them is cheap; building
/// a definition (its schema, its hash, each field's operators) is not, so a caller that serves
/// part of the list builds only that part with [`Definitions::build`].
#[derive(Debug)]
pub struct Definitions {
    /// The active `collections` rows, by name (code point; spec p2/10 K5).
    rows: Vec<Record>,
    /// The `fields` rows of the loaded collections, by the id of their collection.
    by_collection: BTreeMap<String, Vec<Record>>,
    tenant_catalog: Option<FieldTypeCatalog>,
    users: BTreeMap<String, UserCollection>,
    /// The related lists of the loaded collections, by name.
    related: BTreeMap<String, Vec<RelatedList>>,
    /// The names whose rows were read; `None`: every one.
    loaded: Option<std::collections::BTreeSet<String>>,
}

impl Definitions {
    /// The names of the active collections, in order (code point; spec p2/10 K5).
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.rows.iter().map(name_of)
    }

    /// The definition of the active collection `name`; `None` when there is none. A name
    /// [`ActiveCollections::load`] did not read is an internal error, never a definition built
    /// without its fields.
    pub fn build(&self, registry: &SystemCollectionRegistry, name: &str) -> Result<Option<Definition>, WriteError> {
        let Ok(at) = self.rows.binary_search_by(|row| name_of(row).cmp(name)) else {
            return Ok(None);
        };
        if self.loaded.as_ref().is_some_and(|loaded| !loaded.contains(name)) {
            return Err(WriteError::Internal(format!("the definition of {name} was not read")));
        }
        let collection = &self.rows[at];
        let id = collection.get("id").and_then(Value::as_str).unwrap_or_default();
        let fields = self.by_collection.get(id).cloned().unwrap_or_default();
        build(
            registry,
            self.tenant_catalog.as_ref(),
            collection,
            fields,
            self.users.get(name),
        )
        .map(Some)
    }

    /// [`related_lists`] of a loaded `name`, from the rows already read.
    pub fn related_lists(&self, name: &str) -> Vec<RelatedList> {
        self.related.get(name).cloned().unwrap_or_default()
    }
}

/// The attributes of a definition that its `collections` row alone holds (kn-dev spec p8/37 R6).
pub const INDEX_ATTRIBUTES: [&str; 3] = ["name", "displayName", "systemCollection"];

/// The active collections of the transaction's tenant, sorted by name: what the definitions list
/// filters and pages on before it reads any field (one read).
#[derive(Debug)]
pub struct ActiveCollections {
    rows: Vec<Record>,
}

/// The active `collections` rows of the transaction's tenant, sorted by name.
pub async fn active_collections(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
) -> Result<ActiveCollections, WriteError> {
    let (collections, _) = kernel(registry)?;
    let mut rows: Vec<Record> = store::list(tx, collections).await?.into_iter().filter(active).collect();
    rows.sort_by(|a, b| name_of(a).cmp(name_of(b)));
    Ok(ActiveCollections { rows })
}

impl ActiveCollections {
    /// The names, in order (code point; spec p2/10 K5).
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.rows.iter().map(name_of)
    }

    /// The [`INDEX_ATTRIBUTES`] of the collection `name` as [`Definitions::build`] serves them,
    /// from its row alone (kn-dev spec p8/37 R6).
    pub fn index(&self, name: &str) -> Option<Map<String, Value>> {
        let at = self.rows.binary_search_by(|row| name_of(row).cmp(name)).ok()?;
        let row = &self.rows[at];
        Some(Map::from_iter([
            ("name".to_owned(), json!(name)),
            (
                "displayName".to_owned(),
                row.get("displayName").cloned().unwrap_or(Value::Null),
            ),
            ("systemCollection".to_owned(), json!(is_system(row))),
        ]))
    }

    /// The rows [`Definitions::build`] needs for `names` and nothing more: their fields, their
    /// user definitions and the fields that reference them (their related lists). A fixed number of
    /// reads, whatever the page size.
    pub async fn load(
        self,
        tx: &mut Tx<'_, '_>,
        registry: &SystemCollectionRegistry,
        names: &[String],
    ) -> Result<Definitions, WriteError> {
        let (_, fields) = kernel(registry)?;
        let wanted: std::collections::BTreeSet<String> = names.iter().cloned().collect();
        let page: Vec<&Record> = self.rows.iter().filter(|row| wanted.contains(name_of(row))).collect();
        let ids: Vec<Value> = page.iter().filter_map(|row| row.get("id").cloned()).collect();
        let mut by_collection: BTreeMap<String, Vec<Record>> = BTreeMap::new();
        for field in store::find_in(tx, fields, "collectionId", &ids).await? {
            if let Some(id) = field.get("collectionId").and_then(Value::as_str) {
                by_collection.entry(id.to_owned()).or_default().push(field);
            }
        }
        let user_ids: Vec<uuid::Uuid> = page
            .iter()
            .filter(|row| !is_system(row))
            .filter_map(|row| row.get("id").and_then(Value::as_str))
            .filter_map(|id| uuid::Uuid::parse_str(id).ok())
            .collect();
        let users = if user_ids.is_empty() {
            BTreeMap::new()
        } else {
            definition::load_selected(tenant_tx(tx)?, &user_ids)
                .await?
                .into_iter()
                .map(|c| (c.name.clone(), c))
                .collect()
        };
        let tenant_catalog = if page.is_empty() {
            None
        } else {
            catalog_of(tx, registry).await?
        };
        let targets: Vec<Value> = page.iter().map(|row| json!(name_of(row))).collect();
        let references = store::find_in(tx, fields, "referenceTarget", &targets).await?;
        let related = related_by_target(&self.rows, references.iter());
        Ok(Definitions {
            rows: self.rows,
            by_collection,
            tenant_catalog,
            users,
            related,
            loaded: Some(wanted),
        })
    }
}

/// The related lists of every target `references` name, the children found among `rows`.
fn related_by_target<'a>(
    rows: &'a [Record],
    references: impl Iterator<Item = &'a Record>,
) -> BTreeMap<String, Vec<RelatedList>> {
    let by_id: BTreeMap<&str, &Record> = rows
        .iter()
        .filter_map(|row| Some((row.get("id")?.as_str()?, row)))
        .collect();
    let by_name: BTreeMap<&str, &Record> = rows.iter().map(|row| (name_of(row), row)).collect();
    let mut by_target: BTreeMap<String, Vec<&Record>> = BTreeMap::new();
    for row in references {
        if let Some(target) = row.get("referenceTarget").and_then(Value::as_str) {
            by_target.entry(target.to_owned()).or_default().push(row);
        }
    }
    by_target
        .into_iter()
        .map(|(target, rows)| {
            let stored = by_name
                .get(target.as_str())
                .map(|row| stored_lists(row))
                .unwrap_or_default();
            let related = related_of(&stored, rows.into_iter(), |id| by_id.get(id).copied());
            (target, related)
        })
        .collect()
}

/// The rows of every active collection of the transaction's tenant, sorted by name. Four reads:
/// the collections, the fields, the field types and the user definitions.
pub async fn definitions(tx: &mut Tx<'_, '_>, registry: &SystemCollectionRegistry) -> Result<Definitions, WriteError> {
    let (collections, fields) = kernel(registry)?;
    let mut rows: Vec<Record> = store::list(tx, collections).await?.into_iter().filter(active).collect();
    rows.sort_by(|a, b| name_of(a).cmp(name_of(b)));
    let mut by_collection: BTreeMap<String, Vec<Record>> = BTreeMap::new();
    for field in store::list(tx, fields).await? {
        if let Some(id) = field.get("collectionId").and_then(Value::as_str) {
            by_collection.entry(id.to_owned()).or_default().push(field);
        }
    }
    let tenant_catalog = catalog_of(tx, registry).await?;
    let users: BTreeMap<String, UserCollection> = definition::load_all(tenant_tx(tx)?)
        .await?
        .into_iter()
        .map(|c| (c.name.clone(), c))
        .collect();
    let related = related_by_target(&rows, by_collection.values().flatten());
    Ok(Definitions {
        rows,
        by_collection,
        tenant_catalog,
        users,
        related,
        loaded: None,
    })
}

/// The attributes of every active collection of the transaction's tenant, sorted by name (code
/// point; spec p2/10 K5). A caller that serves part of them uses [`definitions`].
pub async fn all(tx: &mut Tx<'_, '_>, registry: &SystemCollectionRegistry) -> Result<Vec<Definition>, WriteError> {
    let read = definitions(tx, registry).await?;
    read.names()
        .map(str::to_owned)
        .collect::<Vec<_>>()
        .iter()
        .filter_map(|name| read.build(registry, name).transpose())
        .collect()
}

fn name_of(record: &Record) -> &str {
    record.get("name").and_then(Value::as_str).unwrap_or_default()
}

fn is_system(record: &Record) -> bool {
    record.get("systemCollection").and_then(Value::as_bool).unwrap_or(false)
}

/// The JSON Schema of collection `name` (spec p2/10 K1–K3): a system collection's from its
/// definition (a config type's is its config type schema), a user collection's from its
/// resolved definition `user`.
fn json_schema(
    registry: &SystemCollectionRegistry,
    name: &str,
    system: bool,
    user: Option<&UserCollection>,
) -> Result<Value, WriteError> {
    if system {
        let collection = registry
            .get(name)
            .ok_or_else(|| WriteError::Internal(format!("system collection {name} is not in the registry")))?;
        return Ok(if schema::is_config_type(collection) {
            schema::config_type_schema(collection, CORE_PACKAGE)
        } else {
            schema::collection_schema(collection, None)
        });
    }
    let user = user.ok_or_else(|| WriteError::Internal(format!("user collection {name} has no definition")))?;
    let collection = user
        .resolve(registry)
        .map_err(|problems| WriteError::Internal(format!("{name}: {}", problems.join("; "))))?;
    Ok(schema::collection_schema(&collection, None))
}

/// The active rules `user` sends to forms (spec p2/26 C7), in name order. [`project`] leaves out
/// what a caller may not read.
fn client_rules(user: Option<&UserCollection>) -> Vec<Value> {
    let rules = user.map_or(&[][..], |user| &user.rules);
    rules
        .iter()
        .filter(|rule| rule.enforce_on_client)
        .map(|rule| {
            let mut item = json!({
                "name": rule.name,
                "errorConditionFormula": rule.expression,
                "errorMessage": rule.message,
                "evaluateOn": rule.evaluate_on.as_str(),
                "severity": rule.severity.as_str(),
            });
            if let Some(field) = &rule.field {
                item["errorField"] = json!(field);
            }
            item
        })
        .collect()
}

/// The attributes of the active collection row `collection`, from its field rows `rows` (any
/// order, inactive ones included) and, for a user collection, its definition `user`.
fn build(
    registry: &SystemCollectionRegistry,
    tenant_catalog: Option<&FieldTypeCatalog>,
    collection: &Record,
    rows: Vec<Record>,
    user: Option<&UserCollection>,
) -> Result<Definition, WriteError> {
    let name = name_of(collection);
    let system = is_system(collection);
    let mut rows: Vec<Record> = rows.into_iter().filter(active).collect();
    // A system collection's flags come from its definition (the package writes no
    // `displayFieldId`); a user collection is never read-only, and its display field is the active
    // field its `displayFieldId` names.
    let definition = registry.get(name).filter(|_| system);
    let read_only = definition.is_some_and(|c| c.spec.read_only);
    // Spec p2/08 C12: a user collection holds tenant data.
    let kind = definition.map_or(Kind::Data, |c| c.spec.kind).as_str();
    let tenancy = serde_json::to_value(definition.map_or(Tenancy::Tenant, |c| c.spec.tenancy))
        .map_err(|e| WriteError::Internal(format!("tenancy: {e}")))?;
    let display_field = match definition {
        Some(c) => c.spec.display_field.clone().map(Value::String),
        None => collection
            .get("displayFieldId")
            .filter(|v| !v.is_null())
            .and_then(|target| {
                rows.iter()
                    .find(|r| r.get("id") == Some(target))
                    .and_then(|r| r.get("name").cloned())
            }),
    }
    .unwrap_or(Value::Null);
    let order = |r: &Record| r.get("fieldOrder").and_then(Value::as_i64).unwrap_or(i64::MAX);
    rows.sort_by(|a, b| {
        order(a).cmp(&order(b)).then_with(|| {
            a.get("name")
                .map(Value::to_string)
                .cmp(&b.get("name").map(Value::to_string))
        })
    });
    let server_only = |field: &str| {
        system
            && registry
                .get(name)
                .and_then(|c| c.field(field))
                .is_some_and(|f| f.spec.server_only)
    };
    // Spec p2/05: an entry's `unique` (an `EXTERNAL_ID` field) is a unique index too.
    let catalog = tenant_catalog.unwrap_or_else(|| registry.catalog());
    let mut out = Vec::new();
    let mut served = Vec::new();
    for row in &rows {
        let field_name = row.get("name").and_then(Value::as_str).unwrap_or_default();
        if server_only(field_name) {
            continue;
        }
        let relationship = row.get("relationshipType").filter(|v| !v.is_null());
        let flag = |key: &str| json!(row.get(key).and_then(Value::as_bool).unwrap_or(false));
        let mut field = Map::new();
        field.insert("name".into(), json!(field_name));
        field.insert(
            "displayName".into(),
            row.get("displayName").cloned().unwrap_or(Value::Null),
        );
        field.insert("type".into(), row.get("fieldType").cloned().unwrap_or(Value::Null));
        field.insert("required".into(), flag("required"));
        let entry_unique = row
            .get("fieldType")
            .and_then(Value::as_str)
            .and_then(|key| catalog.get(key))
            .is_some_and(|entry| entry.is_unique())
            && !crate::auto_number::scoped(row);
        field.insert(
            "unique".into(),
            json!(entry_unique || row.get("uniqueConstraint").and_then(Value::as_bool).unwrap_or(false)),
        );
        field.insert("immutable".into(), flag("immutable"));
        // Kn-dev spec p10/15 R28.
        field.insert("deprecated".into(), flag("deprecated"));
        field.insert("isRelationship".into(), json!(relationship.is_some()));
        field.insert(
            "description".into(),
            row.get("description").cloned().unwrap_or(Value::Null),
        );
        field.insert(
            "systemMaintained".into(),
            json!(row.get("systemMaintained").and_then(Value::as_bool).unwrap_or(false)),
        );
        if let Some(default) = row.get("defaultValue").filter(|v| !v.is_null()) {
            field.insert("default".into(), default.clone());
        }
        // Kn-dev spec p8/13 R16: the field's condition, which `project` leaves out for a reader of
        // the collection who cannot read a field it reads.
        if let Some(condition) = row
            .get(crate::conditions::ATTRIBUTE)
            .and_then(Value::as_str)
            .filter(|condition| !condition.trim().is_empty())
        {
            field.insert(crate::conditions::ATTRIBUTE.into(), json!(condition));
        }
        // Kn-dev spec p8/16 R18: the field's derivation, which `project` reduces to `editable`
        // for a caller who cannot read one of its sources; a non-editable one is the server's.
        if let Some(derive) = row.get(crate::derive::ATTRIBUTE).filter(|v| !v.is_null()) {
            if !derive.get("editable").and_then(Value::as_bool).unwrap_or(false) {
                field.insert("readOnly".into(), json!(true));
            }
            field.insert(crate::derive::ATTRIBUTE.into(), derive.clone());
        }
        // Kn-dev spec p8/14 R17: the field's display, as written; `project` leaves out a rule
        // that reads a field the caller cannot read.
        if let Some(display) = row
            .get(crate::value_display::ATTRIBUTE)
            .filter(|v| v.as_object().is_some_and(|d| !d.is_empty()))
        {
            field.insert(crate::value_display::ATTRIBUTE.into(), display.clone());
        }
        let entry = row
            .get("fieldType")
            .and_then(Value::as_str)
            .and_then(|key| catalog.get(key));
        let encrypted = row.get("encrypted").and_then(Value::as_bool).unwrap_or(false);
        let classification = row.get("classification").filter(|v| !v.is_null());
        if encrypted {
            field.insert("encrypted".into(), json!(true));
        }
        if let Some(classification) = classification {
            field.insert("classification".into(), classification.clone());
        }
        // Spec p2/21 R11: a secret is written, never read.
        if classification.and_then(Value::as_str) == Some("secret") {
            field.insert("writeOnly".into(), json!(true));
        }
        if encrypted {
            field.insert("operators".into(), json!([]));
        } else if let Some(entry) = entry {
            let operators: Vec<Value> = core_catalogs::filter::Operator::ALL.into_iter()
                .filter(|op| entry.storage_type.is_some_and(|storage| op.applies_to_field(storage, entry.storage_config.as_ref().is_some_and(|c| c.many), entry.codec)))
                .map(|op| json!({"name":op.as_str(),"operand":op.operand(entry.storage_config.as_ref().is_some_and(|c| c.many))})).collect();
            field.insert("operators".into(), json!(operators));
        }
        // Kn-dev spec p2/42 C4: a hierarchical self lookup takes the tree operators too.
        if row.get(crate::fields::HIERARCHICAL).and_then(Value::as_bool) == Some(true) {
            field.insert(crate::fields::HIERARCHICAL.into(), json!(true));
            if let Some(Value::Array(operators)) = field.get_mut("operators") {
                for op in [
                    core_catalogs::filter::Operator::AncestorsOf,
                    core_catalogs::filter::Operator::DescendantOf,
                ] {
                    operators.push(json!({"name": op.as_str(), "operand": op.operand(false)}));
                }
            }
        }
        if entry.is_some_and(|entry| entry.computed) {
            field.insert("computed".into(), json!(true));
            field.insert("readOnly".into(), json!(true));
            if let Some(formula) = user
                .and_then(|definition| definition.field(field_name))
                .and_then(|field| field.attributes.formula.as_ref())
            {
                field.insert("returnType".into(), json!(formula.return_type));
            } else if let Some(formula) = registry
                .get(name)
                .and_then(|collection| collection.field(field_name))
                .and_then(|field| field.spec.formula.as_ref())
            {
                field.insert("returnType".into(), json!(formula.return_type));
            }
        }
        if let Some(picklist) = user
            .and_then(|u| u.field(field_name))
            .and_then(|f| f.attributes.picklist.as_ref())
        {
            field.insert("picklist".into(), picklist.clone());
        }
        if let Some(user) = user {
            mark_bound(&mut field, field_name, &user.lifecycles);
        }
        let constraints = row.get("constraints").and_then(Value::as_object);
        if let Some(values) = constraints.and_then(|c| c.get("enumValues")).filter(|v| !v.is_null()) {
            field.insert("enum".into(), values.clone());
        }
        for (key, out_key) in CHECKS {
            if let Some(value) = constraints.and_then(|c| c.get(key)).filter(|v| !v.is_null()) {
                field.insert(out_key.into(), value.clone());
            }
        }
        if let Some(relationship) = relationship {
            field.insert(
                "reference".into(),
                json!({
                    "target": row.get("referenceTarget").cloned().unwrap_or(Value::Null),
                    "targetField": "id",
                    "relationshipType": relationship,
                    "relationshipName": row.get("relationshipName").cloned().unwrap_or(Value::Null),
                    "inverseName": row.get("inverseName").cloned().unwrap_or(Value::Null),
                }),
            );
        }
        out.push(Value::Object(field));
        served.push(row.clone());
    }
    // Kn-dev spec p8/14 R10: a system collection's from its definition, else the row's.
    let icon = definition
        .and_then(|c| c.spec.icon.clone())
        .map(Value::String)
        .or_else(|| collection.get("icon").filter(|v| v.is_string()).cloned())
        .unwrap_or(Value::Null);
    // Kn-dev spec p9/03 R13, R14: a system collection's from its definition, else the row's.
    let tree = match definition {
        Some(collection) => collection.tree,
        None if system => core_model::Tree::ROOT,
        None => crate::tree_scope::tree_of(collection),
    };
    let json_schema = json_schema(registry, name, system, user)?;
    let schema_hash = schema::schema_hash(&json_schema);
    let attributes = json!({
        "name": name,
        "displayName": collection.get("displayName").cloned().unwrap_or(Value::Null),
        "systemCollection": system,
        "readOnly": read_only,
        "icon": icon,
        // Kn-dev spec p10/09 R7.
        "idPrefix": collection.get("idPrefix").cloned().unwrap_or(Value::Null),
        // Kn-dev spec p10/15 R28: a flag, `false` when unset.
        "deprecated": collection.get("deprecated").and_then(Value::as_bool).unwrap_or(false),
        // Kn-dev spec p8/27 R10: a flag, `false` when unset (a system collection's always).
        "inNewMenu": collection.get("inNewMenu").and_then(Value::as_bool).unwrap_or(false),
        "displayField": display_field,
        "trackHistory": collection.get("trackHistory").and_then(Value::as_bool).unwrap_or(false),
        "kind": kind,
        "tenancy": tenancy,
        "treeScope": tree.scope.as_str(),
        "treeReads": tree.served_reads(),
        "rangeKeys": range_keys_served(collection, system),
        // Kn-dev spec p8/23 R8: as stored; core-authz keeps the names the caller may read.
        "keyFields": collection.get("keyFields").filter(|v| v.is_array()).cloned().unwrap_or_else(|| json!([])),
        // Kn-dev spec p8/25 R9.
        "composer": collection.get("composer").filter(|v| v.is_array()).cloned().unwrap_or_else(|| json!([])),
        "fields": out,
        "schema": json_schema,
        "schemaHash": schema_hash,
        "validationRules": client_rules(user),
    });
    Ok(Definition {
        attributes,
        collection: collection.clone(),
        fields: served,
    })
}

/// Kn-dev spec p8/31 R3a: a field a lifecycle binds is served with that lifecycle's name.
/// [`project`] keeps the member on every field it keeps.
fn mark_bound(field: &mut Map<String, Value>, name: &str, lifecycles: &[Lifecycle]) {
    if let Some(lifecycle) = lifecycles.iter().find(|lifecycle| lifecycle.field == name) {
        field.insert("lifecycle".into(), json!(lifecycle.name));
    }
}

/// Kn-dev spec p2/48 R1: the collection's range keys as `range-keys.v1` holds them, every `scope`
/// written out; `[]` on a system collection.
fn range_keys_served(collection: &Record, system: bool) -> Value {
    let items = if system {
        Vec::new()
    } else {
        crate::range_keys::items(collection).unwrap_or_default()
    };
    Value::Array(
        items
            .into_iter()
            .map(|i| json!({"key": i.key, "from": i.from, "to": i.to, "scope": i.scope.as_str()}))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn record(value: Value) -> Record {
        let Value::Object(map) = value else { panic!("an object") };
        map
    }

    const FILE: InputAttribute = InputAttribute {
        name: "file",
        display_name: "File",
        description: "The rows to write.",
        required: true,
    };

    fn served() -> Value {
        let schema = json!({"type": "object", "properties": {"status": {"type": "string", "x-kn-order": 0, "x-kn-field-type": "STRING"}}, "required": ["status"]});
        let hash = schema::schema_hash(&schema);
        json!({"name": "jobs", "fields": [{"name": "status", "type": "STRING"}],
            "schema": schema, "schemaHash": hash})
    }

    /// Kn-dev spec p6/09 C18: an extension's input is served as a write-only `JSON` field and a
    /// write-only schema property, never required of a stored record, and the hash follows.
    #[test]
    fn inputs_are_served_write_only() {
        let mut attributes = served();
        let before = attributes["schemaHash"].clone();
        serve_inputs(&mut attributes, &[FILE]);
        assert_eq!(
            attributes["fields"][1],
            json!({"name": "file", "displayName": "File", "type": "JSON", "required": true,
                "unique": false, "immutable": false, "isRelationship": false,
                "description": "The rows to write.", "systemMaintained": false, "writeOnly": true})
        );
        assert_eq!(
            attributes["schema"]["properties"]["file"],
            json!({"title": "File", "description": "The rows to write.", "writeOnly": true,
                "x-kn-order": 1, "x-kn-field-type": "JSON"}),
            "a JSON field's property, after the served ones"
        );
        assert_eq!(
            attributes["schema"]["required"],
            json!(["status"]),
            "no stored record holds it"
        );
        assert_ne!(attributes["schemaHash"], before);
        assert_eq!(
            attributes["schemaHash"],
            json!(schema::schema_hash(&attributes["schema"]))
        );
    }

    #[test]
    fn no_inputs_and_a_named_field_change_nothing() {
        let mut attributes = served();
        serve_inputs(&mut attributes, &[]);
        assert_eq!(attributes, served());
        let status = InputAttribute { name: "status", ..FILE };
        serve_inputs(&mut attributes, &[status]);
        assert_eq!(attributes, served(), "a field wins over an input of its name");
    }

    /// Kn-dev spec p8/31 R3a: a bound field names its lifecycle, another field none, and the
    /// caller's field filtering keeps the marker.
    #[test]
    fn bound_fields_are_marked() {
        let lifecycles = [Lifecycle {
            name: "quote-flow".to_owned(),
            field: "stage".to_owned(),
            initial_state: "draft".to_owned(),
            create_states: Vec::new(),
            states: Vec::new(),
            transitions: Vec::new(),
        }];
        let fields: Vec<Value> = ["stage", "title", "amount"]
            .into_iter()
            .map(|name| {
                let mut field = record(json!({"name": name}));
                mark_bound(&mut field, name, &lifecycles);
                Value::Object(field)
            })
            .collect();
        let mut attributes = json!({"fields": fields});
        let view = DefinitionView {
            hidden: ["amount".to_owned()].into(),
            read_only: ["stage".to_owned()].into(),
            ..Default::default()
        };
        project(&mut attributes, &view);
        assert_eq!(
            attributes["fields"],
            json!([
                {"name": "stage", "lifecycle": "quote-flow", "readOnly": true},
                {"name": "title"}
            ])
        );
    }

    /// The caller's view still applies after: `project` hashes over what it shows, input included.
    #[test]
    fn a_projected_view_keeps_the_input() {
        let mut attributes = served();
        serve_inputs(&mut attributes, &[FILE]);
        let view = DefinitionView {
            hidden: ["status".to_owned()].into(),
            ..DefinitionView::default()
        };
        project(&mut attributes, &view);
        assert_eq!(attributes["fields"].as_array().map(Vec::len), Some(1));
        assert_eq!(attributes["fields"][0]["name"], "file");
        assert!(attributes["schema"]["properties"].get("file").is_some());
        assert_eq!(
            attributes["schemaHash"],
            json!(schema::schema_hash(&attributes["schema"]))
        );
    }

    fn reference(id: &str, child: &str, field: &str, target: &str) -> Record {
        record(
            json!({"id": id, "collectionId": child, "name": field, "referenceTarget": target,
            "relationshipType": "LOOKUP", "active": true, "systemMaintained": false}),
        )
    }

    /// Kn-dev spec p8/23 R3: a related list is an entry of the parent's `relatedLists` that names an
    /// active, non-system relationship field of an active user collection; nothing else is.
    #[test]
    fn related_lists_are_the_parents_opted_in_entries_read_once() {
        let rows = vec![
            record(
                json!({"id": "1", "name": "tickets", "displayName": "Tickets", "relatedLists": [
                    {"collection": "replies", "field": "ticket", "label": "Answers", "columns": ["body"], "limit": 3},
                    {"collection": "notes", "field": "ticket"},
                    {"collection": "notes", "field": "missing"},
                    {"collection": "old", "field": "ticket"},
                    {"collection": "users", "field": "ticket"},
                    {"collection": "replies", "field": "createdBy"},
                    {"collection": "replies", "field": "label"},
                    {"collection": "replies", "field": "draft"}
                ]}),
            ),
            record(json!({"id": "2", "name": "replies", "displayName": "Replies"})),
            record(json!({"id": "3", "name": "notes"})),
            record(json!({"id": "4", "name": "old", "active": false})),
            record(json!({"id": "5", "name": "users", "systemCollection": true})),
        ];
        let mut inactive = reference("f4", "2", "draft", "tickets");
        inactive.insert("active".into(), json!(false));
        let mut audit = reference("f5", "2", "createdBy", "tickets");
        audit.insert("systemMaintained".into(), json!(true));
        let mut plain = reference("f6", "2", "label", "tickets");
        plain.insert("relationshipType".into(), Value::Null);
        let references = [
            reference("f1", "2", "ticket", "tickets"),
            reference("f2", "3", "ticket", "tickets"),
            reference("f3", "2", "parent", "tickets"),
            inactive,
            audit,
            plain,
            reference("f7", "4", "ticket", "tickets"),
            reference("f8", "5", "ticket", "tickets"),
            reference("f9", "9", "ticket", "tickets"),
            reference("f10", "1", "reply", "replies"),
        ];
        let related = related_by_target(&rows, references.iter());
        let tickets: Vec<(&str, &str, &str)> = related["tickets"]
            .iter()
            .map(|r| (r.collection.as_str(), r.display_name.as_str(), r.field.as_str()))
            .collect();
        // The parent's order and labels; an unlisted reverse reference (`replies.parent`), an
        // unknown, inactive or system-maintained field and an inactive or system child are none.
        assert_eq!(
            tickets,
            [("replies", "Answers", "ticket"), ("notes", "notes", "ticket")]
        );
        assert_eq!(related["tickets"][0].options["limit"], 3);
        assert_eq!(related["tickets"][0].options["columns"], json!(["body"]));
        assert_eq!(related["tickets"][0].options["label"], "Answers");
        assert!(related["replies"].is_empty());
        assert!(!related.contains_key("notes"));
    }

    /// Kn-dev spec p8/16 R18: a non-editable derived field is `readOnly` and never `required`;
    /// an editable one stays writable. A caller who cannot read a source gets only `editable`.
    #[test]
    fn non_editable_derived_is_read_only() {
        let registry = crate::testing::registry_with(crate::testing::TEST_FILES, Vec::new());
        let mut tools = registry.get("tools").unwrap().clone();
        for field in &mut tools.fields {
            match field.name() {
                "name" => {
                    field.derive = Some(core_model::DeriveSpec {
                        expression: "code".into(),
                        lookups: BTreeMap::new(),
                        editable: false,
                    });
                }
                "size" => {
                    field.derive = Some(core_model::DeriveSpec {
                        expression: "3".into(),
                        lookups: BTreeMap::new(),
                        editable: true,
                    });
                }
                _ => {}
            }
        }
        let schema = schema::collection_schema(&tools, None);
        assert_eq!(schema.pointer("/properties/name/readOnly"), Some(&json!(true)));
        assert_eq!(schema.pointer("/properties/size/readOnly"), None);
        let required = schema
            .get("required")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert!(!required.contains(&json!("name")), "{required:?}");

        let field = |name: &str, derive: Value| json!({"name": name, "derive": derive});
        let mut attributes = json!({"fields": [
            field("product", Value::Null),
            json!({"name": "product", "reference": {"target": "products"}}),
            field("net", json!({"expression": "price * qty", "editable": true,
                "lookups": {"price": {"reference": "product", "field": "listPrice"}}})),
            field("label", json!({"expression": "TEXT(qty)"})),
        ]});
        attributes["fields"].as_array_mut().unwrap().remove(0);
        let mut shown = attributes.clone();
        project(&mut shown, &DefinitionView::default());
        assert_eq!(shown, attributes);
        let hidden_qty = DefinitionView {
            hidden: ["qty".to_owned()].into(),
            ..DefinitionView::default()
        };
        let mut reduced = attributes.clone();
        project(&mut reduced, &hidden_qty);
        assert_eq!(reduced.pointer("/fields/1/derive"), Some(&json!({"editable": true})));
        assert_eq!(reduced.pointer("/fields/2/derive"), Some(&json!({"editable": false})));
        let hidden_price = DefinitionView {
            elsewhere: [("products".to_owned(), Some(["listPrice".to_owned()].into()))].into(),
            ..DefinitionView::default()
        };
        let mut reduced = attributes.clone();
        project(&mut reduced, &hidden_price);
        assert_eq!(reduced.pointer("/fields/1/derive"), Some(&json!({"editable": true})));
        assert_eq!(
            reduced.pointer("/fields/2/derive/expression"),
            Some(&json!("TEXT(qty)"))
        );
    }
}
