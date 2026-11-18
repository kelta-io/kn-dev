#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use core_metadata::config::NoPlatformRows;
use serde_json::json;

use super::*;
use crate::testing::{World, node, registry_with_a_sidecar};
use crate::tree::{Mode, hydrate};

/// The edge's kind of setting: its value differs per environment.
struct EnvDefinition;

impl PlatformRows for EnvDefinition {
    fn row(&self, resource: &str, key: &str) -> Option<Value> {
        (resource == "setting-definitions" && key == "site.origins")
            .then(|| json!({"key": key, "schema": {"type": "array", "x-kn-env": true}}))
    }
}

fn entry(kind: &str, content: Value) -> ItemEntry {
    ItemEntry {
        config_type: kind.to_owned(),
        content,
    }
}

fn picklist(name: &str) -> ItemEntry {
    entry(
        "global-picklists",
        json!({"name": name, "values": [], "restricted": false}),
    )
}

fn derived(world: &World, entries: &[ItemEntry], platform: &dyn PlatformRows) -> Result<Derived, PlanError> {
    derive(entries, "dev", &world.types, platform, &world.snapshot_with(platform))
}

fn problems(error: PlanError) -> (&'static str, Vec<String>) {
    match error {
        PlanError::Items { code, problems } => (code, problems.into_iter().map(|(p, _)| p).collect()),
        other => panic!("not an items refusal: {other:?}"),
    }
}

/// C2 with spec p2/20's path vectors: each vector's key, sent as an item's content, lands at the
/// vector's path; nothing the client sends names a path.
#[test]
fn path_and_key_from_content() {
    let world = World::new();
    let vectors: Value = serde_json::from_str(include_str!(
        "../../../../../schemas/config/20-export-codec-vectors.json"
    ))
    .unwrap();
    let paths = vectors["paths"].as_array().unwrap();
    assert!(!paths.is_empty());
    for vector in paths {
        let kind = vector["type"].as_str().unwrap();
        let key = vector["key"].as_str().unwrap();
        let content = json!({"name": key});
        let derived = derived(&world, &[entry(kind, content.clone())], &NoPlatformRows).unwrap();
        let listed: Vec<&str> = derived.received.paths().collect();
        assert_eq!(listed, vec![vector["path"].as_str().unwrap()], "{key}");
    }
}

/// C2: the derived tree is the authored tree a client would send with the same files.
#[test]
fn the_derived_tree_is_an_authored_merge_tree() {
    let world = World::new();
    let derived = derived(&world, &[picklist("colours")], &NoPlatformRows).unwrap();
    let desired = hydrate(
        &derived.received,
        "dev",
        Some(Mode::Merge),
        &world.types,
        &NoPlatformRows,
        &world.snapshot(),
    )
    .unwrap();
    assert_eq!(
        desired.items.keys().cloned().collect::<Vec<_>>(),
        vec![node("global-picklists", "colours")]
    );
    let files = vec![TreeFile {
        path: path::item("global-picklists", "colours").unwrap(),
        content: to_canonical_pretty(&json!({"name": "colours", "values": [], "restricted": false})),
    }];
    assert_eq!(derived.received.digest, receive(files).unwrap().digest);
}

/// C2: a literal at an `x-kn-env` position becomes a placeholder and an overlay entry, which
/// hydration restores: the value is this tenant's own.
#[test]
fn env_literal_becomes_placeholder_and_overlay() {
    let world = World::new();
    let origins = json!(["https://a.example.com"]);
    let content = json!({"scope": "tenant", "key": "site.origins", "value": origins});
    let derived = derived(&world, &[entry("setting-values", content)], &EnvDefinition).unwrap();
    let paths: Vec<&str> = derived.received.paths().collect();
    assert!(paths.contains(&path::environment("dev").unwrap().as_str()), "{paths:?}");
    let base = derived
        .received
        .files
        .iter()
        .find(|(_, f)| f.path.starts_with("setting-values/"))
        .map(|(_, f)| serde_json::from_str::<Value>(&f.content).unwrap())
        .unwrap();
    assert_eq!(base["value"], json!({"$knEnv": "/value"}));
    let desired = hydrate(
        &derived.received,
        "dev",
        Some(Mode::Merge),
        &world.types,
        &EnvDefinition,
        &world.snapshot_with(&EnvDefinition),
    )
    .unwrap();
    assert_eq!(
        desired.items[&node("setting-values", "tenant:site.origins")]["value"],
        origins
    );
}

/// C2: a placeholder at an annotated position is refused at its pointer; elsewhere it is literal.
#[test]
fn placeholder_at_annotated_position_refused() {
    let world = World::new();
    let content = json!({"scope": "tenant", "key": "site.origins", "value": {"$knEnv": "/value"}});
    let (code, pointers) = problems(derived(&world, &[entry("setting-values", content)], &EnvDefinition).unwrap_err());
    assert_eq!(code, "TREE_INVALID");
    assert_eq!(pointers, vec!["/data/attributes/items/0/content/value"]);

    let mut world = World::new();
    world.types = ConfigTypes::new(registry_with_a_sidecar());
    let content = json!({"name": "colours", "values": [], "restricted": false, "description": {"$knFile": "x"}});
    let (code, _) = problems(derived(&world, &[entry("global-picklists", content)], &NoPlatformRows).unwrap_err());
    assert_eq!(code, "TREE_INVALID");

    let literal = json!({"scope": "tenant", "key": "site.free", "value": {"$knEnv": "/value"}});
    assert!(derived(&World::new(), &[entry("setting-values", literal)], &NoPlatformRows).is_ok());
}

/// C2: two entries with one key are refused at the second.
#[test]
fn duplicate_key_at_second_entry() {
    let world = World::new();
    let (code, pointers) =
        problems(derived(&world, &[picklist("a"), picklist("b"), picklist("a")], &NoPlatformRows).unwrap_err());
    assert_eq!(code, "TREE_INVALID");
    assert_eq!(pointers, vec!["/data/attributes/items/2"]);
}

/// C2: an unknown type and a content that is not an object, each at its pointer.
#[test]
fn unknown_type_and_non_object_content() {
    let world = World::new();
    let entries = [
        entry("no-such-type", json!({"name": "x"})),
        entry("global-picklists", json!(["x"])),
    ];
    let (code, pointers) = problems(derived(&world, &entries, &NoPlatformRows).unwrap_err());
    assert_eq!(code, "TREE_INVALID");
    assert_eq!(
        pointers,
        vec![
            "/data/attributes/items/0/configType",
            "/data/attributes/items/1/content"
        ]
    );
}

/// A hydration refusal of a derived file moves to its item.
#[test]
fn relocated_file_problems_name_the_item() {
    let error = relocate(
        PlanError::TreeInvalid(vec![(1, "bad".into()), (3, "overlay".into())]),
        2,
    );
    let (_, pointers) = problems(error);
    assert_eq!(
        pointers,
        vec!["/data/attributes/items/1/content", "/data/attributes/items"]
    );
}

fn delete(kind: &str, key: &str) -> DeleteEntry {
    DeleteEntry {
        kind: kind.to_owned(),
        key: key.to_owned(),
    }
}

/// C3: a delete names an existing tenant item that no entry also writes.
#[test]
fn deletes_name_tenant_items() {
    let mut world = World::new();
    world.collection("accounts");
    world.collection("packaged");
    world.package("collections", "packaged", "core", false);
    let snapshot = world.snapshot();
    let none = BTreeMap::new();
    let named = deletes(&[delete("collections", "accounts")], &none, &world.types, &snapshot).unwrap();
    assert_eq!(
        named.into_iter().collect::<Vec<_>>(),
        vec![node("collections", "accounts")]
    );

    let (code, pointers) = problems(
        deletes(
            &[delete("collections", "absent"), delete("no-such-type", "x")],
            &none,
            &world.types,
            &snapshot,
        )
        .unwrap_err(),
    );
    assert_eq!(code, "TREE_INVALID");
    assert_eq!(
        pointers,
        vec!["/data/attributes/deletes/0", "/data/attributes/deletes/1"]
    );

    let written = written(
        &[entry("collections", json!({"name": "accounts", "displayName": "a"}))],
        &world.types,
    );
    let (code, _) =
        problems(deletes(&[delete("collections", "accounts")], &written, &world.types, &snapshot).unwrap_err());
    assert_eq!(code, "TREE_INVALID");

    let (code, pointers) =
        problems(deletes(&[delete("collections", "packaged")], &none, &world.types, &snapshot).unwrap_err());
    assert_eq!(code, "ITEM_NOT_WRITABLE");
    assert_eq!(pointers, vec!["/data/attributes/deletes/0"]);
}
