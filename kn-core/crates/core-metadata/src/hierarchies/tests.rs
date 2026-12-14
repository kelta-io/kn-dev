#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;

fn row(levels: Value) -> Record {
    json!({"name": "work", "displayName": "Work", "levels": levels})
        .as_object()
        .unwrap()
        .clone()
}

fn pointers(errors: &[FieldError]) -> Vec<String> {
    errors.iter().map(FieldError::pointer).collect()
}

/// C1, C2: the schema's examples are valid rows.
#[test]
fn examples_are_valid() {
    let (schema, _) = core_model::protocol::schema_node(LEVELS_SCHEMA_ID).unwrap();
    for example in schema.document["examples"].as_array().unwrap() {
        assert_eq!(problems(&row(example.clone())), Vec::new(), "{example}");
    }
}

/// C2: a join chain, a read-model field or a status history is no member of a level.
#[test]
fn old_members_are_refused() {
    for member in [
        "joins",
        "from",
        "history",
        "record_label",
        "node_kind",
        "search_key",
        "parent_node",
    ] {
        let mut level = json!({"key": "a", "collection": "things", "label": "name"});
        level[member] = json!("x");
        assert!(!problems(&row(json!([level]))).is_empty(), "{member}");
    }
    assert!(!problems(&row(json!([]))).is_empty(), "a tree has a level");
}

/// C1: keys unique, the root without parent, every other level after its parent or recursive.
#[test]
fn level_order() {
    let errors = problems(&row(json!([
        {"key": "a", "collection": "as", "label": "name", "parent": {"level": "b", "field": "b"}},
        {"key": "b", "collection": "bs", "label": "name", "parent": {"level": "c", "field": "c"}},
        {"key": "c", "collection": "cs", "label": "name"},
        {"key": "a", "collection": "ds", "label": "name", "recursive": "up"}
    ])));
    assert_eq!(
        pointers(&errors),
        vec![
            "/data/attributes/levels/0/parent",
            "/data/attributes/levels/0/parent/level",
            "/data/attributes/levels/1/parent/level",
            "/data/attributes/levels/2/parent",
            "/data/attributes/levels/3/key",
        ]
    );
}

/// Kn-dev spec p8/18 R10, R11, R13 (and p9/13 R5's `orgNode`): kn-protocol
/// `ui/conformance/relative-value/tokens.json` through a level's filter, each refusal `invalidToken` at the value.
#[test]
fn level_tokens_follow_the_conformance_file() {
    let file: Value = serde_json::from_str(include_str!(
        "../../../../../kn-protocol/ui/conformance/relative-value/tokens.json"
    ))
    .unwrap();
    for case in file["cases"].as_array().unwrap() {
        let kind = match case["field"].as_str() {
            Some("DATE") => FieldKind::Date,
            Some("DATETIME") => FieldKind::DateTime,
            Some("USER") => FieldKind::UserLookup,
            Some("ORG_NODE") => FieldKind::OrgNodeLookup,
            Some("ORG_NODE_ID") => FieldKind::id_of("org-nodes"),
            Some("ID") => FieldKind::id_of("deals"),
            _ => FieldKind::Other,
        };
        let levels = json!([{"key": "a", "collection": "deals", "label": "name",
            "filter": [{"field": "f", "op": case["op"], "value": case["value"]}]}]);
        let errors = token_problems(levels.as_array().unwrap(), |collection, field| {
            assert_eq!((collection, field), ("deals", "f"));
            Some(kind)
        });
        if case["valid"] == json!(true) {
            assert_eq!(errors, Vec::new(), "{}", case["name"]);
        } else {
            assert_eq!(
                pointers(&errors),
                vec!["/data/attributes/levels/0/filter/0/value"],
                "{}",
                case["name"]
            );
            assert_eq!(errors[0].code(), "invalidToken", "{}", case["name"]);
        }
    }
}

/// Kn-dev spec p8/18 R13: a `$` string is a literal, the object form is a token, and a field the
/// tenant does not have is the level read's `400`, not judged here.
#[test]
fn a_dollar_string_is_a_literal_and_an_unknown_field_is_not_judged() {
    let levels = json!([{"key": "a", "collection": "deals", "label": "name", "filter": [
        {"field": "closesOn", "op": "gte", "value": "$today"},
        {"field": "closesOn", "op": "gte", "value": {"$today": "P0D"}},
        {"field": "status", "op": "eq", "value": {"$today": "P0D"}},
        {"field": "missing", "op": "eq", "value": {"$user": "id"}}
    ]}]);
    assert_eq!(problems(&row(levels.clone())), Vec::new());
    let errors = token_problems(levels.as_array().unwrap(), |_, field| match field {
        "closesOn" => Some(FieldKind::Date),
        "status" => Some(FieldKind::Other),
        _ => None,
    });
    assert_eq!(pointers(&errors), vec!["/data/attributes/levels/0/filter/2/value"]);
}

/// Kn-dev spec p9/13 R6: the seeded `core.org-tree` is a valid row, and its `top` level's
/// `{"$user": "orgNode"}` on `org-nodes`' `id` is a placement the token check admits; the same
/// token on another collection's `id` is `invalidToken`.
#[test]
fn seeded_org_tree_is_valid() {
    let file: Value =
        serde_json::from_str(include_str!("../../../../metadata/system/records/ui-hierarchies.json")).unwrap();
    let tree = file["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "core.org-tree")
        .unwrap();
    let record = tree.as_object().unwrap().clone();
    assert_eq!(problems(&record), Vec::new());
    let levels = tree["levels"].as_array().unwrap();
    let kind = |collection: &str, field: &str| (field == "id").then(|| FieldKind::id_of(collection));
    assert_eq!(token_problems(levels, kind), Vec::new());
    let mut elsewhere = levels.clone();
    elsewhere[0]["collection"] = json!("deals");
    assert_eq!(
        pointers(&token_problems(&elsewhere, kind)),
        ["/data/attributes/levels/0/filter/0/value"]
    );
}
