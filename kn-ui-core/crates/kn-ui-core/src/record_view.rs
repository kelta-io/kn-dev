//! The default record page as a view definition (spec p2/34, kn-dev spec ops/ui-ledger R22, R23):
//! the page a collection gets without a record page of its own (the core's `recordPage` open
//! target, `core.rs`), and the page builder's start (`UiCore::default_record_view`). Every
//! renderer draws the same tree from this one copy (spec p2/46 R51: a renderer never reads a
//! definition or a schema).
//!
//! - the header: the title with the stage field's badge and the collection's `keyFields`, only
//!   those it names (kn-dev spec p8/23 R9: the page never guesses; none named, none shown);
//! - the stage path, when the collection has a stage field;
//! - the Details tab (every other field: placed, or the detail's own list with [`Body::Generated`]),
//!   then one tab per related list the collection opted into (`relatedLists`, p8/23 R1-R4) with
//!   its count and its columns, sort and limit; no entry, no tab bar; the record's History stays
//!   the last tab (the detail's own);
//! - the activity (kn-dev spec p8/25 R25): with a `composer` on the collection, the composer and
//!   the timeline, open, in the detail's `footer` slot, below the record's sections and related
//!   lists; with none, the side column's collapsed activity, read once opened;
//! - the side column: that activity and the record info (the audit fields). A count is the tab's
//!   badge only (p8/23 R5).
//!
//! Every count is an `aggregate` source over the child collection, filtered on the record, so the
//! caller's own access decides it. Permissions are not applied here: the blocks apply them per
//! caller. A collection definition is the `attributes` of `/api/collection-definitions/{name}`.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::fields::{fields_of, is_audit_field, name_of};
use crate::json::str_of;

/// At most this many key fields under the title (R22, R23; p8/23 R8).
pub(crate) const MAX_HIGHLIGHTS: usize = 6;

/// Field types a key fields strip cannot show in one line: long text, documents, JSON and places.
/// The server refuses them in `keyFields` (`keyFieldInvalid`); a stale definition's is dropped too.
const LONG_TYPES: [&str; 6] = [
    "TEXT",
    "RICH_TEXT",
    "JSON",
    "ARRAY",
    "ENTITLEMENTS",
    "GEOLOCATION",
];

/// The Details tab's body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Body {
    /// Each field placed in the Details section, so an author can arrange them (the page
    /// builder's start).
    Fields,
    /// The body slot left empty: the detail draws its own field list (`field-values`, inline
    /// edit, every readable field the view does not place elsewhere), as the record page a
    /// collection gets with no view of its own does.
    Generated,
}

impl Body {
    /// `fields` or `generated`.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "fields" => Some(Self::Fields),
            "generated" => Some(Self::Generated),
            _ => None,
        }
    }
}

/// The collection's stage or status field (R23): the first picklist whose options are marked
/// `stage`, else none. A collection says which field is its lifecycle; the page never guesses.
pub(crate) fn stage_field_of(schema: &Value) -> Option<&Value> {
    fields_of(schema).iter().find(|field| {
        str_of(field, "type") == Some("PICKLIST")
            && field
                .get("picklist")
                .and_then(|picklist| picklist.get("stage"))
                == Some(&Value::Bool(true))
    })
}

/// The key fields under the title (kn-dev spec p8/23 R8, R9): the collection's `keyFields`, in
/// its order, that are fields of the served definition (the server serves the caller's readable
/// ones) and not write-only or of a long type. None named, none shown: the page never guesses.
/// A key field stays in the Details list too (R10).
pub(crate) fn highlight_fields_of(schema: &Value) -> Vec<String> {
    let names: Vec<&str> = schema["keyFields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    usable_fields(schema, &names)
        .into_iter()
        .map(|field| name_of(field).to_owned())
        .collect()
}

/// The fields of `schema` among `names`, in `names`' order, that a one-line strip or card can
/// show (kn-dev spec p8/23 R8, p8/29 R6): named by the served definition, not write-only and not
/// of a long type; at most [`MAX_HIGHLIGHTS`].
pub(crate) fn usable_fields<'a>(schema: &'a Value, names: &[&str]) -> Vec<&'a Value> {
    let fields = fields_of(schema);
    names
        .iter()
        .filter_map(|name| fields.iter().find(|field| name_of(field) == *name))
        .filter(|field| {
            field.get("writeOnly") != Some(&Value::Bool(true))
                && !LONG_TYPES.contains(&str_of(field, "type").unwrap_or_default())
        })
        .take(MAX_HIGHLIGHTS)
        .collect()
}

/// A related list's source name: `related<n>`, in the definition's order.
fn source_name(index: usize) -> String {
    format!("related{index}")
}

/// The collection's opted-in related lists (`relatedLists`), each an object.
pub(crate) fn related_of(schema: &Value) -> Vec<&Value> {
    schema["relatedLists"]
        .as_array()
        .map(|entries| entries.iter().filter(|entry| entry.is_object()).collect())
        .unwrap_or_default()
}

/// Builds nodes at the catalog's versions; a key the catalog lacks is named in the error.
pub(crate) struct Nodes<'a> {
    pub(crate) catalog: &'a BTreeMap<String, Value>,
    pub(crate) missing: Option<String>,
}

impl Nodes<'_> {
    /// A `kn.record-field` per field, id `field-<name>`.
    pub(crate) fn fields(&mut self, fields: &[&Value]) -> Vec<Value> {
        fields
            .iter()
            .map(|field| {
                let name = name_of(field);
                self.leaf(
                    &format!("field-{name}"),
                    "kn.record-field",
                    json!({"field": name}),
                )
            })
            .collect()
    }

    /// One tab per related list (p8/23 R4): a `kn.record-section` `related-<n>` with the count of
    /// [`related_sources`], holding its `kn.related-list` `related-list-<n>`.
    pub(crate) fn related_tabs(&mut self, related: &[&Value]) -> Vec<Value> {
        related
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let mut props = Map::new();
                props.insert(
                    "collection".to_owned(),
                    Value::from(str_of(entry, "collection").unwrap_or_default()),
                );
                props.insert(
                    "field".to_owned(),
                    Value::from(str_of(entry, "field").unwrap_or_default()),
                );
                if let Some(title) = str_of(entry, "displayName") {
                    props.insert("title".to_owned(), Value::from(title));
                }
                // P8/23 R4: the entry's columns, sort, limit and line grid.
                for name in ["columns", "sortField", "sortDirection", "limit"] {
                    if let Some(value) = entry.get(name).filter(|value| !value.is_null()) {
                        props.insert(name.to_owned(), value.clone());
                    }
                }
                edit_props(entry, false, &mut props);
                let list = self.leaf(
                    &format!("related-list-{index}"),
                    "kn.related-list",
                    Value::Object(props),
                );
                let label = str_of(entry, "displayName")
                    .or_else(|| str_of(entry, "collection"))
                    .unwrap_or_default();
                let count =
                    json!({"$source": source_name(index), "path": ["data", "attributes", "total"]});
                let mut section = self.node(
                    &format!("related-{index}"),
                    "kn.record-section",
                    json!({"title": label, "columns": 1, "count": count}),
                    slot("children", vec![list]),
                );
                // P8/24 R19: the entry's condition is the tab's.
                if let Some(when) = str_of(entry, "visibleWhen") {
                    section["visibleWhen"] = Value::from(when);
                }
                section
            })
            .collect()
    }

    pub(crate) fn node(
        &mut self,
        id: &str,
        key: &str,
        props: Value,
        slots: Map<String, Value>,
    ) -> Value {
        let catalog = self.catalog;
        let version = catalog
            .get(key)
            .and_then(|entry| str_of(entry, "version"))
            .unwrap_or_else(|| {
                self.missing.get_or_insert_with(|| key.to_owned());
                ""
            });
        json!({
            "kind": "component",
            "id": id,
            "type": key,
            "componentVersion": version,
            "props": props,
            "slots": slots,
            "events": {},
        })
    }

    fn leaf(&mut self, id: &str, key: &str, props: Value) -> Value {
        self.node(id, key, props, Map::new())
    }
}

pub(crate) fn slot(name: &str, nodes: Vec<Value>) -> Map<String, Value> {
    Map::from_iter([(name.to_owned(), Value::Array(nodes))])
}

/// The `aggregate` sources `related<n>` that count each related list's records of the record.
pub(crate) fn related_sources(related: &[&Value]) -> Map<String, Value> {
    related
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let field = str_of(entry, "field").unwrap_or_default();
            (
                source_name(index),
                json!({
                    "kind": "aggregate",
                    "collection": str_of(entry, "collection").unwrap_or_default(),
                    "filter": {field: {"eq": {"$route": "id"}}},
                }),
            )
        })
        .collect()
}

/// A related list entry's `edit` object as node props (kn-dev spec p8/32 R4a): `edit: true`
/// and each member as the prop of the same name; `minRows` only on a create page.
fn edit_props(entry: &Value, create: bool, props: &mut Map<String, Value>) {
    let Some(edit) = entry.get("edit").and_then(Value::as_object) else {
        return;
    };
    props.insert("edit".to_owned(), Value::Bool(true));
    for (name, value) in edit {
        if !value.is_null() && (create || name != "minRows") {
            props.insert(name.clone(), value.clone());
        }
    }
}

/// The default create page of `schema` (kn-dev spec p8/32 R4b): the `kn.record-form` node
/// `form` with one `kn.related-list` per `onCreate` entry of its `relatedLists` in its `lines`
/// slot, in order. `None` with no such entry, and when the catalog lacks the list.
pub(crate) fn create_page_node(
    schema: &Value,
    mut form: Value,
    catalog: &BTreeMap<String, Value>,
) -> Option<Value> {
    let mut nodes = Nodes {
        catalog,
        missing: None,
    };
    let lists: Vec<Value> = schema["relatedLists"]
        .as_array()?
        .iter()
        .filter(|entry| entry["onCreate"] == Value::Bool(true))
        .enumerate()
        .map(|(index, entry)| {
            let mut props = Map::new();
            for name in ["collection", "field", "columns"] {
                if let Some(value) = entry.get(name).filter(|value| !value.is_null()) {
                    props.insert(name.to_owned(), value.clone());
                }
            }
            if let Some(title) = str_of(entry, "displayName") {
                props.insert("title".to_owned(), Value::from(title));
            }
            edit_props(entry, true, &mut props);
            let mut list = nodes.leaf(
                &format!("related-list-{index}"),
                "kn.related-list",
                Value::Object(props),
            );
            if let Some(when) = str_of(entry, "visibleWhen") {
                list["visibleWhen"] = Value::from(when);
            }
            list
        })
        .collect();
    if lists.is_empty() || nodes.missing.is_some() {
        return None;
    }
    form["slots"]["lines"] = Value::Array(lists);
    Some(form)
}

/// The default record page of `schema` (a definition's attributes) as a `view.v1` definition,
/// each node at the version `catalog` (the served compiled table, by key) has. `Err` names a key
/// the catalog lacks.
pub(crate) fn default_record_view(
    schema: &Value,
    body: Body,
    catalog: &BTreeMap<String, Value>,
) -> Result<Value, String> {
    let mut nodes = Nodes {
        catalog,
        missing: None,
    };
    let stage = stage_field_of(schema);
    let fields = fields_of(schema);
    let own: Vec<&Value> = fields.iter().filter(|f| !is_audit_field(f)).collect();
    let audit: Vec<&Value> = fields.iter().filter(|f| is_audit_field(f)).collect();
    let related = related_of(schema);

    let mut header_props = Map::new();
    if let Some(stage) = stage {
        header_props.insert("statusField".to_owned(), Value::from(name_of(stage)));
    }
    let key_fields = highlight_fields_of(schema);
    if !key_fields.is_empty() {
        header_props.insert("highlightFields".to_owned(), Value::from(key_fields));
    }
    let mut header = vec![nodes.leaf("header", "kn.record-header", Value::Object(header_props))];
    if let Some(stage) = stage {
        header.push(nodes.leaf("stage", "kn.stage-path", json!({"field": name_of(stage)})));
    }

    let mut rail: Vec<Value> = Vec::new();
    let mut footer: Vec<Value> = Vec::new();
    let collection = str_of(schema, "name").unwrap_or_default();
    let composed = schema["systemCollection"] != Value::Bool(true)
        && schema["composer"]
            .as_array()
            .is_some_and(|list| !list.is_empty());
    let timeline = nodes.leaf(
        "activity-timeline",
        "kn.timeline",
        json!({"activity": true}),
    );
    if composed {
        footer.push(nodes.leaf(
            "composer",
            "kn.record-composer",
            json!({"collection": collection, "record": {"$route": "id"}}),
        ));
        footer.push(timeline);
    } else {
        // The record's activity, collapsed: its timeline reads only once opened, as the page's own
        // Activity panel does (#740).
        let item = nodes.node(
            "activity-item",
            "kn.accordion-item",
            json!({"key": "activity", "title": {"$message": "blocks.detail.activity"}}),
            slot("children", vec![timeline]),
        );
        rail.push(nodes.node(
            "activity",
            "kn.accordion",
            json!({"label": {"$message": "blocks.detail.activity"}}),
            slot("items", vec![item]),
        ));
    }
    if !audit.is_empty() {
        let info = nodes.fields(&audit);
        let section = nodes.node(
            "record-info-fields",
            "kn.record-section",
            json!({"columns": 1}),
            slot("children", info),
        );
        rail.push(nodes.node(
            "record-info",
            "kn.card",
            json!({"title": {"$message": "blocks.detail.recordInfo"}}),
            slot("children", vec![section]),
        ));
    }

    let mut tabs = nodes.related_tabs(&related);
    // Kn-dev spec p11/07 R6: the record's reports, a tab once there is one.
    if schema["systemCollection"] != Value::Bool(true)
        && catalog.contains_key(crate::models::record_reports::KEY)
    {
        let reports = nodes.leaf(
            "record-reports",
            crate::models::record_reports::KEY,
            json!({}),
        );
        tabs.push(nodes.node(
            "reports",
            "kn.record-section",
            json!({"columns": 1}),
            slot("children", vec![reports]),
        ));
    }

    let mut slots = slot("header", header);
    if body == Body::Fields {
        let placed = nodes.fields(&own);
        let section = nodes.node(
            "fields",
            "kn.record-section",
            json!({}),
            slot("children", placed),
        );
        slots.insert("body".to_owned(), Value::Array(vec![section]));
    }
    slots.insert("tabs".to_owned(), Value::Array(tabs));
    slots.insert("rail".to_owned(), Value::Array(rail));
    if !footer.is_empty() {
        slots.insert("footer".to_owned(), Value::Array(footer));
    }
    let record = nodes.node(
        "record",
        "kn.record-detail",
        json!({"collection": str_of(schema, "name").unwrap_or_default(), "id": {"$route": "id"}}),
        slots,
    );

    let sources = related_sources(&related);
    if let Some(key) = nodes.missing {
        return Err(format!("{key} is not in the catalog"));
    }
    Ok(json!({
        "schemaVersion": 1,
        "state": {},
        "sources": sources,
        "actions": {},
        "nodes": [record],
    }))
}

#[cfg(test)]
mod tests {
    use super::{create_page_node, edit_props};
    use serde_json::Map;
    use std::collections::BTreeMap;

    use serde_json::{Value, json};

    use super::{Body, MAX_HIGHLIGHTS, default_record_view, highlight_fields_of, stage_field_of};
    use crate::admission::{ServedCatalog, refusals};
    use crate::check::DEFAULT_LIMITS;

    /// The served catalog of the shared fixture `render/open/record-page.json`: the compiled
    /// entries of every key the default page places.
    fn catalog() -> BTreeMap<String, Value> {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/render/open/record-page.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let file: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("fixture")).expect("json");
        file["catalog"]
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

    fn field(name: &str, kind: &str) -> Value {
        json!({"name": name, "type": kind, "required": false})
    }

    fn audit() -> Vec<Value> {
        ["createdAt", "createdBy", "updatedAt", "updatedBy"]
            .iter()
            .map(|name| {
                field(
                    name,
                    if name.ends_with("At") {
                        "DATETIME"
                    } else {
                        "STRING"
                    },
                )
            })
            .collect()
    }

    /// `@kn/blocks`' test fixture `DEALS`: a picklist lane, a due time, a cover image.
    fn deals(stage: bool) -> Value {
        let mut fields = audit();
        fields.extend([
            field("title", "STRING"),
            field("amount", "INTEGER"),
            json!({"name": "stage", "type": "PICKLIST", "picklist": {"values": [], "stage": stage}}),
            field("dueAt", "DATETIME"),
            field("coverUrl", "URL"),
        ]);
        json!({"name": "deals", "displayName": "Deals", "displayField": "title", "fields": fields})
    }

    /// `DEALS` with its stage marked, three named key fields and two related lists.
    fn staged() -> Value {
        let mut schema = deals(true);
        schema["keyFields"] = json!(["amount", "dueAt", "coverUrl"]);
        schema["relatedLists"] = json!([
            {"collection": "tasks", "displayName": "Tasks", "field": "deal",
             "columns": ["title", "amount"], "sortField": "title", "sortDirection": "desc", "limit": 3},
            {"collection": "notes", "field": "deal"},
        ]);
        schema
    }

    /// `TASKS`: no stage, long text and JSON.
    fn tasks() -> Value {
        let mut fields = audit();
        fields.extend([
            field("title", "STRING"),
            field("notes", "TEXT"),
            field("estimate", "INTEGER"),
            field("budget", "DOUBLE"),
            field("done", "BOOLEAN"),
            field("dueOn", "DATE"),
            field("remindAt", "DATETIME"),
            field("details", "JSON"),
            field("owner", "LOOKUP"),
        ]);
        json!({"name": "tasks", "displayName": "Tasks", "displayField": "title", "fields": fields})
    }

    fn slot<'a>(node: &'a Value, name: &str) -> &'a [Value] {
        node["slots"][name].as_array().map_or(&[], Vec::as_slice)
    }

    fn walk(nodes: &[Value], out: &mut Vec<String>) {
        for node in nodes {
            out.push(node["type"].as_str().unwrap_or_default().to_owned());
            for children in node["slots"]
                .as_object()
                .into_iter()
                .flat_map(|s| s.values())
            {
                walk(children.as_array().map_or(&[], Vec::as_slice), out);
            }
        }
    }

    fn admitted(definition: &Value, catalog: &BTreeMap<String, Value>) {
        let served = ServedCatalog::new(catalog);
        assert_eq!(
            refusals(definition, "app", &served, &DEFAULT_LIMITS, false),
            Vec::<(&str, String)>::new()
        );
    }

    #[test]
    fn default_view_has_stage_path_tabs_with_counts_and_the_side_column() {
        let catalog = catalog();
        let definition = default_record_view(&staged(), Body::Fields, &catalog).expect("built");
        admitted(&definition, &catalog);
        let mut keys = Vec::new();
        walk(definition["nodes"].as_array().expect("nodes"), &mut keys);
        assert!(keys.iter().all(|key| catalog.contains_key(key)), "{keys:?}");
        let detail = &definition["nodes"][0];
        assert_eq!(detail["type"], "kn.record-detail");
        assert_eq!(
            detail["componentVersion"],
            catalog["kn.record-detail"]["version"]
        );
        assert_eq!(
            detail["props"],
            json!({"collection": "deals", "id": {"$route": "id"}})
        );

        // The header: the stage field's badge and the key fields, then the stage path.
        let header = slot(detail, "header");
        assert_eq!(header[0]["type"], "kn.record-header");
        assert_eq!(
            header[0]["props"],
            json!({"statusField": "stage", "highlightFields": ["amount", "dueAt", "coverUrl"]})
        );
        assert_eq!(header[1]["type"], "kn.stage-path");
        assert_eq!(header[1]["props"], json!({"field": "stage"}));

        // Details is the body (the detail's first tab); every other tab is a related list with
        // its count.
        let fields: Vec<&Value> = slot(&slot(detail, "body")[0], "children")
            .iter()
            .map(|field| &field["props"]["field"])
            .collect();
        assert_eq!(fields, ["title", "amount", "stage", "dueAt", "coverUrl"]);
        let tabs = slot(detail, "tabs");
        let titles: Vec<(&Value, &Value)> = tabs
            .iter()
            .map(|tab| (&tab["type"], &tab["props"]["title"]))
            .collect();
        assert_eq!(
            titles,
            [
                (&json!("kn.record-section"), &json!("Tasks")),
                (&json!("kn.record-section"), &json!("notes")),
            ]
        );
        assert_eq!(
            tabs[0]["props"]["count"],
            json!({"$source": "related0", "path": ["data", "attributes", "total"]})
        );
        assert_eq!(
            slot(&tabs[1], "children")[0]["props"],
            json!({"collection": "notes", "field": "deal"})
        );
        // The entry's columns, sort and limit reach its list (R4).
        assert_eq!(
            slot(&tabs[0], "children")[0]["props"],
            json!({"collection": "tasks", "field": "deal", "title": "Tasks",
                   "columns": ["title", "amount"], "sortField": "title",
                   "sortDirection": "desc", "limit": 3})
        );
        assert_eq!(
            definition["sources"],
            json!({
                "related0": {"kind": "aggregate", "collection": "tasks", "filter": {"deal": {"eq": {"$route": "id"}}}},
                "related1": {"kind": "aggregate", "collection": "notes", "filter": {"deal": {"eq": {"$route": "id"}}}},
            })
        );

        // The side column: the record's activity and its record info; no count cards (R5).
        let rail = slot(detail, "rail");
        let types: Vec<&Value> = rail.iter().map(|item| &item["type"]).collect();
        assert_eq!(types, ["kn.accordion", "kn.card"]);
        // The activity is collapsed: its timeline reads only once opened.
        let activity = &slot(&rail[0], "items")[0];
        assert!(activity["props"].get("defaultOpen").is_none());
        assert_eq!(
            slot(activity, "children")[0]["props"],
            json!({"activity": true})
        );
        let info: Vec<&Value> = slot(&slot(&rail[1], "children")[0], "children")
            .iter()
            .map(|field| &field["props"]["field"])
            .collect();
        assert_eq!(info, ["createdAt", "createdBy", "updatedAt", "updatedBy"]);
    }

    /// Kn-dev spec p8/24 R19, R21: an entry's `visibleWhen` is its tab section's, and no other's.
    /// Kn-dev spec p8/25 R24, R25: a `composer` puts the composer and the open timeline in the
    /// main column; an empty one changes nothing.
    #[test]
    fn composer_moves_activity_to_main() {
        let catalog: BTreeMap<String, Value> = crate::models::entry_harness::catalog()
            .as_array()
            .into_iter()
            .flatten()
            .map(|entry| {
                (
                    entry["key"].as_str().unwrap_or_default().to_owned(),
                    entry.clone(),
                )
            })
            .collect();
        let build = |composer: Value| {
            let mut schema = tasks();
            schema["composer"] = composer;
            default_record_view(&schema, Body::Generated, &catalog).expect("a view")
        };
        let view = build(json!(["note", "file"]));
        admitted(&view, &catalog);
        let detail = &view["nodes"][0];
        let footer = slot(detail, "footer");
        let types: Vec<&Value> = footer.iter().map(|node| &node["type"]).collect();
        assert_eq!(types, ["kn.record-composer", "kn.timeline"]);
        assert_eq!(footer[1]["props"], json!({"activity": true}));
        let rail: Vec<&Value> = slot(detail, "rail")
            .iter()
            .map(|node| &node["type"])
            .collect();
        assert_eq!(rail, ["kn.card"]);

        let without = build(json!([]));
        assert_eq!(without, build(Value::Null));
        assert!(without["nodes"][0]["slots"].get("footer").is_none());
        assert_eq!(
            slot(&without["nodes"][0], "rail")[0]["type"],
            "kn.accordion"
        );
    }

    #[test]
    fn related_tab_copies_visible_when() {
        let mut schema = staged();
        schema["relatedLists"][0]["visibleWhen"] = json!("name <> ''");
        let definition = default_record_view(&schema, Body::Fields, &catalog()).expect("built");
        let tabs = &definition["nodes"][0]["slots"]["tabs"];
        assert_eq!(tabs[0]["visibleWhen"], "name <> ''");
        assert!(tabs[1].get("visibleWhen").is_none());
        assert!(tabs[0]["slots"]["children"][0].get("visibleWhen").is_none());
    }

    /// Kn-dev spec p8/23 R4, R5: a collection that opted into no related list has no tabs and no
    /// count source, and the rail carries no count card, whatever references point at it.
    #[test]
    fn no_related_list_has_no_tabs_and_no_rail_counts() {
        let catalog = catalog();
        let mut schema = staged();
        schema["relatedLists"] = json!([]);
        let definition = default_record_view(&schema, Body::Fields, &catalog).expect("built");
        admitted(&definition, &catalog);
        let detail = &definition["nodes"][0];
        assert!(slot(detail, "tabs").is_empty());
        assert_eq!(definition["sources"], json!({}));
        let mut keys = Vec::new();
        walk(slot(detail, "rail"), &mut keys);
        assert!(!keys.iter().any(|key| key == "kn.stat"), "{keys:?}");
        // No `relatedLists` member at all is the same page.
        let mut bare = staged();
        bare.as_object_mut().expect("object").remove("relatedLists");
        assert_eq!(
            default_record_view(&bare, Body::Fields, &catalog).expect("built"),
            definition
        );
    }

    #[test]
    fn a_collection_without_a_stage_field_has_no_status_badge_and_no_stage_path() {
        let catalog = catalog();
        let definition = default_record_view(&tasks(), Body::Fields, &catalog).expect("built");
        admitted(&definition, &catalog);
        let detail = &definition["nodes"][0];
        let header = slot(detail, "header");
        assert_eq!(header.len(), 1);
        assert_eq!(header[0]["type"], "kn.record-header");
        assert!(header[0]["props"].get("statusField").is_none());
        // No `keyFields`, none shown: the page never takes the first fields (R9).
        assert!(header[0]["props"].get("highlightFields").is_none());
        assert!(slot(detail, "tabs").is_empty());
        assert_eq!(definition["sources"], json!({}));
    }

    #[test]
    fn a_generated_body_leaves_details_to_the_details_own_field_list() {
        let catalog = catalog();
        let definition = default_record_view(&staged(), Body::Generated, &catalog).expect("built");
        admitted(&definition, &catalog);
        let detail = &definition["nodes"][0];
        assert!(detail["slots"].get("body").is_none());
        // The rest of the page is the same.
        let placed = default_record_view(&staged(), Body::Fields, &catalog).expect("built");
        for name in ["header", "tabs", "rail"] {
            assert_eq!(
                detail["slots"][name], placed["nodes"][0]["slots"][name],
                "{name}"
            );
        }
        assert_eq!(definition["sources"], placed["sources"]);
    }

    #[test]
    fn places_every_field_once() {
        let schema = staged();
        let definition = default_record_view(&schema, Body::Fields, &catalog()).expect("built");
        let mut placed = Vec::new();
        fn fields(node: &Value, out: &mut Vec<String>) {
            if node["type"] == "kn.record-field" {
                out.push(
                    node["props"]["field"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                );
            }
            for children in node["slots"]
                .as_object()
                .into_iter()
                .flat_map(|s| s.values())
            {
                for child in children.as_array().into_iter().flatten() {
                    fields(child, out);
                }
            }
        }
        fields(&definition["nodes"][0], &mut placed);
        let mut want: Vec<String> = schema["fields"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|field| field["name"].as_str().unwrap_or_default().to_owned())
            .collect();
        placed.sort();
        want.sort();
        assert_eq!(placed, want);
    }

    #[test]
    fn a_picklist_is_the_stage_only_when_marked() {
        assert!(stage_field_of(&deals(false)).is_none());
        assert_eq!(
            stage_field_of(&staged()).and_then(|field| field["name"].as_str()),
            Some("stage")
        );
        let mut many = tasks();
        many["keyFields"] = json!([
            "estimate", "budget", "done", "dueOn", "remindAt", "owner", "title"
        ]);
        assert_eq!(highlight_fields_of(&many).len(), MAX_HIGHLIGHTS);
    }

    #[test]
    fn write_only_fields_are_never_key_fields() {
        let mut schema = tasks();
        schema["fields"][6]["writeOnly"] = json!(true);
        assert_eq!(schema["fields"][6]["name"], "estimate");
        schema["keyFields"] = json!(["estimate", "budget", "notes", "details", "done", "gone"]);
        // Write-only, long and unknown names drop; the rest keep the collection's order.
        assert_eq!(highlight_fields_of(&schema), ["budget", "done"]);
    }

    #[test]
    fn a_key_the_catalog_lacks_is_an_error() {
        let mut catalog = catalog();
        catalog.remove("kn.stage-path");
        assert_eq!(
            default_record_view(&staged(), Body::Fields, &catalog),
            Err("kn.stage-path is not in the catalog".to_owned())
        );
        // Without a stage field the page never places one.
        assert!(default_record_view(&tasks(), Body::Fields, &catalog).is_ok());
    }

    #[test]
    fn body_parses_its_two_names() {
        assert_eq!(Body::parse("fields"), Some(Body::Fields));
        assert_eq!(Body::parse("generated"), Some(Body::Generated));
        assert_eq!(Body::parse("other"), None);
    }

    #[test]
    fn edit_members_become_props() {
        let entry = json!({"collection": "lines", "field": "order", "edit":
            {"create": true, "orderField": "position", "minRows": 2}});
        let mut page = Map::new();
        edit_props(&entry, false, &mut page);
        assert_eq!(
            Value::Object(page),
            json!({"edit": true, "create": true, "orderField": "position"})
        );
        let mut create = Map::new();
        edit_props(&entry, true, &mut create);
        assert_eq!(create["minRows"], 2);
        let mut none = Map::new();
        edit_props(&json!({"collection": "lines"}), true, &mut none);
        assert!(none.is_empty());
    }

    #[test]
    fn create_page_builds_marked_grids() {
        let catalog: BTreeMap<String, Value> =
            [("kn.related-list".to_owned(), json!({"version": "1.3.0"}))].into();
        let form = json!({"id": "page", "type": "kn.record-form", "slots": {}});
        let schema = json!({"relatedLists": [
            {"collection": "notes", "field": "order"},
            {"collection": "lines", "field": "order", "displayName": "Lines", "onCreate": true,
                "columns": ["product"], "limit": 3, "visibleWhen": "qty > 0",
                "edit": {"create": true, "minRows": 1}}
        ]});
        let node = create_page_node(&schema, form.clone(), &catalog).expect("marked");
        let lists = node["slots"]["lines"].as_array().expect("lines");
        assert_eq!(lists.len(), 1);
        assert_eq!(
            lists[0]["props"],
            json!({"collection": "lines", "field": "order", "title": "Lines",
                "columns": ["product"], "edit": true, "create": true, "minRows": 1})
        );
        assert_eq!(lists[0]["visibleWhen"], "qty > 0");
        assert!(create_page_node(&json!({"relatedLists": []}), form, &catalog).is_none());
    }

    /// Kn-dev spec p8/36 R46: a collection's key fields do not fill the summary by themselves.
    #[test]
    fn generated_form_has_no_summary() {
        let catalog: BTreeMap<String, Value> =
            [("kn.related-list".to_owned(), json!({"version": "1.3.0"}))].into();
        let form = json!({"id": "page", "type": "kn.record-form", "slots": {}});
        let schema = json!({"keyFields": ["number", "total"], "relatedLists": [
            {"collection": "lines", "field": "order", "onCreate": true, "edit": {"create": true}}
        ]});
        let node = create_page_node(&schema, form, &catalog).expect("marked");
        assert!(node["props"].get("summaryFields").is_none());
        assert!(node["slots"].get("rail").is_none());
    }
}
