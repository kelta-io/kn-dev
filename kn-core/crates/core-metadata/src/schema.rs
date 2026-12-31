//! One JSON Schema per collection, generated from its definition (spec p2/08 → Schema
//! generation, The `x-kn-` vocabulary), and the walker that finds every reference, environment
//! value and `x-kn-schema-from` location of an item through it (→ The walker).
//!
//! [`collection_schema`] works for any collection: a config type's carries its `$id`, package
//! and natural key ([`config_type_schema`]); a tenant's own collection's has none (spec p2/10).
//! Nothing here names a collection: every annotation comes from a definition key.

pub mod json;

use std::collections::{BTreeMap, BTreeSet};

use core_catalogs::StorageType;
use core_model::protocol::{self, CONFIG_TYPES_BASE};
use core_model::{Collection, Field, Kind, OnDelete, Tenancy, Within};
use serde::Serialize;
use serde_json::{Map, Value, json};

use self::json::{Resources, escape};

/// `$schema` of every generated schema.
pub const DRAFT: &str = "https://json-schema.org/draft/2020-12/schema";

/// The major version of every Phase 1 and 2 type's schema (spec p2/08 → Publishing).
pub const VERSION: u32 = 1;

/// Whether `collection` is a config type: a system collection (kernel or package) of kind
/// `config` and tenancy `tenant`.
pub fn is_config_type(collection: &Collection) -> bool {
    matches!(
        collection.origin,
        core_model::Origin::Kernel | core_model::Origin::Package
    ) && collection.kind() == Kind::Config
        && collection.tenancy() == Tenancy::Tenant
}

/// The `$id` of core's config type `name`.
pub fn config_type_id(name: &str) -> String {
    format!("{CONFIG_TYPES_BASE}{name}.v{VERSION}.schema.json")
}

/// The schema of config type `collection`, defined by package `package` (`core`,
/// `module:<id>`).
pub fn config_type_schema(collection: &Collection, package: &str) -> Value {
    collection_schema(collection, Some((&config_type_id(collection.name()), package)))
}

/// The schema of any collection. `published`: the `$id` and package of a config type; `None`
/// for a tenant's own collection (no `$id`, no package; a natural key only when it has one).
pub fn collection_schema(collection: &Collection, published: Option<(&str, &str)>) -> Value {
    let spec = &collection.spec;
    let mut root = Map::new();
    root.insert("$schema".into(), json!(DRAFT));
    if let Some((id, _)) = published {
        root.insert("$id".into(), json!(id));
    }
    root.insert("title".into(), json!(spec.display_name));
    if let Some(description) = &spec.description {
        root.insert("description".into(), json!(description));
    }
    root.insert("type".into(), json!("object"));
    root.insert("additionalProperties".into(), json!(false));
    if spec.read_only {
        root.insert("readOnly".into(), json!(true));
    }
    let mut properties = Map::new();
    let mut required = Vec::new();
    let mut embedded = BTreeMap::new();
    let declared = collection.fields.iter().filter(|f| !f.audit);
    for (order, field) in declared.enumerate() {
        // A package server-only field is hidden; a tenant secret is listed write-only (spec p2/21 R11).
        if field.spec.server_only && !field.spec.encrypted {
            continue;
        }
        // Kn-dev spec p8/13 R8: a conditional field is required only while it applies.
        if field.required
            && field.applicable_when.is_none()
            && field.spec.default.is_none()
            && !field.spec.system_maintained
            && !field.spec.derived
            && field.derive.is_none()
        {
            required.push(json!(field.name()));
        }
        let mut value = property(collection, field, order, &mut embedded);
        mark_protection(field, &mut value);
        properties.insert(field.name().to_owned(), value);
    }
    if !required.is_empty() {
        root.insert("required".into(), Value::Array(required));
    }
    root.insert("properties".into(), Value::Object(properties));
    if !embedded.is_empty() {
        root.insert("$defs".into(), Value::Object(embedded.into_iter().collect()));
    }
    root.insert("x-kn-type".into(), json!(collection.name()));
    if let Some((_, package)) = published {
        root.insert("x-kn-package".into(), json!(package));
    }
    if let Some(key) = spec.natural_key_fields() {
        root.insert("x-kn-natural-key".into(), json!(key));
        root.insert("x-kn-natural-key-separator".into(), json!(spec.natural_key_separator()));
    }
    if let Some(display) = &spec.display_field {
        root.insert("x-kn-display-field".into(), json!(display));
    }
    if let Some(personal) = spec.user_field() {
        root.insert("x-kn-personal".into(), json!(personal));
    }
    if let Some(node) = &spec.node_field {
        root.insert("x-kn-node".into(), json!(node));
    }
    if spec.grants {
        root.insert("x-kn-grants".into(), json!(true));
    }
    Value::Object(root)
}

/// A field pattern as a JSON Schema `pattern`: field patterns match the whole value (spec p1/03
/// Q16), JSON Schema's match anywhere, so an unanchored one is anchored.
fn anchored(pattern: &str) -> String {
    if pattern.starts_with('^') && pattern.ends_with('$') {
        pattern.to_owned()
    } else {
        format!("^(?:{pattern})$")
    }
}

#[allow(clippy::cast_possible_truncation)]
fn number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9.0e15 {
        json!(n as i64)
    } else {
        json!(n)
    }
}

/// The `x-kn-ref` of a reference: always its four members, `within` when it applies.
fn reference(
    target: &str,
    by: &str,
    platform: bool,
    on_delete: OnDelete,
    within: Option<Within>,
    credential_types: Option<&[String]>,
) -> Value {
    let mut r = Map::new();
    r.insert("type".into(), json!(target));
    r.insert("by".into(), json!(by));
    r.insert("scope".into(), json!(if platform { "platform" } else { "tenant" }));
    r.insert("onDelete".into(), json!(on_delete.as_str()));
    if let Some(within) = within {
        r.insert("within".into(), json!(within));
    }
    if let Some(types) = credential_types {
        r.insert("credentialTypes".into(), json!(types));
    }
    Value::Object(r)
}

/// `field`'s protection on its schema (spec p2/21 R1, R11, R15): the logical type stays as it is.
fn mark_protection(field: &Field, property: &mut Value) {
    let Value::Object(p) = property else {
        return;
    };
    if let Some(classification) = field.spec.classification {
        p.insert("x-kn-classification".into(), json!(classification.as_str()));
    }
    if field.spec.encrypted {
        p.insert("x-kn-encrypted".into(), json!(true));
        p.insert("x-kn-operators".into(), json!([]));
        if field.spec.server_only {
            p.insert("writeOnly".into(), json!(true));
        }
    }
}

fn property(collection: &Collection, field: &Field, order: usize, embedded: &mut BTreeMap<String, Value>) -> Value {
    let spec = &field.spec;
    let rules = &field.rules;
    let mut p = Map::new();
    p.insert("title".into(), json!(spec.label()));
    if field.entry.is_defined_values() {
        let config = spec.type_config.as_ref();
        p.insert(
            "x-kn-defined-values".into(),
            json!({
                "select": config.and_then(|value| value.get("select")).cloned().unwrap_or_else(|| json!({})),
                "asOf": config.and_then(|value| value.get("asOf")),
            }),
        );
    }
    if let Some(picklist) = &spec.picklist {
        p.insert("x-kn-picklist".into(), picklist.clone());
    }
    if spec.picklist.is_some() {
        let operators: Vec<Value> = core_catalogs::filter::Operator::ALL
            .into_iter()
            .filter(|op| op.applies_to_field(field.storage(), field.config().many, field.entry.codec))
            .map(|op| json!({"name":op.as_str(),"operand":op.operand(field.config().many)}))
            .collect();
        p.insert("x-kn-operators".into(), json!(operators));
    }
    if let Some(description) = &spec.description {
        p.insert("description".into(), json!(description));
    }
    if let Some(formula) = &spec.formula {
        match formula.return_type {
            core_model::FormulaReturnType::Text => {
                p.insert("type".into(), json!(["string", "null"]));
            }
            core_model::FormulaReturnType::Boolean => {
                p.insert("type".into(), json!(["boolean", "null"]));
            }
            core_model::FormulaReturnType::Money => {
                p.insert("$ref".into(), json!("money.v1"));
                p.insert("x-kn-money".into(), json!(true));
            }
            core_model::FormulaReturnType::Number => {
                p.insert(
                    "anyOf".into(),
                    json!([
                        {"type":"number"},
                        {"type":"string","pattern":r"^-?(?:0|[1-9][0-9]*)(?:\.[0-9]*[1-9])?$"},
                        {"type":"null"}
                    ]),
                );
                p.insert("x-kn-numeric-string".into(), json!(true));
            }
        }
        p.insert("readOnly".into(), json!(true));
        p.insert("x-kn-computed".into(), json!(true));
        p.insert("x-kn-formula-return-type".into(), json!(formula.return_type));
        p.insert("x-kn-operators".into(), json!([]));
        p.insert("x-kn-order".into(), json!(order));
        p.insert("x-kn-field-type".into(), json!(spec.type_key));
        return Value::Object(p);
    }
    match field.storage() {
        StorageType::String | StorageType::Text if field.config().many => {
            p.insert("type".into(), json!("array"));
            let mut items = Map::new();
            items.insert("type".into(), json!("string"));
            string_rules(&mut items, rules);
            p.insert("items".into(), Value::Object(items));
        }
        StorageType::String | StorageType::Text => {
            p.insert("type".into(), json!("string"));
            string_rules(&mut p, rules);
        }
        StorageType::Integer => {
            let (low, high) = if field.config().bits == Some(64) {
                (i64::MIN, i64::MAX)
            } else {
                (i64::from(i32::MIN), i64::from(i32::MAX))
            };
            p.insert("type".into(), json!("integer"));
            #[allow(clippy::cast_precision_loss)]
            let min = rules.min_value.map_or(json!(low), |m| number(m.max(low as f64)));
            #[allow(clippy::cast_precision_loss)]
            let max = rules.max_value.map_or(json!(high), |m| number(m.min(high as f64)));
            p.insert("minimum".into(), min);
            p.insert("maximum".into(), max);
        }
        StorageType::Float | StorageType::Decimal => {
            p.insert("type".into(), json!("number"));
            if let Some(m) = rules.min_value {
                p.insert("minimum".into(), number(m));
            }
            if let Some(m) = rules.max_value {
                p.insert("maximum".into(), number(m));
            }
        }
        StorageType::Boolean => {
            p.insert("type".into(), json!("boolean"));
        }
        StorageType::Date => {
            p.insert("type".into(), json!("string"));
            p.insert("format".into(), json!("date"));
        }
        StorageType::Datetime => {
            p.insert("type".into(), json!("string"));
            p.insert("format".into(), json!("date-time"));
        }
        StorageType::Uuid | StorageType::Reference => {
            p.insert("type".into(), json!("string"));
        }
        StorageType::Money => {
            // Spec p10/03 R4: one object, `amount` a string, `currency` three capitals.
            p.insert("$ref".into(), json!("money.v1"));
            p.insert("x-kn-money".into(), json!(true));
        }
        StorageType::Vector => {
            p.insert("type".into(), json!("array"));
            p.insert("items".into(), json!({"type": "number"}));
        }
        StorageType::Json | StorageType::Bytes => {
            if let Some(id) = &spec.schema {
                p.insert("$ref".into(), json!(id));
                embed(id, embedded);
            }
            if let Some(from) = &spec.schema_from {
                p.insert(
                    "x-kn-schema-from".into(),
                    json!({"ref": from.field, "pointer": from.pointer}),
                );
            }
        }
    }
    if let Some(default) = &spec.default {
        p.insert("default".into(), default.clone());
    }
    if let Some(values) = &spec.enum_values {
        p.insert("enum".into(), json!(values));
    }
    p.insert("x-kn-order".into(), json!(order));
    p.insert("x-kn-field-type".into(), json!(spec.type_key));
    if let Some(target) = field.target() {
        p.insert(
            "x-kn-ref".into(),
            reference(target, "id", false, field.on_delete(), None, None),
        );
    } else if let Some(r) = field.key_reference() {
        p.insert(
            "x-kn-ref".into(),
            reference(
                r.target(),
                "key",
                r.resource.is_some(),
                field.on_delete(),
                r.within.clone(),
                r.credential_types.as_deref(),
            ),
        );
    }
    if collection.is_immutable(field.name()) {
        p.insert("x-kn-immutable".into(), json!(true));
    }
    if spec.unique {
        p.insert("x-kn-unique".into(), json!(true));
    }
    // Kn-dev spec p8/16 R18: a non-editable derived value is the server's.
    if spec.system_maintained || field.derive.as_ref().is_some_and(|derive| !derive.editable) {
        p.insert("readOnly".into(), json!(true));
    }
    if spec.derived {
        p.insert("x-kn-derived".into(), json!(true));
    }
    if spec.environment {
        p.insert("x-kn-env".into(), json!(true));
    }
    if spec.principal_email {
        p.insert("x-kn-principal-email".into(), json!(true));
    }
    if spec.icon {
        p.insert("x-kn-icon".into(), json!(true));
    }
    if let Some(widget) = &spec.widget {
        p.insert("x-kn-widget".into(), json!(widget));
    }
    if let Some(media) = &spec.media_type {
        p.insert("contentMediaType".into(), json!(media));
    }
    if let Some(sidecar) = &spec.sidecar {
        p.insert("x-kn-sidecar".into(), json!({"extension": sidecar.extension}));
    }
    if spec.replace_on_change {
        p.insert("x-kn-replace-on-change".into(), json!(true));
    }
    if spec.filled {
        p.insert("x-kn-filled".into(), json!(true));
    }
    if let Some(access) = spec.access.annotation() {
        p.insert("x-kn-access".into(), access);
    }
    Value::Object(p)
}

fn string_rules(p: &mut Map<String, Value>, rules: &core_catalogs::ValidationRules) {
    if let Some(n) = rules.min_length {
        p.insert("minLength".into(), json!(n));
    }
    if let Some(n) = rules.max_length {
        p.insert("maxLength".into(), json!(n));
    }
    if let Some(pattern) = &rules.pattern {
        p.insert("pattern".into(), json!(anchored(pattern)));
    }
}

/// Embeds kn-protocol schema `id` (and every kn-protocol schema it `$ref`s) under `$defs`,
/// keyed by file name, with its own `$id` (spec p2/08 → Self-contained). Its `$schema` and
/// `examples` are left out: the root names the dialect.
fn embed(id: &str, embedded: &mut BTreeMap<String, Value>) {
    let Some((schema, _)) = protocol::schema_node(id) else {
        return;
    };
    if embedded.contains_key(&schema.name) {
        return;
    }
    let mut document = schema.document.clone();
    if let Value::Object(map) = &mut document {
        map.remove("$schema");
        map.remove("examples");
    }
    let mut nested = Vec::new();
    refs_of(&document, &mut nested);
    embedded.insert(schema.name.clone(), document);
    for reference in nested {
        let uri = reference.split('#').next().unwrap_or_default();
        if !uri.is_empty() {
            embed(uri, embedded);
        }
    }
}

fn refs_of(node: &Value, out: &mut Vec<String>) {
    match node {
        Value::Object(map) => {
            if let Some(Value::String(r)) = map.get("$ref") {
                out.push(r.clone());
            }
            map.values().for_each(|v| refs_of(v, out));
        }
        Value::Array(items) => items.iter().for_each(|v| refs_of(v, out)),
        _ => {}
    }
}

/// The lower-case hex SHA-256 of a schema's canonical compact form (`schemaHash`).
pub fn schema_hash(schema: &Value) -> String {
    core_model::canonical::content_hash(schema)
}

// ---------------------------------------------------------------------------------------------
// The walker
// ---------------------------------------------------------------------------------------------

/// `x-kn-ref`: a reference annotation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Ref {
    /// The target type (a config type, or a platform resource when `platform`).
    #[serde(rename = "type")]
    pub target: String,
    /// Stored as the target's id (`true`) or its natural key.
    pub by_id: bool,
    /// The target is a platform row.
    pub platform: bool,
    /// What a delete of the target does.
    pub on_delete: OnDelete,
    /// `within: "self"`: the value is the last part of the target's key.
    pub within_self: bool,
    /// Scope through a reference attribute of the owning item (p2/15).
    pub within_attribute: Option<String>,
    /// `within: {member}` (kn-dev spec p3/07 C2): the first key part is the value of this sibling
    /// member, in the object that holds the reference (for an array item, the object that holds
    /// the array); the walk records it as the annotation's `scope`.
    pub within_member: Option<String>,
    /// The `credential-types` keys a referenced credential may have (kn-dev spec p3/05 C12).
    pub credential_types: Option<Vec<String>>,
}

impl Ref {
    pub(crate) fn parse(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        Some(Self {
            target: map.get("type")?.as_str()?.to_owned(),
            by_id: map.get("by")?.as_str()? == "id",
            platform: map.get("scope").and_then(Value::as_str) == Some("platform"),
            on_delete: match map.get("onDelete").and_then(Value::as_str) {
                Some("cascade") => OnDelete::Cascade,
                Some("clear") => OnDelete::Clear,
                _ => OnDelete::Restrict,
            },
            within_self: map.get("within").and_then(Value::as_str) == Some("self"),
            within_attribute: map
                .get("within")
                .and_then(|v| v.get("attribute"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            within_member: map
                .get("within")
                .and_then(|v| v.get("member"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            credential_types: map
                .get("credentialTypes")
                .and_then(Value::as_array)
                .map(|types| types.iter().filter_map(Value::as_str).map(str::to_owned).collect()),
        })
    }
}

/// Every `x-kn-ref` that `schema` (a generated type schema) declares, by the root attribute that
/// holds it, at any depth and through embedded schemas: what an item of the type may reference,
/// without reading an item. An `x-kn-schema-from` schema comes from a row, so it is not here.
pub(crate) fn declared_references(schema: &Value) -> Vec<(String, Ref)> {
    /// `node`, in the document `base`, and what its `$ref`s lead to.
    fn collect<'s>(node: &'s Value, base: &'s Value, seen: &mut BTreeSet<*const Value>, out: &mut Vec<Ref>) {
        match node {
            Value::Object(map) => {
                out.extend(map.get("x-kn-ref").and_then(Ref::parse));
                let target = map
                    .get("$ref")
                    .and_then(Value::as_str)
                    .and_then(|id| match id.strip_prefix('#') {
                        Some(pointer) => base.pointer(pointer).map(|node| (node, base)),
                        None => protocol::schema_node(id).map(|(root, node)| (node, &root.document)),
                    });
                if let Some((target, document)) = target
                    && seen.insert(target)
                {
                    collect(target, document, seen, out);
                }
                map.values().for_each(|value| collect(value, base, seen, out));
            }
            Value::Array(items) => items.iter().for_each(|value| collect(value, base, seen, out)),
            _ => {}
        }
    }
    let mut declared = Vec::new();
    for (attribute, property) in schema
        .get("properties")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let mut references = Vec::new();
        collect(property, schema, &mut BTreeSet::new(), &mut references);
        declared.extend(references.into_iter().map(|reference| (attribute.clone(), reference)));
    }
    declared
}

/// The root attributes of `schema` (a generated type schema) that hold an `x-kn-icon` value at any
/// depth, through embedded schemas (kn-dev spec p8/14 R4): what the icon check reads. Sorted: a
/// workspace build turns on serde_json's `preserve_order`, so `properties` has no fixed order.
pub fn icon_attributes(schema: &Value) -> Vec<String> {
    fn holds<'s>(node: &'s Value, base: &'s Value, seen: &mut BTreeSet<*const Value>) -> bool {
        match node {
            Value::Object(map) => {
                if map.get("x-kn-icon") == Some(&Value::Bool(true)) {
                    return true;
                }
                let target = map
                    .get("$ref")
                    .and_then(Value::as_str)
                    .and_then(|id| match id.split_once('#') {
                        Some(("", pointer)) => base.pointer(pointer).map(|node| (node, base)),
                        _ => protocol::schema_node(id).map(|(root, node)| (node, &root.document)),
                    });
                if let Some((target, document)) = target
                    && seen.insert(target)
                    && holds(target, document, seen)
                {
                    return true;
                }
                map.values().any(|value| holds(value, base, seen))
            }
            Value::Array(items) => items.iter().any(|value| holds(value, base, seen)),
            _ => false,
        }
    }
    schema
        .get("properties")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, property)| holds(property, schema, &mut BTreeSet::new()))
        .map(|(attribute, _)| attribute.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// `x-kn-schema-from`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaFrom {
    /// The sibling reference property.
    pub reference: String,
    /// The JSON pointer of the schema in the referenced row.
    pub pointer: String,
}

/// What an annotation says about the value at its path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Annotation {
    /// The value names an item (or a platform row).
    Ref {
        /// The reference.
        reference: Ref,
        /// The value as it is in the walked document (a string: a key or an id).
        value: String,
        /// Whether the reference is required: its property is required at every level from
        /// the item's root, and it is under no optional branch.
        required: bool,
        /// The property declares `x-kn-replace-on-change` (spec p2/31 R16).
        replace_on_change: bool,
        /// `within: {member}`: that member's value, when it holds a string (kn-dev spec p3/07 C2).
        scope: Option<String>,
    },
    /// The value is environment-specific.
    Env,
    /// The value validates against a schema found in another row.
    SchemaFrom(SchemaFrom),
    /// The string is a sidecar file of this extension in a config tree (spec p2/20).
    Sidecar(String),
    /// The value is a credential's binding property (`x-kn-secret-binding`, kn-dev spec p3/05
    /// C7): a change of it clears the credential's secret, so a plan marks it destructive. The
    /// property's `format` says how its values compare.
    SecretBinding {
        /// The property's `format` (`hostname`, `uri`), if any.
        format: Option<String>,
    },
    /// The string is a user's email (`x-kn-principal-email`, kn-dev spec p6/03 C11): a sandbox's
    /// copy rebinds it when it names no active user of the sandbox.
    PrincipalEmail,
    /// The string is an icon name (`x-kn-icon`, kn-dev spec p8/14 R4): a write refuses one that is
    /// not of the set.
    Icon(String),
}

/// One annotation and the JSON pointer of the value it applies to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// A JSON pointer into the walked item.
    pub path: String,
    /// The annotation.
    pub annotation: Annotation,
}

/// Finds the schema of an `x-kn-schema-from` location: the item's value of the sibling
/// reference, the reference, the pointer → the schema (`None`: not walked below).
pub type SchemaSource<'a> = dyn Fn(&Ref, &str, &str) -> Option<Value> + 'a;

/// Walks `value` (an item form) with `schema` (its type's), collecting every `x-kn-ref`,
/// `x-kn-env` and `x-kn-schema-from` annotation with the pointer of its value (spec p2/08 → The
/// walker). `source` resolves `x-kn-schema-from` schemas; their annotations are collected too.
pub fn walk(schema: &Value, value: &Value, source: &SchemaSource<'_>) -> Vec<Found> {
    walk_prepared(schema, value, source, Resources::new([schema]))
}

/// A fresh walk using a prepared immutable base; dynamically attached schemas stay local.
pub(crate) fn walk_prepared(
    schema: &Value,
    value: &Value,
    source: &SchemaSource<'_>,
    mut resources: Resources,
) -> Vec<Found> {
    let base = schema
        .get("$id")
        .and_then(Value::as_str)
        .unwrap_or("urn:kn:walked")
        .to_owned();
    if schema.get("$id").is_none() {
        let mut copy = schema.clone();
        if let Value::Object(map) = &mut copy {
            map.insert("$id".into(), json!(base));
        }
        resources.add(&copy);
    }
    let mut walker = Walker {
        resources,
        found: Vec::new(),
        source,
    };
    walker.visit(&base, schema, value, "", true, value, &BTreeSet::new());
    // By pointer: a schema's keyword order depends on serde_json's map (insertion order when a
    // crate in the build enables `preserve_order`), so the walk's order must not.
    let mut found = walker.found;
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

struct Walker<'s> {
    resources: Resources,
    found: Vec<Found>,
    source: &'s SchemaSource<'s>,
}

impl Walker<'_> {
    fn valid(&self, base: &str, schema: &Value, value: &Value) -> bool {
        json::is_valid(&self.resources, base, schema, value)
    }

    /// `item`: the object whose sibling properties an `x-kn-schema-from` names (the value's
    /// parent object; the item itself at the root).
    #[allow(clippy::too_many_arguments)]
    /// `inherited`: the property names the schemas already applied to this same value require
    /// (a `required` in the parent of an `allOf`, `if` branch or `$ref` covers the branch's
    /// properties).
    fn visit(
        &mut self,
        base: &str,
        schema: &Value,
        value: &Value,
        path: &str,
        required: bool,
        parent: &Value,
        inherited: &BTreeSet<String>,
    ) {
        let Some(map) = schema.as_object() else {
            return;
        };
        let mut needed = inherited.clone();
        if let Some(Value::Array(names)) = map.get("required") {
            needed.extend(names.iter().filter_map(Value::as_str).map(str::to_owned));
        }
        let none = BTreeSet::new();
        // A scalar that fails here yields nothing (spec p2/08 → The walker); a container is
        // walked, and each failing value below it stops there.
        if !value.is_object() && !value.is_array() && !self.valid(base, schema, value) {
            return;
        }
        let base_owned;
        let base = match map.get("$id").and_then(Value::as_str) {
            Some(id) => {
                base_owned = id.to_owned();
                base_owned.as_str()
            }
            None => base,
        };
        if let Some(Value::String(reference)) = map.get("$ref")
            && let Some((target_base, document)) = self.resources.resolve_document(base, reference)
            && let Some(target) = json::referenced(&document, reference)
        {
            self.visit(&target_base, target, value, path, required, parent, &needed);
        }
        if let (Some(r), Value::String(text)) = (map.get("x-kn-ref").and_then(Ref::parse), value) {
            let scope = r
                .within_member
                .as_deref()
                .and_then(|member| parent.get(member))
                .and_then(Value::as_str)
                .map(str::to_owned);
            self.found.push(Found {
                path: path.to_owned(),
                annotation: Annotation::Ref {
                    reference: r,
                    value: text.clone(),
                    required,
                    replace_on_change: map.get("x-kn-replace-on-change") == Some(&Value::Bool(true)),
                    scope,
                },
            });
        }
        if map.get("x-kn-secret-binding") == Some(&Value::Bool(true)) {
            self.found.push(Found {
                path: path.to_owned(),
                annotation: Annotation::SecretBinding {
                    format: map.get("format").and_then(Value::as_str).map(str::to_owned),
                },
            });
        }
        if map.get("x-kn-env") == Some(&Value::Bool(true)) {
            self.found.push(Found {
                path: path.to_owned(),
                annotation: Annotation::Env,
            });
        }
        if map.get("x-kn-principal-email") == Some(&Value::Bool(true)) && value.is_string() {
            self.found.push(Found {
                path: path.to_owned(),
                annotation: Annotation::PrincipalEmail,
            });
        }
        if let (Some(Value::Bool(true)), Value::String(name)) = (map.get("x-kn-icon"), value) {
            self.found.push(Found {
                path: path.to_owned(),
                annotation: Annotation::Icon(name.clone()),
            });
        }
        // A string, or an authored tree's placeholder for one (spec p2/31 R5): an actual null
        // stays in the item.
        let sidecar_value = value.is_string()
            || value
                .as_object()
                .is_some_and(|o| o.len() == 1 && o.get("$knFile").is_some_and(Value::is_string));
        if let (Some(extension), true) = (
            map.get("x-kn-sidecar")
                .and_then(|s| s.get("extension"))
                .and_then(Value::as_str),
            sidecar_value,
        ) {
            self.found.push(Found {
                path: path.to_owned(),
                annotation: Annotation::Sidecar(extension.to_owned()),
            });
        }
        if let Some(from) = map.get("x-kn-schema-from").and_then(Value::as_object) {
            let reference = from.get("ref").and_then(Value::as_str).unwrap_or_default().to_owned();
            let pointer = from
                .get("pointer")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            self.found.push(Found {
                path: path.to_owned(),
                annotation: Annotation::SchemaFrom(SchemaFrom {
                    reference: reference.clone(),
                    pointer: pointer.clone(),
                }),
            });
            self.schema_from(base, parent, &reference, &pointer, value, path, required);
        }
        if let Value::Object(object) = value {
            let properties = map.get("properties").and_then(Value::as_object);
            // Properties whose schema comes from a sibling reference go last, so the sibling's
            // annotation is known when they are walked.
            let mut children: Vec<(&String, &Value)> = object.iter().collect();
            children.sort_by_key(|(name, _)| {
                properties
                    .and_then(|p| p.get(name.as_str()))
                    .is_some_and(|s| s.get("x-kn-schema-from").is_some())
            });
            for (name, child) in children {
                let at = format!("{path}/{}", escape(name));
                let child_required = required && needed.contains(name.as_str());
                if let Some(s) = properties.and_then(|p| p.get(name)) {
                    self.visit(base, s, child, &at, child_required, value, &none);
                } else if let Some(additional) = map.get("additionalProperties").filter(|a| a.is_object()) {
                    self.visit(base, additional, child, &at, false, value, &none);
                }
            }
        }
        // Kn-dev spec p8/09 R6: a member name can be a reference too (a typed filter's field
        // names): `propertyNames` is walked with each name as a string at the member's pointer.
        if let (Value::Object(object), Some(names)) = (value, map.get("propertyNames").filter(|s| s.is_object())) {
            for name in object.keys() {
                let at = format!("{path}/{}", escape(name));
                self.visit(base, names, &Value::String(name.clone()), &at, false, value, &none);
            }
        }
        if let Value::Array(items) = value {
            let prefix = map.get("prefixItems").and_then(Value::as_array);
            // An item's siblings are the members of the object that holds the array.
            for (i, item) in items.iter().enumerate() {
                let at = format!("{path}/{i}");
                match prefix.and_then(|p| p.get(i)) {
                    Some(s) => self.visit(base, s, item, &at, false, parent, &none),
                    None => {
                        if let Some(s) = map.get("items") {
                            self.visit(base, s, item, &at, false, parent, &none);
                        }
                    }
                }
            }
        }
        if let Some(Value::Array(all)) = map.get("allOf") {
            for s in all {
                self.visit(base, s, value, path, required, parent, &needed);
            }
        }
        for keyword in ["anyOf", "oneOf"] {
            if let Some(Value::Array(branches)) = map.get(keyword) {
                for s in branches {
                    if self.valid(base, s, value) {
                        self.visit(base, s, value, path, false, parent, &none);
                    }
                }
            }
        }
        if let Some(condition) = map.get("if") {
            let branch = if self.valid(base, condition, value) {
                map.get("then")
            } else {
                map.get("else")
            };
            if let Some(s) = branch {
                // An `if` branch is chosen by the value itself, not optional: its references
                // keep the property's requiredness.
                self.visit(base, s, value, path, required, parent, &needed);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn schema_from(
        &mut self,
        _base: &str,
        parent: &Value,
        reference: &str,
        pointer: &str,
        value: &Value,
        path: &str,
        required: bool,
    ) {
        let Some(key) = parent.get(reference).and_then(Value::as_str) else {
            return;
        };
        // The sibling's own `x-kn-ref` (walked before this value) names the target type.
        let parent_path = path.rsplit_once('/').map_or("", |(p, _)| p);
        let sibling = format!("{parent_path}/{}", escape(reference));
        let Some(r) = self.found.iter().find_map(|f| match &f.annotation {
            Annotation::Ref { reference, .. } if f.path == sibling => Some(reference.clone()),
            _ => None,
        }) else {
            return;
        };
        let Some(mut schema) = (self.source)(&r, key, pointer) else {
            return;
        };
        let id = format!("urn:kn:schema-from:{}:{key}", r.target);
        if let Value::Object(map) = &mut schema {
            map.insert("$id".into(), json!(id));
        }
        self.resources.add(&schema);
        self.visit(&id, &schema, value, path, required, parent, &BTreeSet::new());
    }
}

#[cfg(test)]
mod tests;
