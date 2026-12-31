use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use super::{Kind, fill};
use crate::admission::{ServedCatalog, refusals};
use crate::check::DEFAULT_LIMITS;
use crate::record_view::{Body, default_record_view};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../");

fn read(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(format!("{DIR}{path}")).expect(path))
        .expect("json")
}

fn fixture() -> Value {
    read("kn-protocol/ui/conformance/template/shipped.json")
}

fn catalog() -> BTreeMap<String, Value> {
    fixture()["catalog"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            (
                entry["key"].as_str().unwrap_or_default().to_owned(),
                entry.clone(),
            )
        })
        .collect()
}

/// The seeded rows themselves, by name.
fn seeded() -> Vec<Value> {
    read("kn-core/metadata/system/records/ui-view-templates.json")["records"]
        .as_array()
        .expect("records")
        .clone()
}

fn kind_of(row: &Value) -> Kind {
    Kind::parse(row["kind"].as_str().expect("kind")).expect("a kind")
}

fn seeded_row(name: &str) -> Value {
    seeded()
        .into_iter()
        .find(|row| row["name"] == name)
        .expect(name)
}

fn collection(name: &str) -> Value {
    fixture()["collections"][name].clone()
}

fn field(name: &str, kind: &str) -> Value {
    json!({"name": name, "type": kind, "required": false})
}

fn template(nodes: Value) -> Value {
    json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": nodes})
}

fn node(id: &str, kind: &str, props: Value, slots: Value) -> Value {
    let version = catalog()
        .get(kind)
        .and_then(|entry| entry["version"].as_str().map(str::to_owned))
        .unwrap_or_else(|| "1.0.0".to_owned());
    json!({"kind": "component", "id": id, "type": kind, "componentVersion": version,
           "props": props, "slots": slots, "events": {}})
}

fn filled(template: &Value, schema: &Value) -> Value {
    fill(template, Kind::View, schema, &catalog())
}

/// The ids of every node, depth first.
fn ids(nodes: &Value, out: &mut Vec<String>) {
    for node in nodes.as_array().into_iter().flatten() {
        out.push(node["id"].as_str().unwrap_or_default().to_owned());
        for children in node["slots"]
            .as_object()
            .into_iter()
            .flat_map(|s| s.values())
        {
            ids(children, out);
        }
    }
}

fn ids_of(result: &Value) -> Vec<String> {
    let mut out = Vec::new();
    ids(&result["definition"]["nodes"], &mut out);
    out
}

/// R3: each value selector's answer.
#[test]
fn selectors() {
    let names = [
        "collection",
        "displayField",
        "stageField",
        "referenceField",
        "keyFields",
        "listColumns",
    ];
    let mut props = Map::new();
    for name in names {
        props.insert(name.to_owned(), json!({"$fill": name}));
    }
    let result = filled(
        &template(json!([node(
            "a",
            "kn.card",
            Value::Object(props),
            json!({})
        )])),
        &collection("full"),
    );
    assert_eq!(
        result["definition"]["nodes"][0]["props"],
        json!({
            "collection": "deals",
            "displayField": "title",
            "stageField": "stage",
            "referenceField": "account",
            "keyFields": ["amount", "dueAt", "createdAt"],
            "listColumns": ["title", "stage", "amount", "dueAt", "createdAt"],
        })
    );
}

/// R3: an empty selector removes its member, and a `$fill` item of an array.
#[test]
fn empty_selector_removes_member() {
    let result = filled(
        &template(json!([node(
            "a",
            "kn.card",
            json!({"a": {"$fill": "stageField"}, "b": {"$fill": "keyFields"},
                   "c": {"$fill": "listColumns"}, "d": {"$fill": "displayField"},
                   "e": [{"$fill": "referenceField"}], "f": {"$fill": "collection"}}),
            json!({})
        )])),
        &collection("bare"),
    );
    assert_eq!(
        result["definition"]["nodes"][0]["props"],
        json!({"e": [], "f": "notes"})
    );
}

/// R5, R9: `when` keeps a node only with a non-empty selector, `unless` only with an empty one;
/// each drop is listed.
#[test]
fn when_unless() {
    let mut a = node("a", "kn.card", json!({}), json!({}));
    a["when"] = json!("stageField");
    let mut b = node("b", "kn.card", json!({}), json!({}));
    b["unless"] = json!("stageField");
    let mut c = node("c", "kn.card", json!({}), json!({}));
    c["when"] = json!("relatedTabs");
    let mut d = node("d", "kn.card", json!({}), json!({}));
    d["unless"] = json!("fields.key");
    let template = template(json!([a, b, c, d]));
    let bare = filled(&template, &collection("bare"));
    assert_eq!(ids_of(&bare), ["b", "d"]);
    assert_eq!(
        bare["omitted"],
        json!([
            {"id": "a", "reason": "selector", "selector": "stageField"},
            {"id": "c", "reason": "selector", "selector": "relatedTabs"},
        ])
    );
    assert_eq!(ids_of(&filled(&template, &collection("full"))), ["a", "c"]);
    assert!(bare["definition"]["nodes"][0].get("unless").is_none());
}

/// R4: the related tabs and their count sources are the generated record page's.
#[test]
fn related_tabs_match_record_view() {
    let schema = collection("full");
    let page = default_record_view(&schema, Body::Fields, &catalog()).expect("a page");
    let result = filled(
        &template(json!([node(
            "a",
            "kn.record-detail",
            json!({}),
            json!({"tabs": [{"$nodes": "relatedTabs"}]})
        )])),
        &schema,
    );
    assert_eq!(
        result["definition"]["nodes"][0]["slots"]["tabs"],
        page["nodes"][0]["slots"]["tabs"]
    );
    assert_eq!(result["definition"]["sources"], page["sources"]);

    let none = filled(
        &template(json!([node(
            "a",
            "kn.card",
            json!({}),
            json!({"children": [{"$nodes": "relatedTabs"}]})
        )])),
        &collection("bare"),
    );
    assert_eq!(none["definition"]["sources"], json!({}));
    assert_eq!(
        none["omitted"],
        json!([{"reason": "selector", "selector": "relatedTabs"}])
    );
}

/// R4: `fields.key`, `fields.rest` and `fields.audit` share no field, even a key field that is an
/// audit field.
#[test]
fn audit_key_field_not_placed_twice() {
    let section = |id: &str, selector: &str| {
        node(
            id,
            "kn.record-section",
            json!({}),
            json!({"children": [{"$nodes": selector}]}),
        )
    };
    let result = filled(
        &template(json!([
            section("k", "fields.key"),
            section("r", "fields.rest"),
            section("a", "fields.audit"),
        ])),
        &collection("full"),
    );
    let placed: Vec<Vec<String>> = result["definition"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|section| {
            section["slots"]["children"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|f| f["props"]["field"].as_str().unwrap_or_default().to_owned())
                .collect()
        })
        .collect();
    assert_eq!(placed[0], ["amount", "dueAt"]);
    assert_eq!(placed[1], ["title", "stage", "account", "memo"]);
    assert_eq!(
        placed[2],
        ["createdAt", "createdBy", "updatedAt", "updatedBy"]
    );
}

/// R7: a field the author cannot read is not in the definition, so it is placed nowhere.
#[test]
fn unreadable_field_not_placed() {
    let mut schema = collection("full");
    schema["keyFields"] = json!(["secret", "amount"]);
    schema["displayField"] = json!("secret");
    let result = fill(
        &seeded_row("core.templates.record-summary")["definition"],
        Kind::DetailPage,
        &schema,
        &catalog(),
    );
    assert!(!result.to_string().contains("secret"), "{result}");
}

/// R11: the same inputs give byte-equal output.
#[test]
fn deterministic() {
    for row in seeded() {
        let run = || {
            fill(
                &row["definition"],
                kind_of(&row),
                &collection("full"),
                &catalog(),
            )
            .to_string()
        };
        assert_eq!(run(), run(), "{}", row["name"]);
    }
}

/// R8, R19: an unbuilt optional block is dropped with its subtree and listed.
#[test]
fn optional_unknown_component_is_omitted() {
    for key in [
        "kn.record-pager",
        "kn.related-record",
        "kn.drawer",
        "kn.record-composer",
        "kn.button",
    ] {
        let mut catalog = catalog();
        catalog.remove(key);
        for row in seeded() {
            let result = fill(
                &row["definition"],
                kind_of(&row),
                &collection("full"),
                &catalog,
            );
            assert!(result.get("unavailable").is_none(), "{key}: {result}");
            assert!(
                !result["definition"]
                    .to_string()
                    .contains(&format!("\"{key}\""))
            );
        }
    }
    // Another major version is no more built than none at all.
    let mut catalog = catalog();
    catalog.get_mut("kn.drawer").expect("drawer")["version"] = json!("2.0.0");
    let row = seeded_row("core.templates.work-queue");
    let result = fill(
        &row["definition"],
        Kind::View,
        &collection("full"),
        &catalog,
    );
    assert_eq!(
        result["omitted"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|o| o["reason"] == "component")
            .map(|o| (o["id"].as_str(), o["component"].as_str()))
            .collect::<Vec<_>>(),
        [(Some("create"), Some("kn.drawer"))]
    );
}

/// R8: a required block the author lacks makes the template unavailable, naming it; so does one
/// with no `view` placement.
#[test]
fn required_unknown_component_is_unavailable() {
    let row = seeded_row("core.templates.work-queue");
    let mut missing = catalog();
    missing.remove("kn.split-view");
    let result = fill(
        &row["definition"],
        Kind::View,
        &collection("full"),
        &missing,
    );
    assert_eq!(
        result["unavailable"],
        json!({"reason": "component", "component": "kn.split-view"})
    );
    assert!(result.get("definition").is_none());

    let mut placed = catalog();
    placed.get_mut("kn.split-view").expect("split view")["placements"] = json!(["slot"]);
    let result = fill(&row["definition"], Kind::View, &collection("full"), &placed);
    assert_eq!(result["unavailable"]["component"], "kn.split-view");

    // An expansion's block too.
    let row = seeded_row("core.templates.record-summary");
    let mut missing = catalog();
    missing.remove("kn.record-field");
    let result = fill(
        &row["definition"],
        Kind::DetailPage,
        &collection("full"),
        &missing,
    );
    assert_eq!(result["unavailable"]["component"], "kn.record-field");
}

/// R8: a record page's fill must be a record page of the collection.
#[test]
fn detail_page_without_record_root_is_unavailable() {
    let template = template(json!([node("a", "kn.card", json!({}), json!({}))]));
    let result = fill(&template, Kind::DetailPage, &collection("full"), &catalog());
    assert_eq!(result["unavailable"], json!({"reason": "root"}));
}

fn markers(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().any(|(key, inner)| {
            matches!(
                key.as_str(),
                "$fill" | "$nodes" | "when" | "unless" | "optional"
            ) || markers(inner)
        }),
        Value::Array(items) => items.iter().any(markers),
        _ => false,
    }
}

/// R10, R17, R18: the seeded templates, over a bare collection and a full one, leave no marker and
/// pass admission.
#[test]
fn shipped_templates_fill_and_admit() {
    let catalog = catalog();
    let one_field = json!({"name": "things", "fields": [field("note", "STRING")]});
    let served = ServedCatalog::new(&catalog);
    for row in seeded() {
        for schema in [one_field.clone(), collection("bare"), collection("full")] {
            let result = fill(&row["definition"], kind_of(&row), &schema, &catalog);
            let definition = &result["definition"];
            assert!(definition.is_object(), "{}: {result}", row["name"]);
            assert!(!markers(definition), "{definition}");
            assert_eq!(
                refusals(definition, "app", &served, &DEFAULT_LIMITS, false),
                Vec::<(&str, String)>::new(),
                "{}: {definition}",
                row["name"]
            );
        }
    }
}

/// The conformance cases every host of the core runs on the same file.
#[test]
fn conformance() {
    let mut file = fixture();
    let catalog = catalog();
    let record = std::env::var_os("KN_WRITE_TEMPLATE_FIXTURES").is_some();
    let collections = file["collections"].clone();
    for case in file["cases"].as_array_mut().expect("cases") {
        let row = seeded_row(case["template"].as_str().expect("template"));
        let schema = &collections[case["collection"].as_str().expect("collection")];
        let result = fill(&row["definition"], kind_of(&row), schema, &catalog);
        if record {
            case["expect"] = result;
        } else {
            assert_eq!(case["expect"], result, "{}", case["name"]);
        }
    }
    if record {
        std::fs::write(
            format!("{DIR}kn-protocol/ui/conformance/template/shipped.json"),
            serde_json::to_string_pretty(&file).expect("json") + "\n",
        )
        .expect("written");
    }
}
