//! The rules of record pages (spec p2/34 R3, R6, R9, R10, R11): which fields a record block may
//! place. The generic walk checks a node against its descriptor; these rules need the collection
//! the node sits under, so they run over the tree afterwards. A block whose `collection` is a
//! binding has no fields to check until it renders.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::catalog::{Catalog, CollectionField};
use crate::definition::Walk;
use crate::{Severity, child};

/// The record page block.
pub const RECORD_DETAIL: &str = "kn.record-detail";
/// The record form block.
pub const RECORD_FORM: &str = "kn.record-form";
const RECORD_SECTION: &str = "kn.record-section";
const RECORD_FIELD: &str = "kn.record-field";
const RECORD_CONTROL: &str = "kn.record-control";
const RECORD_HEADER: &str = "kn.record-header";
const RELATED_LIST: &str = "kn.related-list";
// The value inputs that are a form's field controls when they name a `field` (kn-dev spec p2/45 R5).
const TOGGLE_INPUT: &str = "kn.toggle-input";
const SLIDER_INPUT: &str = "kn.slider-input";
const TAG_INPUT: &str = "kn.tag-input";
const SCAN_INPUT: &str = "kn.scan-input";

const UNKNOWN: &str = "VIEW_FIELD_UNKNOWN";
const DUPLICATE: &str = "VIEW_FIELD_DUPLICATE";
const MISSING: &str = "VIEW_FORM_REQUIRED_FIELD_MISSING";

fn component(node: &Value) -> Option<&str> {
    (node.get("kind")?.as_str()? == "component")
        .then(|| node.get("type")?.as_str())
        .flatten()
}

fn prop<'a>(node: &'a Value, name: &str) -> Option<&'a Value> {
    node.get("props")?.get(name)
}

fn literal<'a>(node: &'a Value, name: &str) -> Option<&'a str> {
    prop(node, name)?.as_str()
}

/// Every child node of `node`, with its pointer.
fn children<'a>(node: &'a Value, at: &str) -> Vec<(&'a Value, String)> {
    let Some(slots) = node.get("slots").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name, value) in slots {
        let slot = child(&child(at, "slots"), name);
        match value {
            Value::Array(nodes) => {
                out.extend(
                    nodes
                        .iter()
                        .enumerate()
                        .map(|(index, node)| (node, format!("{slot}/{index}"))),
                );
            }
            Value::Null => {}
            node => out.push((node, slot)),
        }
    }
    out
}

/// Depth first over `nodes`, stopping at the first node `visit` answers for.
fn find<'a, T>(nodes: &'a [Value], visit: &impl Fn(&'a Value) -> Option<T>) -> Option<T> {
    nodes.iter().find_map(|node| {
        visit(node).or_else(|| {
            let inner: Vec<&Value> = children(node, "").into_iter().map(|(node, _)| node).collect();
            inner
                .into_iter()
                .find_map(|node| find(std::slice::from_ref(node), visit))
        })
    })
}

/// The root data block of a page: the first `block` node, depth first (spec p2/34 R3).
pub fn is_record_page(definition: &Value, block: &str, collection: &str) -> bool {
    let nodes = definition.get("nodes").and_then(Value::as_array);
    let root = nodes.and_then(|nodes| find(nodes, &|node| (component(node) == Some(block)).then_some(node)));
    root.is_some_and(|node| {
        literal(node, "collection") == Some(collection)
            && prop(node, "id").and_then(|id| id.get("$route")).and_then(Value::as_str) == Some("id")
    })
}

/// The literal collections the record blocks and the `record`, `query` and `aggregate` sources of
/// `definition` name: what a caller loads into its [`Catalog`] before [`crate::validate`].
pub fn record_collections(definition: &Value) -> BTreeSet<String> {
    fn walk(node: &Value, out: &mut BTreeSet<String>) {
        if matches!(component(node), Some(RECORD_DETAIL | RECORD_FORM | RELATED_LIST))
            && let Some(collection) = literal(node, "collection")
        {
            out.insert(collection.to_owned());
        }
        for (inner, _) in children(node, "") {
            walk(inner, out);
        }
    }
    let mut out = BTreeSet::new();
    for node in definition.get("nodes").and_then(Value::as_array).into_iter().flatten() {
        walk(node, &mut out);
    }
    // An aggregate source's fields are checked against its collection too (kn-dev spec p2/43 R11).
    for source in definition
        .get("sources")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|map| map.values())
    {
        // A record or query source's path names its fields too (kn-dev spec p8/11 R1).
        if matches!(
            source.get("kind").and_then(Value::as_str),
            Some("aggregate" | "record" | "query")
        ) && let Some(collection) = source.get("collection").and_then(Value::as_str)
        {
            out.insert(collection.to_owned());
        }
    }
    out
}

/// One record block's walk: its fields, and the names placed so far.
struct Page<'a, 'c> {
    collection: &'a str,
    fields: BTreeMap<&'c str, &'c CollectionField>,
    catalog: &'c dyn Catalog,
    placed: BTreeSet<&'a str>,
}

impl<'a> Page<'_, 'a> {
    /// A name that is not a field of the collection.
    fn known(&self, name: &str, at: &str, walk: &mut Walk<'_>) {
        if !self.fields.contains_key(name) {
            walk.reference(UNKNOWN, at, "This field is not part of the collection");
        }
    }
}

fn place<'a>(name: &'a str, at: &str, page: &mut Page<'a, '_>, walk: &mut Walk<'_>) {
    page.known(name, at, walk);
    if !page.placed.insert(name) {
        walk.report
            .error(DUPLICATE, at, "A field is placed at most once in a view");
    }
}

fn header<'a>(node: &'a Value, at: &str, page: &Page<'a, '_>, walk: &mut Walk<'_>) {
    let props = child(at, "props");
    // Kn-dev spec ops/ui-ledger R22: `statusField` and `highlightFields` (1.2.0) name fields too.
    for single in ["avatarField", "statusField"] {
        if let Some(name) = literal(node, single) {
            page.known(name, &child(&props, single), walk);
        }
    }
    for list in ["titleFields", "metaFields", "highlightFields"] {
        for (index, name) in prop(node, list)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            if let Some(name) = name.as_str() {
                page.known(name, &format!("{}/{index}", child(&props, list)), walk);
            }
        }
    }
}

fn related(node: &Value, at: &str, page: &Page<'_, '_>, walk: &mut Walk<'_>) {
    let (Some(collection), Some(field)) = (literal(node, "collection"), literal(node, "field")) else {
        return;
    };
    let target = page
        .catalog
        .collection_fields(collection)
        .and_then(|fields| fields.iter().find(|item| item.name == field))
        .and_then(|item| item.references.as_deref());
    if target != Some(page.collection) {
        walk.reference(
            UNKNOWN,
            &child(&child(at, "props"), "field"),
            "This field is not a reference to the record's collection",
        );
    }
    if let Some(fields) = page.catalog.collection_fields(collection) {
        grid(node, at, collection, field, fields, walk);
    }
}

/// Kn-dev spec p8/15 R1, R2: the line grid's props (`kn.related-list` 1.2.0) against the child
/// collection `collection`, whose reference to the page's record is `field`. Every prop is a
/// literal (R3: none is bindable, so the generic walk refuses a binding and these checks read
/// only literals).
fn grid(node: &Value, at: &str, collection: &str, field: &str, fields: &[CollectionField], walk: &mut Walk<'_>) {
    const INVALID: &str = "VIEW_PROP_INVALID";
    let props = child(at, "props");
    let find = |name: &str| fields.iter().find(|item| item.name == name);
    let order = literal(node, "orderField");
    let parent = literal(node, "parentField");
    // A name the collection lacks is the reference finding; a known one is judged by its facts.
    let known = |name: &str, pointer: &str, walk: &mut Walk<'_>| {
        let found = find(name);
        if found.is_none() {
            walk.reference(UNKNOWN, pointer, "This field is not part of the collection");
        }
        found
    };
    if let Some(name) = parent {
        let pointer = child(&props, "parentField");
        if let Some(found) = known(name, &pointer, walk)
            && (found.references.as_deref() != Some(collection) || name == field)
        {
            walk.report.error(
                INVALID,
                pointer,
                "The parent field is the child collection's lookup to itself",
            );
        }
    }
    if let Some(name) = order {
        let pointer = child(&props, "orderField");
        if let Some(found) = known(name, &pointer, walk)
            && (!found.numeric || !found.stored || found.formula || name == field || Some(name) == parent)
        {
            walk.report.error(
                INVALID,
                pointer,
                "The order field is a stored numeric field, not the reference or the parent field",
            );
        }
        if literal(node, "sortField").is_some_and(|sort| sort != name) {
            walk.report.error(
                INVALID,
                child(&props, "sortField"),
                "With an order field, the rows sort by it",
            );
        }
    }
    if parent.is_none() {
        for name in ["maxDepth", "totalsOf"] {
            if prop(node, name).is_some() {
                walk.report
                    .error(INVALID, child(&props, name), "This prop needs a parent field");
            }
        }
    }
    let mut seen = BTreeSet::new();
    for (index, entry) in prop(node, "totals")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let entry_at = format!("{}/{index}", child(&props, "totals"));
        let measure = entry.get("measure").and_then(Value::as_str);
        let named = entry.get("field").and_then(Value::as_str);
        if !seen.insert((measure, named)) {
            walk.report
                .error(INVALID, entry_at.clone(), "Each total is one measure of one field");
        }
        let field_at = child(&entry_at, "field");
        match (measure, named) {
            (Some("count"), Some(_)) => {
                walk.report
                    .error(INVALID, field_at, "A count measures no field");
            }
            (Some("count") | None, None) => {}
            (Some(_), None) => {
                walk.report
                    .error(INVALID, entry_at, "This measure needs a field");
            }
            (measure, Some(name)) => {
                let Some(found) = known(name, &field_at, walk) else {
                    continue;
                };
                let fits = !found.formula
                    && match measure {
                        Some("sum" | "avg") => found.numeric,
                        Some("min" | "max") => found.ordered,
                        // Another measure is the props schema's finding.
                        _ => true,
                    };
                if !fits {
                    walk.report.error(
                        INVALID,
                        field_at,
                        "_aggregate does not take this measure of this field",
                    );
                }
            }
        }
    }
    // R2: with `create`, every field a write must supply has a cell, but the ones the grid fills.
    // No `columns`: the runtime adds them to the default columns.
    let creates = prop(node, "create").and_then(Value::as_bool) == Some(true);
    let Some(columns) = prop(node, "columns").and_then(Value::as_array) else {
        return;
    };
    if !creates {
        return;
    }
    let shown: BTreeSet<&str> = columns.iter().filter_map(Value::as_str).collect();
    let filled = [Some(field), parent, order];
    for item in fields.iter().filter(|item| item.must_supply) {
        let name = item.name.as_str();
        if !shown.contains(name) && !filled.contains(&Some(name)) {
            walk.report.push(
                if walk.input.published {
                    Severity::Error
                } else {
                    Severity::Warning
                },
                MISSING,
                at,
                "A grid that adds rows shows every required field",
            );
        }
    }
}

fn tree<'a>(node: &'a Value, at: &str, columns: Option<u64>, page: &mut Page<'a, '_>, walk: &mut Walk<'_>) {
    let mut columns = columns;
    match component(node) {
        Some(RECORD_FIELD | RECORD_CONTROL | TOGGLE_INPUT | SLIDER_INPUT | TAG_INPUT | SCAN_INPUT) => {
            if let Some(name) = literal(node, "field") {
                place(name, &child(&child(at, "props"), "field"), page, walk);
            }
            let span = prop(node, "span").and_then(Value::as_u64);
            if let (Some(span), Some(columns)) = (span, columns)
                && span > columns
            {
                walk.report.error(
                    "VIEW_PROP_INVALID",
                    child(&child(at, "props"), "span"),
                    "A field spans at most its section's columns",
                );
            }
        }
        Some(RECORD_SECTION) => {
            columns = Some(prop(node, "columns").and_then(Value::as_u64).unwrap_or(2));
        }
        Some(RECORD_HEADER) => header(node, at, page, walk),
        Some(RELATED_LIST) => related(node, at, page, walk),
        _ => {}
    }
    for (inner, pointer) in children(node, at) {
        tree(inner, &pointer, columns, page, walk);
    }
}

fn block<'a>(node: &'a Value, at: &str, form: bool, walk: &mut Walk<'a>) {
    let Some(collection) = literal(node, "collection") else {
        return;
    };
    let catalog = walk.input.catalog;
    let Some(fields) = catalog.collection_fields(collection) else {
        walk.reference(
            UNKNOWN,
            &child(&child(at, "props"), "collection"),
            "This collection does not exist",
        );
        return;
    };
    let mut page = Page {
        collection,
        fields: fields.iter().map(|field| (field.name.as_str(), field)).collect(),
        catalog,
        placed: BTreeSet::new(),
    };
    let inner = children(node, at);
    // A form with no layout renders the generated one, which holds every field (spec p2/41: the
    // seeded setup forms place none).
    let laid_out = !inner.is_empty();
    for (inner, pointer) in inner {
        tree(inner, &pointer, None, &mut page, walk);
    }
    if form && laid_out {
        for field in fields.iter().filter(|field| field.must_supply) {
            if !page.placed.contains(field.name.as_str()) {
                walk.report.push(
                    if walk.input.published {
                        Severity::Error
                    } else {
                        Severity::Warning
                    },
                    MISSING,
                    at,
                    "A form holds every required field, so it can save",
                );
            }
        }
    }
}

/// Runs the rules over `nodes`, at each outermost record block.
pub(crate) fn check<'a>(nodes: &'a [Value], at: &str, walk: &mut Walk<'a>) {
    for (index, node) in nodes.iter().enumerate() {
        let pointer = format!("{at}/{index}");
        visit(node, &pointer, walk);
        placement(node, &pointer, false, walk);
    }
}

/// Kn-dev spec p8/11 R2: a field, a header and a related list show the record of their nearest
/// `kn.record-detail` (kn-ui-core `record_page.rs` `detail_of`), so each needs one as an ancestor,
/// through nodes or slots. `kn.record-section` is a container and is not refused itself, and
/// `kn.record-control` keeps its own rule (an input outside a `kn.record-form`).
fn placement(node: &Value, at: &str, in_detail: bool, walk: &mut Walk<'_>) {
    let key = component(node);
    if !in_detail && matches!(key, Some(RECORD_FIELD | RECORD_HEADER | RELATED_LIST)) {
        walk.report.error(
            "VIEW_COMPONENT_PLACEMENT",
            at,
            "This block shows the record of an enclosing kn.record-detail",
        );
    }
    let in_detail = in_detail || key == Some(RECORD_DETAIL);
    for (inner, pointer) in children(node, at) {
        placement(inner, &pointer, in_detail, walk);
    }
}

fn visit<'a>(node: &'a Value, at: &str, walk: &mut Walk<'a>) {
    match component(node) {
        Some(RECORD_DETAIL) => block(node, at, false, walk),
        Some(RECORD_FORM) => block(node, at, true, walk),
        _ => {
            for (inner, pointer) in children(node, at) {
                visit(inner, &pointer, walk);
            }
        }
    }
}
