//! The generator and the walker (spec p2/08 §6: Schema generation, Walker, `x-kn-env`,
//! Validator agrees).

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;

use core_model::protocol::META_SCHEMA_ID;
use core_model::{Collection, Field};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::json::{Resources, is_valid, validate as schema_validate};
use super::*;
use crate::testing::registry_of;
use crate::validate::{Lookups, Mode, validate};

fn core_types() -> Vec<(String, Value)> {
    let registry = registry_of(&[], Vec::new());
    registry
        .collections()
        .iter()
        .filter(|c| is_config_type(c))
        .map(|c| (c.name().to_owned(), config_type_schema(c, "core")))
        .collect()
}

fn schema_of(name: &str) -> Value {
    core_types().into_iter().find(|(n, _)| n == name).unwrap().1
}

/// The config types, each generated schema equal to the published file (`schemas/config/types/`), which
/// kn-core's `tests` writes under `KN_UPDATE_DOCS=1`.
#[test]
fn every_type_is_the_published_one() {
    let types = core_types();
    let mut names: Vec<&str> = types.iter().map(|(n, _)| n.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "activity-sources",
            "analytics-schemas",
            "apis",
            "approval-processes",
            "auth-methods",
            "calculation-kinds",
            "channel-providers",
            "collections",
            "components",
            "connected-apps",
            "connectors",
            "credential-types",
            "credentials",
            "currencies",
            "decision-tables",
            "document-assets",
            "document-templates",
            "egress-hosts",
            "erasure-reasons",
            "erasure-rules",
            "event-types",
            "field-types",
            "fields",
            "flow-tools",
            "flows",
            "form-templates",
            "global-picklists",
            "job-types",
            "lifecycles",
            "list-views",
            "llm-models",
            "llm-prompts",
            "llm-protocols",
            "llm-recordings",
            "member-quotas",
            "message-templates",
            "metrics",
            "node-quotas",
            "notification-categories",
            "notification-channels",
            "oidc-providers",
            "org-node-templates",
            "org-node-types",
            "permissions",
            "profile-field-permissions",
            "profile-object-permissions",
            "profile-system-permissions",
            "profiles",
            "reach-relations",
            "report-folders",
            "reports",
            "retention-policies",
            "scheduled-jobs",
            "seal-rules",
            "setting-values",
            "snapshot-specs",
            "trigger-types",
            "ui-hierarchies",
            "ui-menus",
            "ui-messages",
            "ui-record-actions",
            "ui-routes",
            "ui-setup-categories",
            "ui-slot-assignments",
            "ui-themes",
            "ui-view-templates",
            "ui-views",
            "validation-rules"
        ]
    );
    for (name, schema) in &types {
        let path = format!(
            "{}/../../../kn-protocol/schemas/config/types/{name}.v1.schema.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let published: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(&published == schema, "{name}: {path} is not the generated schema");
    }
}

/// Every generated schema is a `config-type-schema.v1` (P14) and compiles alone.
#[test]
fn every_type_is_valid_against_the_meta_schema() {
    let meta = core_model::protocol::schema(META_SCHEMA_ID).unwrap();
    let resources = Resources::new([&meta.document]);
    for (name, schema) in core_types() {
        let failures = schema_validate(&resources, META_SCHEMA_ID, &meta.document, &schema);
        assert!(failures.is_empty(), "{name}: {failures:?}");
    }
}

/// `required`: required fields without a default that are neither system-maintained nor
/// derived, in field order.
#[test]
fn required_excludes_defaults_and_system_maintained() {
    let collections = schema_of("collections");
    assert_eq!(
        collections["required"],
        json!(["name", "idPrefix"]),
        "currentVersion has a default and is system-maintained"
    );
    let fields = schema_of("fields");
    assert_eq!(fields["required"], json!(["collectionId", "name", "fieldType"]));
    assert_eq!(fields["properties"]["columnName"]["readOnly"], json!(true));
    for derived in ["referenceTarget", "relationshipType", "cascadeDelete", "indexed"] {
        assert_eq!(fields["properties"][derived]["x-kn-derived"], json!(true), "{derived}");
    }
    assert_eq!(
        fields["properties"]["collectionId"]["x-kn-ref"],
        json!({"type": "collections", "by": "id", "scope": "tenant", "onDelete": "cascade"})
    );
    assert_eq!(
        fields["properties"]["fieldType"]["x-kn-ref"],
        json!({"type": "field-types", "by": "key", "scope": "tenant", "onDelete": "restrict"})
    );
    let values = schema_of("setting-values");
    assert_eq!(
        values["properties"]["key"]["x-kn-ref"],
        json!({"type": "setting-definitions", "by": "key", "scope": "platform", "onDelete": "restrict"})
    );
    assert_eq!(
        values["properties"]["value"]["x-kn-schema-from"],
        json!({"ref": "key", "pointer": "/schema"})
    );
}

/// The two examples of kn-protocol's meta-schema are what the generator writes.
#[test]
fn meta_schema_examples_are_generated() {
    let meta = core_model::protocol::schema(META_SCHEMA_ID).unwrap();
    for example in meta.document["examples"].as_array().unwrap() {
        let name = example["x-kn-type"].as_str().unwrap();
        assert_eq!(&schema_of(name), example, "{name}");
    }
}

fn no_source(_: &Ref, _: &str, _: &str) -> Option<Value> {
    None
}

fn refs(found: &[Found]) -> Vec<(String, String, String)> {
    found
        .iter()
        .filter_map(|f| match &f.annotation {
            Annotation::Ref { reference, value, .. } => Some((f.path.clone(), reference.target.clone(), value.clone())),
            _ => None,
        })
        .collect()
}

/// `ui-routes.target`: a redirect's `ref` is a reference to a route, a component's points at the catalog.
#[test]
fn walker_follows_only_matching_branches() {
    let schema = schema_of("ui-routes");
    let route = |target: Value| {
        json!({"name": "core.a", "path": "/a", "area": "app", "chrome": "app", "target": target,
               "setupCategory": "data"})
    };
    let redirect = walk(
        &schema,
        &route(json!({"kind": "redirect", "ref": "core.b"})),
        &no_source,
    );
    assert_eq!(
        refs(&redirect),
        [
            (
                "/setupCategory".to_owned(),
                "ui-setup-categories".to_owned(),
                "data".to_owned()
            ),
            ("/target/ref".to_owned(), "ui-routes".to_owned(), "core.b".to_owned())
        ]
    );
    let component = walk(
        &schema,
        &route(json!({"kind": "component", "ref": "kn.list"})),
        &no_source,
    );
    assert_eq!(
        refs(&component),
        [
            (
                "/setupCategory".to_owned(),
                "ui-setup-categories".to_owned(),
                "data".to_owned()
            ),
            ("/target/ref".to_owned(), "components".to_owned(), "kn.list".to_owned())
        ]
    );
    // A value that fails its schema yields nothing below it.
    let broken = walk(&schema, &route(json!({"kind": "redirect"})), &no_source);
    assert_eq!(refs(&broken).len(), 1);
}

fn setting_schema(_: &Ref, key: &str, pointer: &str) -> Option<Value> {
    assert_eq!(pointer, "/schema");
    (key == "edge.cors.allowed-origin-patterns")
        .then(|| json!({"type": "array", "items": {"type": "string"}, "x-kn-env": true}))
}

/// `x-kn-schema-from`: the value is walked against the schema the sibling reference's row holds.
#[test]
fn walker_resolves_schema_from() {
    let schema = schema_of("setting-values");
    let item = json!({"scope": "tenant", "key": "edge.cors.allowed-origin-patterns", "value": ["https://a.test"]});
    let found = walk(&schema, &item, &setting_schema);
    assert!(
        found
            .iter()
            .any(|f| f.path == "/value" && matches!(f.annotation, Annotation::SchemaFrom(_)))
    );
    assert_eq!(
        refs(&found),
        [(
            "/key".to_owned(),
            "setting-definitions".to_owned(),
            "edge.cors.allowed-origin-patterns".to_owned()
        )]
    );
}

/// The edge's CORS origins definition marks its value environment-specific, and the walker
/// finds it through `x-kn-schema-from`.
#[test]
fn env_annotation_reaches_setting_values_through_schema_from() {
    let schema = schema_of("setting-values");
    let item = json!({"scope": "tenant", "key": "edge.cors.allowed-origin-patterns", "value": []});
    let found = walk(&schema, &item, &setting_schema);
    assert!(
        found
            .iter()
            .any(|f| f.path == "/value" && f.annotation == Annotation::Env)
    );
    let other = json!({"scope": "tenant", "key": "ui.theme.default", "value": "dark"});
    assert!(
        !walk(&schema, &other, &setting_schema)
            .iter()
            .any(|f| f.annotation == Annotation::Env)
    );
}

/// Lookups that find nothing taken and every reference.
struct Open;

impl Lookups for Open {
    fn unique_taken<'a>(
        &'a mut self,
        _: &'a Collection,
        _: &'a Field,
        _: &'a Value,
        _: Option<Uuid>,
    ) -> BoxFuture<'a, Result<bool, sqlx::Error>> {
        async { Ok(false) }.boxed()
    }

    fn reference_exists<'a>(&'a mut self, _: &'a str, _: Uuid) -> BoxFuture<'a, Result<Option<bool>, sqlx::Error>> {
        async { Ok(Some(true)) }.boxed()
    }
}

/// A value of the wrong JSON type for `property`.
fn wrong_type(property: &Value) -> Option<Value> {
    match property.get("type")?.as_str()? {
        "string" => Some(json!(true)),
        "integer" | "number" => Some(json!("not a number")),
        "boolean" => Some(json!({"x": 1})),
        _ => None,
    }
}

/// Bodies breaking one constraint of one property each, from the schema alone.
fn violations(property: &Value) -> Vec<(&'static str, Value)> {
    let mut out = Vec::new();
    if let Some(v) = wrong_type(property) {
        out.push(("type", v));
    }
    if let Some(n) = property.get("maxLength").and_then(Value::as_u64) {
        out.push(("maxLength", json!("x".repeat(usize::try_from(n).unwrap() + 1))));
    }
    if let Some(n) = property.get("minLength").and_then(Value::as_u64).filter(|n| *n > 0) {
        out.push(("minLength", json!("x".repeat(usize::try_from(n).unwrap() - 1))));
    }
    if property.get("enum").is_some() {
        out.push(("enum", json!("not-one-of-the-values")));
    }
    if property.get("pattern").is_some() {
        out.push(("pattern", json!(" ")));
    }
    if let Some(n) = property.get("minimum").and_then(Value::as_i64) {
        out.push(("minimum", json!(i128::from(n) - 1)));
    }
    if let Some(n) = property.get("maximum").and_then(Value::as_i64) {
        out.push(("maximum", json!(i128::from(n) + 1)));
    }
    out
}

/// The validator and the schema agree: every constraint the schema states of a plain property
/// is refused by the pipeline's validator at that property, for every Phase 1 type.
#[tokio::test]
async fn validator_agrees_with_schema() {
    let registry = registry_of(&[], Vec::new());
    let mut checked = 0;
    for collection in registry.collections().iter().filter(|c| is_config_type(c)) {
        let schema = config_type_schema(collection, "core");
        let resources = Resources::new([&schema]);
        let id = schema["$id"].as_str().unwrap();
        for (name, property) in schema["properties"].as_object().unwrap() {
            if property.get("x-kn-ref").is_some() || property.get("readOnly").is_some() {
                continue;
            }
            for (constraint, value) in violations(property) {
                let mut body = Map::new();
                body.insert(name.clone(), value.clone());
                // The schema refuses it at the property.
                let failures = schema_validate(&resources, id, &schema, &Value::Object(body.clone()));
                if !failures.iter().any(|f| f.path == format!("/{name}")) {
                    continue; // e.g. a pattern " " happens to match
                }
                let errors = validate(collection, &body, Mode::Update, None, &mut Open)
                    .await
                    .unwrap();
                assert!(
                    errors.iter().any(|e| e.field.as_deref() == Some(name)),
                    "{}.{name} {constraint} {value}: {errors:?}",
                    collection.name()
                );
                checked += 1;
            }
        }
        let required: BTreeSet<&str> = schema["required"]
            .as_array()
            .map(|r| r.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let errors = validate(collection, &Map::new(), Mode::Create, None, &mut Open)
            .await
            .unwrap();
        for name in required {
            assert!(
                errors.iter().any(|e| e.field.as_deref() == Some(name)),
                "{}.{name} required: {errors:?}",
                collection.name()
            );
            checked += 1;
        }
    }
    assert!(checked > 50, "{checked}");
    // An item form a schema accepts: the walker's base case.
    let schema = schema_of("ui-setup-categories");
    let resources = Resources::new([&schema]);
    assert!(is_valid(
        &resources,
        schema["$id"].as_str().unwrap(),
        &schema,
        &json!({"name": "data", "displayName": "Data", "group": "core"})
    ));
}

// ---- Spec p2/10: every collection's schema ------------------------------------------------

/// kn-protocol's `collection-type-schema.v1`, read in place through `kn-core/schemas`.
const COLLECTION_TYPE_SCHEMA: &str = include_str!("../../../../schemas/metadata/collection-type-schema.v1.schema.json");

/// The schema `collection-definitions` serves for system collection `collection` (spec p2/10
/// K1, K3): a config type's is its config type schema, any other system collection's has no
/// `$id` and no package.
fn served_schema(collection: &Collection) -> Value {
    if is_config_type(collection) {
        config_type_schema(collection, "core")
    } else {
        collection_schema(collection, None)
    }
}

/// Spec p2/10 K4: every system collection's schema is a `collection-type-schema.v1`.
#[test]
fn every_collection_schema_is_a_collection_type_schema() {
    let config_meta = core_model::protocol::schema(META_SCHEMA_ID).unwrap();
    let meta: Value = serde_json::from_str(COLLECTION_TYPE_SCHEMA).unwrap();
    let id = meta["$id"].as_str().unwrap().to_owned();
    let resources = Resources::new([&config_meta.document, &meta]);
    let registry = registry_of(&[], Vec::new());
    let mut checked = 0;
    for collection in registry.collections() {
        if collection.origin == core_model::Origin::Platform {
            continue;
        }
        let schema = served_schema(collection);
        let failures = schema_validate(&resources, &id, &meta, &schema);
        assert!(failures.is_empty(), "{}: {failures:?}", collection.name());
        assert_eq!(schema["x-kn-type"], json!(collection.name()));
        let properties = schema["properties"].as_object().unwrap();
        for audit in core_model::spec::AUDIT_FIELDS {
            assert!(!properties.contains_key(audit), "{}: {audit}", collection.name());
        }
        checked += 1;
    }
    assert!(checked > 8, "the config types and the other system collections");
}

/// Spec p2/10 K2: a tenant's own collection's schema has no `$id`, no package, no natural key
/// and no audit property; a lookup is an `x-kn-ref` `by: "id"`; required fields are `required`.
#[test]
fn user_collection_schema() {
    let registry = registry_of(&[], Vec::new());
    let spec: core_model::CollectionSpec = serde_json::from_value(json!({
        "name": "acc_invoices",
        "displayName": "Invoices",
        "table": "acc_invoices",
        "kind": "data",
        "fields": [
            {"name": "title", "type": "STRING", "required": true},
            {"name": "amount", "type": "DOUBLE"},
            {"name": "account", "type": "LOOKUP", "required": true, "reference": {"collection": "acc_accounts"}}
        ]
    }))
    .unwrap();
    let collection = registry.resolve_user(&spec).unwrap();
    let schema = collection_schema(&collection, None);
    for absent in ["$id", "x-kn-package", "x-kn-natural-key", "x-kn-natural-key-separator"] {
        assert!(schema.get(absent).is_none(), "{absent}: {schema}");
    }
    assert_eq!(schema["x-kn-type"], json!("acc_invoices"));
    let properties = schema["properties"].as_object().unwrap();
    let names: Vec<&str> = properties.keys().map(String::as_str).collect();
    assert_eq!(
        names.iter().copied().collect::<BTreeSet<_>>(),
        // Kn-dev spec p9/03 R16: every user collection's `orgNode`.
        // Kn-dev spec p10/08 R36: and `erasedAt`.
        BTreeSet::from(["account", "amount", "erasedAt", "orgNode", "title"])
    );
    assert_eq!(
        properties["account"]["x-kn-ref"],
        json!({"type": "acc_accounts", "by": "id", "scope": "tenant", "onDelete": "restrict"})
    );
    assert_eq!(schema["required"], json!(["title", "account"]));
    let meta: Value = serde_json::from_str(COLLECTION_TYPE_SCHEMA).unwrap();
    let config_meta = core_model::protocol::schema(META_SCHEMA_ID).unwrap();
    let resources = Resources::new([&config_meta.document, &meta]);
    let failures = schema_validate(&resources, meta["$id"].as_str().unwrap(), &meta, &schema);
    assert!(failures.is_empty(), "{failures:?}");
}

/// Spec p2/10 K6: `schemaHash` is the canonical SHA-256, the same for the same schema and
/// different after a field is added.
#[test]
fn schema_hash_is_canonical_sha256() {
    let registry = registry_of(&[], Vec::new());
    let routes = registry.get("ui-routes").unwrap();
    let schema = served_schema(routes);
    let hash = schema_hash(&schema);
    assert_eq!(hash.len(), 64);
    assert!(hash.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
    assert_eq!(hash, schema_hash(&served_schema(routes)), "no change, same hash");
    let canonical = core_model::canonical::to_canonical_string(&schema);
    assert!(canonical.starts_with("{\"$defs\":{"), "compact, keys sorted");
    assert_eq!(hash, core_model::canonical::sha256_hex(canonical.as_bytes()));
    let mut changed = schema.clone();
    changed["properties"]["extra"] = json!({"type": "string"});
    assert_ne!(schema_hash(&changed), hash, "a field added");
}

/// Routes produce dependency edges to their component; the existing restrict guard prevents
/// removing a catalog entry while a route still names it (p2/09 C4/D5).
#[test]
fn route_targets_are_edges_to_components() {
    use crate::graph::{Graph, NodeId, edges_of};
    let route = NodeId::new("ui-routes", "core.app.records");
    let component = NodeId::new("components", "kn.record-list");
    let found = walk(
        &schema_of("ui-routes"),
        &json!({
            "name":"core.app.records", "path":"/app/:collection", "area":"app", "chrome":"app",
            "target":{"kind":"component", "ref":"kn.record-list"}
        }),
        &no_source,
    );
    let graph = Graph::new(
        [route.clone(), component.clone()],
        edges_of(&route, &found, &|_| ":".into()),
        &|_| false,
    );
    let blocked = graph.restricting(&BTreeSet::from([component]));
    assert_eq!(blocked.len(), 1);
    assert_eq!(blocked[0].from, route);
    assert_eq!(blocked[0].path, "/target/ref");
}

#[test]
fn component_field_schemas_embed_the_descriptor_contract() {
    let schema = schema_of("components");
    let resources = Resources::new([&schema]);
    let id = schema["$id"].as_str().unwrap();
    let record = core_model::package::core()
        .unwrap()
        .records_of("components")
        .unwrap()
        .records[0]
        .clone();
    assert!(is_valid(&resources, id, &schema, &Value::Object(record.clone())));
    let mut broken = record;
    broken.insert("placements".into(), json!(["invalid"]));
    assert!(!is_valid(&resources, id, &schema, &Value::Object(broken)));
}

/// Kn-dev spec p8/17 R1: `ui-views.definition` is a `$ref` to the embedded `view.v1`, so a reader
/// of the type reads the language: the action kinds, `invoke`'s flow launch input included.
#[test]
fn ui_views_definition_embeds_view_v1() {
    let schema = schema_of("ui-views");
    let reference = schema["properties"]["definition"]["$ref"].as_str().unwrap();
    assert_eq!(
        reference,
        "https://schemas.kelta.io/kn-protocol/schemas/ui/view.v1.schema.json"
    );
    // The `$ref` resolves to the embedded copy, which carries that `$id`.
    let view = &schema["$defs"]["view.v1"];
    assert_eq!(view["$id"], json!(reference));
    assert!(view["$defs"]["flowLaunchInput"].is_object());
    let text = view.to_string();
    for kind in [
        "navigate",
        "setState",
        "openDialog",
        "closeDialog",
        "submitForm",
        "toast",
        "invoke",
    ] {
        assert!(text.contains(&format!("\"{kind}\"")), "{kind}");
    }
    // Descriptive: the stored, valid corpus definition still validates through the type schema.
    let resources = Resources::new([&schema]);
    let id = schema["$id"].as_str().unwrap();
    let corpus: Value = serde_json::from_str(include_str!("../../../../schemas/ui/view-corpus.v1.json")).unwrap();
    let valid = corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["schemaValid"] == json!(true))
        .unwrap();
    let item = json!({"name": "acme.home", "displayName": "Home", "active": true, "published": false,
        "area": "app", "formFactor": "standard", "offeredToAgents": false, "definition": valid["definition"]});
    assert!(is_valid(&resources, id, &schema, &item));
}
