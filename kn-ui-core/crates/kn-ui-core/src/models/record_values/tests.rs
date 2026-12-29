//! Kn-dev spec p8/40 R23–R29, R36, R41: values through relationships, formulas, and the one read.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::UiCore;
use crate::models::entry_harness::{Page, Server, http, list, manifest};
use crate::models::related_record::tests::Recorder;

const NOW: &str = "2026-03-31T12:00:00Z";

/// The shell's own catalog, as the manifest serves it.
pub(crate) fn catalog(keep: &[&str]) -> Value {
    let path = format!(
        "{}/../../../kn-shell/catalog/components.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let file: Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("catalog")).expect("json");
    let entries = file["records"].as_array().expect("records");
    Value::Array(
        entries
            .iter()
            .filter(|entry| {
                keep.is_empty() || keep.contains(&entry["key"].as_str().unwrap_or_default())
            })
            .map(|entry| {
                let events: Vec<&Value> = entry["events"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|event| {
                        if event.is_string() {
                            event
                        } else {
                            &event["name"]
                        }
                    })
                    .collect();
                json!({"key": entry["key"], "version": entry["version"], "bundle": null,
                    "surface": "runtime", "renderers": ["web", "apple"],
                    "slots": entry["slots"].as_array().cloned().unwrap_or_default(),
                    "events": events, "a11y": {"pattern": "none"}, "props": entry["propsSchema"]})
            })
            .collect(),
    )
}

fn version(key: &str) -> Value {
    catalog(&[key])[0]["version"].clone()
}

pub(crate) fn node(id: &str, key: &str, props: Value, slots: Value) -> Value {
    json!({"kind": "component", "id": id, "type": key, "componentVersion": version(key),
        "props": props, "slots": slots, "events": {}})
}

pub(crate) fn page_of(slots: Value) -> Value {
    json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [
        node("detail", "kn.record-detail",
            json!({"collection": "deals", "id": "d1", "routes": {"list": "records.list"}}), slots)]})
}

fn collection(name: &str, fields: Value) -> Value {
    json!({"data": {"type": "collection-definitions", "id": name, "attributes": {
        "name": name, "displayName": name, "displayField": "name", "keyFields": ["name"],
        "fields": fields}}})
}

/// deals → account → owner, and deals → owner.
pub(crate) fn definitions() -> Vec<(&'static str, Value)> {
    vec![
        (
            "deals",
            collection(
                "deals",
                json!([
                    {"name": "name", "type": "STRING"},
                    {"name": "amount", "type": "DECIMAL", "displayName": "Amount"},
                    {"name": "empty", "type": "STRING"},
                    {"name": "owner", "type": "LOOKUP", "reference": {"target": "people"}},
                    {"name": "account", "type": "LOOKUP", "displayName": "Account",
                        "reference": {"target": "accounts"}},
                    {"name": "previous", "type": "LOOKUP", "reference": {"target": "accounts"}},
                    {"name": "vault", "type": "LOOKUP", "reference": {"target": "vaults"}}
                ]),
            ),
        ),
        (
            "accounts",
            collection(
                "accounts",
                json!([
                    {"name": "name", "type": "STRING"},
                    {"name": "region", "type": "STRING", "displayName": "Region"},
                    {"name": "rate", "type": "DECIMAL", "displayName": "Rate",
                        "display": {"format": {"kind": "percent"}}},
                    {"name": "blank", "type": "STRING"},
                    {"name": "margin", "type": "DECIMAL"},
                    {"name": "owner", "type": "LOOKUP", "reference": {"target": "people"}}
                ]),
            ),
        ),
        (
            "people",
            collection(
                "people",
                json!([
                    {"name": "name", "type": "STRING", "displayName": "Name"},
                    {"name": "email", "type": "STRING", "displayName": "Email"},
                    {"name": "manager", "type": "LOOKUP", "reference": {"target": "people"}}
                ]),
            ),
        ),
    ]
}

/// The record, with every row its include may answer.
pub(crate) fn deal() -> Value {
    json!({"data": {"type": "deals", "id": "d1",
        "attributes": {"name": "Big deal", "amount": "200", "empty": null},
        "relationships": {
            "owner": {"data": {"type": "people", "id": "p1"}},
            "account": {"data": {"type": "accounts", "id": "a1"}},
            "previous": {"data": null},
            "vault": {"data": {"type": "vaults", "id": "v1"}}}},
     "included": [
        {"type": "people", "id": "p1", "attributes": {"name": "Ada", "email": "ada@example.com"},
            "relationships": {"manager": {"data": {"type": "people", "id": "p2"}}}},
        {"type": "accounts", "id": "a1",
            "attributes": {"name": "Acme", "region": "North", "rate": "0.2", "blank": null,
                "margin": "7"},
            "relationships": {"owner": {"data": {"type": "people", "id": "p2"}}}},
        {"type": "people", "id": "p2", "attributes": {"name": "Grace", "email": "grace@example.com"},
            "relationships": {"manager": {"data": null}}}]})
}

pub(crate) fn field_types() -> (u16, Value) {
    list(
        [
            ("STRING", "text", "text"),
            ("DECIMAL", "number", "decimal"),
            ("LOOKUP", "reference", "text"),
        ]
        .iter()
        .map(|(key, renderer, storage)| {
            json!({"type": "field-types", "id": key,
                    "attributes": {"key": key, "renderer": renderer, "storageType": storage}})
        })
        .collect(),
        None,
    )
}

pub(crate) fn server(record: Value) -> Server {
    let mut server = BTreeMap::from([
        ("GET /api/field-types".to_owned(), field_types()),
        ("GET /api/deals/d1".to_owned(), (200, record)),
    ]);
    for (name, body) in definitions() {
        server.insert(
            format!("GET /api/collection-definitions/{name}"),
            (200, body),
        );
    }
    server
}

/// `margin` is hidden on accounts, and vaults are not readable at all.
pub(crate) fn permissions() -> Value {
    let mut manifest = manifest();
    let permissions = &mut manifest["principal"]["permissions"];
    permissions["objectPermissions"]["vaults"] = json!({"canRead": false});
    permissions["fieldPermissions"] = json!({"accounts": {"margin": "HIDDEN"}});
    manifest
}

fn open(server: Server, manifest: Value, definition: Value) -> Page {
    let context = json!({"capabilities": [], "locale": "x-fixture", "now": NOW,
        "renderer": "web", "slug": "acme", "timeZone": "Europe/Berlin", "weekStart": 1});
    let mut page = Page {
        core: UiCore::new(&catalog(&[]), manifest, context),
        server,
        effects: Vec::new(),
        inputs: Vec::new(),
    };
    page.send(json!({"kind": "open", "sizeClass": "regular",
        "target": {"definition": definition, "name": "t.page",
            "params": {"collection": "deals", "id": "d1"}}}));
    page
}

fn header(props: Value) -> Value {
    json!({"header": [node("header", "kn.record-header", props, json!({}))]})
}

fn shown(rows: &Value) -> Vec<(String, String, String)> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    rows.as_array()
        .into_iter()
        .flatten()
        .map(|row| {
            (
                text(&row["field"]),
                text(&row["label"]),
                text(&row["value"]["text"]),
            )
        })
        .collect()
}

fn row(field: &str, label: &str, text: &str) -> (String, String, String) {
    (field.to_owned(), label.to_owned(), text.to_owned())
}

/// The includes of every read of the record.
fn includes(page: &Page) -> Vec<String> {
    http(&page.effects, "GET")
        .into_iter()
        .filter(|effect| effect["path"] == "/api/deals/d1")
        .map(|effect| {
            effect["query"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|pair| pair[0] == "include")
                .and_then(|pair| pair[1].as_str())
                .unwrap_or_default()
                .to_owned()
        })
        .collect()
}

/// R23, R27, R28: a path's own display, the entry's label and format over it, a formula over the
/// record and a related one, and strings as they were.
#[test]
fn related_and_formula_entries() {
    let page = open(
        server(deal()),
        permissions(),
        page_of(header(json!({
            "titleFields": ["name", {"path": "account.region"}],
            "metaFields": ["amount", "account.region", "account.owner.name", "account.rate"],
            "highlightFields": [
                {"path": "account.region", "label": "Where"},
                {"path": "amount", "format": {"kind": "number", "digits": 2, "minDigits": 2}},
                {"path": "account.rate", "format": {"kind": "number", "digits": 1}},
                {"formula": "amount * account.rate", "label": "Commission",
                    "format": {"kind": "number", "digits": 0}},
                {"formula": "account.region + '!'", "label": "Loud"}
            ]
        }))),
    );
    let model = page.model("kn.record-header");
    assert_eq!(model["title"], "Big deal North", "{model}");
    assert_eq!(
        shown(&model["meta"]),
        [
            row("amount", "Amount", "⟦number:200|digits=3⟧"),
            row("account.region", "Region", "North"),
            row("account.owner.name", "Name", "Grace"),
            row("account.rate", "Rate", "⟦percent:0.2|digits=1⟧"),
        ]
    );
    assert_eq!(
        shown(&model["highlights"]),
        [
            row("account.region", "Where", "North"),
            row("amount", "Amount", "⟦number:200|digits=2|minDigits=2⟧"),
            row("account.rate", "Rate", "⟦number:0.2|digits=1⟧"),
            row("formula:3", "Commission", "⟦number:40|digits=0⟧"),
            row("formula:4", "Loud", "North!"),
        ]
    );
    // R26: the one read of the record, and none of a related one.
    assert_eq!(includes(&page).len(), 1);
    let records: Vec<&Value> = http(&page.effects, "GET")
        .into_iter()
        .map(|effect| &effect["path"])
        .filter(|path| {
            ["/api/accounts", "/api/people"]
                .iter()
                .any(|each| path.as_str().is_some_and(|path| path.starts_with(each)))
        })
        .collect();
    assert!(records.is_empty(), "{records:?}");
}

/// R27, R28: an empty value, an empty reference, a hidden field, a collection the caller may not
/// read, a row the server left out and a failing formula all look the same: nothing.
#[test]
fn what_cannot_be_read_is_not_there() {
    let entries = json!([
        "empty",
        "account.blank",
        "previous.region",
        "account.margin",
        "vault.code",
        {"path": "previous.region", "label": "Before"},
        {"formula": "account.margin * 2", "label": "Hidden"},
        {"formula": "vault.code", "label": "Closed"},
        {"formula": "previous.region", "label": "Null"},
        {"formula": "1 / (amount - amount)", "label": "Error"},
        {"formula": "amount +", "label": "Broken"}
    ]);
    let slots = header(json!({"metaFields": entries}));
    let page = open(server(deal()), permissions(), page_of(slots));
    let model = page.model("kn.record-header");
    assert_eq!(model["status"], "ready", "{model}");
    assert_eq!(model["meta"], json!([]));
    // No path through what the caller may not read reaches the server.
    let include = includes(&page).remove(0);
    assert!(!include.contains("vault"), "{include}");

    // The target is unreadable as a row: the server answers without it.
    let mut record = deal();
    record["included"] = json!([]);
    let page = open(
        server(record),
        permissions(),
        page_of(header(json!({"metaFields": ["account.region",
            {"formula": "IF(ISBLANK(account.region), 'none', 'some')", "label": "Guess"}]}))),
    );
    assert_eq!(page.model("kn.record-header")["meta"], json!([]));
}

/// R26: the paths of the blocks first, prefixes counted, then the record's own references, within
/// the server's limits.
#[test]
fn include_takes_block_paths_first() {
    let slots = || {
        json!({
            "header": [node("header", "kn.record-header",
                json!({"metaFields": ["account.owner.name", {"formula": "previous.region", "label": "P"}]}),
                json!({}))],
            "body": [node("card", "kn.related-record",
                json!({"field": "owner", "fields": ["email", "manager.name"]}), json!({}))]
        })
    };
    let page = open(server(deal()), permissions(), page_of(slots()));
    assert_eq!(
        includes(&page),
        ["account,account.owner,previous,owner,owner.manager"]
    );
    // A page without paths reads its references as it always did.
    let page = open(server(deal()), permissions(), page_of(json!({})));
    assert_eq!(includes(&page), ["owner,account,previous"]);
    // Lower limits: what no longer fits is left out whole, and what is one hop still fits.
    let mut limited = permissions();
    limited["settings"]["query.include.max-paths"] = json!(3);
    let page = open(server(deal()), limited, page_of(slots()));
    assert_eq!(includes(&page), ["account,account.owner,previous"]);
    let mut limited = permissions();
    limited["settings"]["query.include.max-depth"] = json!(1);
    let page = open(server(deal()), limited, page_of(slots()));
    assert_eq!(includes(&page), ["previous,owner,account"]);
}

/// R24: a card's own fields as they were, one hop from the related record, a label, a formula.
#[test]
fn nested_fields() {
    let card = json!({"body": [node("card", "kn.related-record",
        json!({"field": "account", "fields": ["region", "blank", "owner.email",
            {"path": "region", "label": "Where"},
            {"formula": "owner.name + ' / ' + region", "label": "Both"},
            "margin"]}), json!({}))]});
    let page = open(server(deal()), permissions(), page_of(card));
    let model = page.model("kn.related-record");
    assert_eq!(
        shown(&model["peek"]["rows"]),
        [
            row("region", "Region", "North"),
            row("blank", "blank", "—"),
            row("owner.email", "Email", "grace@example.com"),
            row("region", "Where", "North"),
            row("formula:4", "Both", "Grace / North"),
        ],
        "{model}"
    );
}

/// R41: a node's condition reads through the same rows; one that reads what the caller may not
/// hides the node, as a hidden field of the record does.
#[test]
fn a_condition_reads_a_related_record() {
    let section = |id: &str, when: &str| {
        let mut section = node(
            id,
            "kn.record-section",
            json!({"title": id}),
            json!({"children": [
            node(&format!("{id}-f"), "kn.record-field", json!({"field": "name"}), json!({}))]}),
        );
        section["visibleWhen"] = json!(when);
        section
    };
    let page = open(
        server(deal()),
        permissions(),
        page_of(json!({"body": [
            section("north", "account.region = 'North'"),
            section("south", "account.region = 'South'"),
            section("deep", "account.owner.name = 'Grace'"),
            section("empty", "ISBLANK(previous.region)"),
            section("hidden", "account.margin > 0")
        ]})),
    );
    let tree = page.core.tree("s1").expect("the session").to_string();
    for (id, visible) in [
        ("north", true),
        ("south", false),
        ("deep", true),
        ("empty", true),
        ("hidden", false),
    ] {
        assert_eq!(tree.contains(&format!("\"{id}\"")), visible, "{id}: {tree}");
    }
}

/// R36 (E12): a list sorts by a related column as by its own, and sends its path.
#[test]
fn related_column_sorts() {
    let mut server = server(deal());
    server.insert(
        "GET /api/deals".to_owned(),
        (
            200,
            json!({"data": [deal()["data"]], "included": deal()["included"],
                "meta": {"page": {"number": 1, "size": 25, "total": 1, "totalPages": 1}}}),
        ),
    );
    let mut definition = page_of(json!({}));
    definition["nodes"] = json!([node(
        "list",
        "kn.record-list",
        json!({"collection": "deals", "columns": ["name", "account.region"],
            "routes": {"list": "records.list"}}),
        json!({})
    )]);
    let mut page = open(server, permissions(), definition);
    let model = page.model("kn.record-list");
    assert!(model.is_object(), "{:?}", page.core.tree("s1"));
    let sortable: Vec<(&str, &Value)> = model["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|column| {
            (
                column["field"].as_str().unwrap_or_default(),
                &column["sortable"],
            )
        })
        .collect();
    assert_eq!(
        sortable,
        [("name", &json!(true)), ("account.region", &json!(true))],
        "{model}"
    );
    let sent = page.event("kn.record-list", "sort", json!({"field": "account.region"}));
    assert!(
        json!(sent)
            .to_string()
            .contains(r#"["sort","account.region"]"#),
        "the server resolves a one-hop sort: {sent:?}"
    );
}

/// Writes the two conformance fixtures' inputs (their `expect` comes from
/// `KN_WRITE_CORE_FIXTURES=1`).
#[test]
fn write_fixtures() {
    if std::env::var("KN_WRITE_RECORD_VALUES_FIXTURES").as_deref() != Ok("1") {
        return;
    }
    let mut manifest = permissions();
    manifest["messages"] = json!({"blocks.value.empty": "—", "blocks.detail.details": "Details",
        "blocks.relatedRecord.open": "Open", "blocks.relatedRecord.loading": "Loading"});
    let record = |name: &str, key: &str, description: &str, slots: Value| {
        let entries = catalog(&["kn.record-detail", key]);
        Recorder::new(&entries, manifest.clone(), server(deal()), page_of(slots)).write(
            name,
            description,
            entries,
            manifest.clone(),
        );
    };
    record(
        "kn.record-header.paths",
        "kn.record-header",
        "kn.record-header 1.4.0 (kn-dev spec p8/40 R23, R26-R29): the paths its lists name lead the record's one `include`; a related value takes its field's own display, a label and a format of the entry over it, a formula reads the record and its related records; an empty value, an empty reference, a hidden field, a collection the caller may not read and a failing formula are all left out.",
        header(json!({
            "titleFields": ["name", {"path": "account.region"}],
            "metaFields": ["amount", "account.owner.name", "account.blank", "previous.region",
                "account.margin", "vault.code", {"formula": "1 / (amount - amount)", "label": "Error"}],
            "highlightFields": [
                {"path": "account.region", "label": "Where"},
                "account.rate",
                {"path": "account.rate", "format": {"kind": "number", "digits": 1}},
                {"formula": "amount * account.rate", "label": "Commission",
                    "format": {"kind": "number", "digits": 0}}
            ]
        })),
    );
    record(
        "kn.related-record.paths",
        "kn.related-record",
        "kn.related-record 1.1.0 (kn-dev spec p8/40 R24, R26-R29): a card's own fields as before (an empty one shows its dash), a field one relationship further, a label, and a formula over the related record; what the caller may not read is left out.",
        json!({"body": [node("card", "kn.related-record",
            json!({"field": "account", "fields": ["region", "blank", "owner.email",
                {"path": "region", "label": "Where"},
                {"formula": "owner.name + ' / ' + region", "label": "Both"},
                "margin"]}), json!({}))]}),
    );
}
