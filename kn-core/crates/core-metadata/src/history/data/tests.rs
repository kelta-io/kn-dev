#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use core_model::{Collection, CollectionIdentity};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::*;
use crate::testing::registry_of;

const GADGETS: &str = r#"{
  "name": "gadgets",
  "displayName": "Gadgets",
  "table": "gadgets",
  "kind": "data",
  "naturalKey": ["title"],
  "fields": [
    {"name": "title", "type": "STRING"},
    {"name": "note", "type": "STRING"},
    {"name": "price", "type": "PRICED"},
    {"name": "roll", "type": "INTEGER"}
  ]
}"#;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

/// A tracked user collection with `roll` as a stored platform-derived field.
fn gadgets() -> Collection {
    // The catalog has no entry with a companion since p10/03 (MONEY is one value), so the test
    // adds one: the history keys of a companion column are still a generic mechanism.
    let mut types: Value =
        serde_json::from_str(include_str!("../../../../../metadata/system/records/field-types.json")).unwrap();
    types["records"].as_array_mut().unwrap().push(json!({
        "key": "PRICED", "displayName": "Priced", "storageType": "decimal",
        "storageConfig": {"precision": 18, "scale": 2},
        "companions": [{"suffix": "currency_code", "displayName": "Currency Code", "storageType": "string"}],
        "renderer": "number", "search": "none", "active": true
    }));
    let types = types.to_string();
    let registry = registry_of(
        &[
            ("collections/gadgets.json", GADGETS),
            ("records/field-types.json", &types),
        ],
        Vec::new(),
    );
    let mut gadgets = registry.get("gadgets").unwrap().clone();
    let fields: BTreeMap<String, Uuid> = gadgets
        .fields
        .iter()
        .filter(|f| f.companion_of.is_none())
        .enumerate()
        .map(|(n, f)| (f.name().to_owned(), id(n as u128 + 1)))
        .collect();
    gadgets.identity = Some(CollectionIdentity {
        id: id(100),
        track_history: true,
        fields,
    });
    gadgets
        .fields
        .iter_mut()
        .find(|f| f.name() == "roll")
        .unwrap()
        .entry
        .platform_derived = true;
    gadgets
}

fn key(collection: &Collection, name: &str) -> String {
    collection.identity.as_ref().unwrap().fields[name].to_string()
}

fn record(value: Value) -> Record {
    value.as_object().unwrap().clone()
}

fn version(change_type: &str, snapshot: Map<String, Value>, changed: Vec<String>) -> Version {
    Version {
        id: id(1),
        changed_via: None,
        collection_id: id(100),
        record_id: id(200),
        version_number: 1,
        change_type: change_type.to_owned(),
        change_source: "API".to_owned(),
        changed_by: Some(id(300)),
        changed_fields: changed,
        snapshot,
        created_at: "2026-11-06T00:00:00.000000Z".to_owned(),
        field_ids: None,
        changed_by_hidden: false,
        module_changes: Vec::new(),
        apply_id: None,
        flow_run: None,
        approval_request: None,
        bulk_job: None,
    }
}

fn everything(_: &str) -> bool {
    true
}

/// C3: fields by id, a companion by `<parent id>#<suffix>`; `id` and derived values stay out.
#[test]
fn a_snapshot_is_keyed_by_field_identity() {
    let c = gadgets();
    let stored = record(json!({
        "id": "x", "title": "t", "price": 1, "price_currency_code": "USD", "roll": 9,
        "updatedBy": "u",
    }));
    let snapshot = snapshot(&c, &stored);
    assert_eq!(snapshot[&key(&c, "title")], json!("t"));
    assert_eq!(snapshot[&format!("{}#currency_code", key(&c, "price"))], json!("USD"));
    assert_eq!(snapshot[&key(&c, "updatedBy")], json!("u"));
    assert!(!snapshot.contains_key(&key(&c, "roll")));
    assert!(!snapshot.values().any(|v| v == "x"));
}

/// R3: on create the non-null user fields; on update the ones that differ; audit keys never.
#[test]
fn changed_keys_leave_out_audit_and_derived_fields() {
    let c = gadgets();
    let before = record(json!({"title": "a", "note": null, "roll": 1, "updatedAt": "1"}));
    let after = record(json!({"title": "b", "note": null, "roll": 2, "updatedAt": "2"}));
    assert_eq!(updated_keys(&c, &before, &after, &[]), vec![key(&c, "title")]);
    assert_eq!(created_keys(&c, &after, &[]), vec![key(&c, "title")]);
    let only_derived = record(json!({"title": "a", "note": null, "roll": 2, "updatedAt": "2"}));
    assert!(updated_keys(&c, &before, &only_derived, &[]).is_empty());
}

/// R13, Read step 4: only a key of a current field answers, and two fields claiming one name
/// leave it unanswered.
#[test]
fn unknown_inactive_or_ambiguous_keys_are_dropped() {
    let mut c = gadgets();
    let mut stored = Map::new();
    stored.insert(key(&c, "title"), json!("t"));
    stored.insert(id(999).to_string(), json!("a deleted field's value"));
    stored.insert("note".into(), json!("a name is no key"));
    stored.insert(format!("{}#nothing", key(&c, "price")), json!("no such companion"));
    let projected = project_snapshot(&c, &everything, stored.clone());
    assert_eq!(projected, Map::from_iter([("title".to_owned(), json!("t"))]));

    let twin = c.fields.iter().find(|f| f.name() == "title").unwrap().clone();
    c.fields.push(twin);
    assert!(project_snapshot(&c, &everything, stored).is_empty());
}

/// C3: a companion follows its parent's visibility, in the snapshot and in `changedFields`.
#[test]
fn companion_follows_its_parent() {
    let c = gadgets();
    let code = format!("{}#currency_code", key(&c, "price"));
    let snapshot = Map::from_iter([(code.clone(), json!("USD"))]);
    let mut shown = version("UPDATED", snapshot.clone(), vec![code.clone()]);
    project(&c, &everything, &mut shown);
    assert_eq!(shown.snapshot["price_currency_code"], json!("USD"));
    assert_eq!(shown.changed_fields, vec!["price_currency_code"]);

    let mut hidden = version("UPDATED", snapshot, vec![code]);
    project(&c, &|name| name != "price", &mut hidden);
    assert!(hidden.snapshot.is_empty());
    assert!(hidden.changed_fields.is_empty());
}

/// R12: the snapshot and `changedFields` lose a field the reader may not read now.
#[test]
fn a_hidden_field_leaves_both_outputs() {
    let c = gadgets();
    let note = key(&c, "note");
    let mut v = version("UPDATED", Map::from_iter([(note.clone(), json!("secret"))]), vec![note]);
    project(&c, &|name| name != "note", &mut v);
    assert!(v.snapshot.is_empty());
    assert!(v.changed_fields.is_empty());
}

/// Design → Protected fields: a protected field has no value, even if a row holds one.
#[test]
fn a_server_only_key_shows_nowhere() {
    let mut c = gadgets();
    c.fields
        .iter_mut()
        .find(|f| f.name() == "note")
        .unwrap()
        .spec
        .server_only = true;
    let note = key(&c, "note");
    let mut v = version("UPDATED", Map::from_iter([(note.clone(), json!("secret"))]), vec![note]);
    project(&c, &everything, &mut v);
    assert!(v.snapshot.is_empty());
    assert!(v.changed_fields.is_empty());
    let stored = record(json!({"note": "secret"}));
    assert!(snapshot(&c, &stored).is_empty());
    assert!(created_keys(&c, &stored, &[]).is_empty());
}

/// C10: `changedBy` and the time follow `updatedBy` and `updatedAt`.
#[test]
fn an_update_follows_updated_by_and_updated_at() {
    let c = gadgets();
    let mut v = version("UPDATED", Map::new(), Vec::new());
    project(&c, &|name| name != "updatedBy" && name != "updatedAt", &mut v);
    assert!(v.changed_by.is_none());
    assert!(v.changed_by_hidden);
    assert!(v.created_at.is_empty());
    let mut hidden_creator = version("UPDATED", Map::new(), Vec::new());
    project(&c, &|name| name != "createdBy", &mut hidden_creator);
    assert!(!hidden_creator.changed_by_hidden);
}

/// C10: on version 1 they follow `createdBy` and `createdAt`, and its `updatedBy` and `updatedAt`
/// hold the same facts, so they go too.
#[test]
fn hidden_created_at_drops_updated_at_from_version_1() {
    let c = gadgets();
    let snapshot = Map::from_iter([
        (key(&c, "updatedBy"), json!("creator")),
        (key(&c, "updatedAt"), json!("then")),
    ]);
    let mut v = version("CREATED", snapshot, Vec::new());
    project(&c, &|name| name != "createdBy" && name != "createdAt", &mut v);
    assert!(v.changed_by_hidden);
    assert!(v.created_at.is_empty());
    assert!(v.snapshot.is_empty());
}

/// Read step 5: the diff sees only what both projections kept; a key one side lacks is no change.
#[test]
fn diff_is_computed_after_projection() {
    let c = gadgets();
    let side = |title: &str, note: &str| {
        let snapshot = Map::from_iter([(key(&c, "title"), json!(title)), (key(&c, "note"), json!(note))]);
        project_snapshot(&c, &|name| name != "note", snapshot)
    };
    let changes = diff(&c, &side("a", "x"), &side("b", "y"));
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].field, "title");
    let lacking = Map::from_iter([("note".to_owned(), json!("n"))]);
    assert!(diff(&c, &lacking, &side("b", "y")).is_empty());
}

/// Kn-dev spec p9/12 R44, D19: the record's node is stored under `orgNode` for the purge, and is
/// never a changed field nor served in a projected snapshot.
#[test]
fn the_node_is_stored_but_never_reported() {
    let c = gadgets();
    let node = id(900).to_string();
    let stored = record(json!({"title": "t", "orgNode": node}));
    let kept = snapshot(&c, &stored);
    assert_eq!(kept[ORG_NODE_KEY], json!(node));
    assert_eq!(created_keys(&c, &stored, &[]), vec![key(&c, "title")]);
    let moved = record(json!({"title": "t", "orgNode": id(901).to_string()}));
    assert!(updated_keys(&c, &stored, &moved, &[]).is_empty());
    let mut v = version("CREATED", kept, vec![key(&c, "title")]);
    project(&c, &everything, &mut v);
    assert!(!v.snapshot.contains_key(ORG_NODE_KEY), "{:?}", v.snapshot);
    assert_eq!(v.changed_fields, ["title"]);
}
