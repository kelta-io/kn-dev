//! The rules of record pages (spec p2/34 R3, R6, R9, R10, R11): which fields a record block may
//! place. The generic walk checks a node against its descriptor; these rules need the collection
//! the node sits under, so they run over the tree afterwards. A block whose `collection` is a
//! binding has no fields to check until it renders.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::catalog::{Catalog, CollectionField};
use crate::definition::Walk;
use crate::paths::{self, Fault};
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
/// The form's slot of draft line grids (kn-dev spec p8/32 R1a).
const LINES: &str = "lines";
/// A form's slot beside its fields (kn-dev spec p8/36 R42).
const RAIL: &str = "rail";
const RELATED_RECORD: &str = "kn.related-record";
const RECORD_LIST: &str = "kn.record-list";

/// The header's lists of values (kn-dev spec p8/40 R23).
const HEADER_LISTS: [&str; 3] = ["titleFields", "metaFields", "highlightFields"];
/// How many relationships a header value follows (R23).
const HEADER_HOPS: usize = 2;
/// How many a related record's value follows, from the related record (R24).
const RELATED_HOPS: usize = 1;
/// How many a list column follows (R36).
const COLUMN_HOPS: usize = 1;
// The value inputs that are a form's field controls when they name a `field` (kn-dev spec p2/45 R5).
const TOGGLE_INPUT: &str = "kn.toggle-input";
const SLIDER_INPUT: &str = "kn.slider-input";
const TAG_INPUT: &str = "kn.tag-input";
const SCAN_INPUT: &str = "kn.scan-input";

const UNKNOWN: &str = "VIEW_FIELD_UNKNOWN";
const DUPLICATE: &str = "VIEW_FIELD_DUPLICATE";
const MISSING: &str = "VIEW_FORM_REQUIRED_FIELD_MISSING";
const WHEN_SCOPE: &str = "VIEW_WHEN_SCOPE";
const WHEN_INVALID: &str = "VIEW_WHEN_INVALID";
const WHEN_REQUIRED_HIDDEN: &str = "VIEW_WHEN_REQUIRED_HIDDEN";
const FORMULA_INVALID: &str = "VIEW_FORMULA_INVALID";
const PROP_INVALID: &str = "VIEW_PROP_INVALID";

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

/// Kn-dev spec p8/29 R3, p8/40 R25: each path the record blocks of `definition` read, with the
/// literal collection it starts from. A `kn.related-record`'s `fields` start with its `field`
/// (`person.` alone when it names none). A caller loads the targets on the way into its
/// [`Catalog`] ([`crate::missing_targets`]).
pub fn record_paths(definition: &Value) -> Vec<(String, String)> {
    fn walk(node: &Value, detail: Option<&str>, out: &mut Vec<(String, String)>) {
        let key = component(node);
        // The node's own `visibleWhen` reads the block around it.
        let mut read: Vec<String> = node
            .get("visibleWhen")
            .and_then(Value::as_str)
            .map(paths::formula_paths)
            .unwrap_or_default();
        let detail = if matches!(key, Some(RECORD_DETAIL | RECORD_FORM)) {
            literal(node, "collection")
        } else {
            detail
        };
        match key {
            Some(RECORD_HEADER) => {
                for list in HEADER_LISTS {
                    read.extend(entry_paths(node, list));
                }
            }
            Some(RELATED_RECORD) => {
                if let Some(field) = literal(node, "field") {
                    read.push(format!("{field}."));
                    read.extend(
                        entry_paths(node, "fields")
                            .into_iter()
                            .map(|path| format!("{field}.{path}")),
                    );
                }
            }
            Some(RECORD_LIST) => {
                if let Some(collection) = literal(node, "collection") {
                    out.extend(
                        entry_paths(node, "columns")
                            .into_iter()
                            .filter(|path| paths::is_path(path))
                            .map(|path| (collection.to_owned(), path)),
                    );
                }
            }
            _ => {}
        }
        if let Some(collection) = detail {
            out.extend(read.into_iter().map(|path| (collection.to_owned(), path)));
        }
        for (inner, _) in children(node, "") {
            walk(inner, detail, out);
        }
    }
    let mut out = Vec::new();
    for node in definition.get("nodes").and_then(Value::as_array).into_iter().flatten() {
        walk(node, None, &mut out);
    }
    out.retain(|(_, path)| paths::is_path(path));
    out
}

/// The names, paths and formulas' paths of a list prop.
fn entry_paths(node: &Value, list: &str) -> Vec<String> {
    let mut out = Vec::new();
    for entry in prop(node, list).and_then(Value::as_array).into_iter().flatten() {
        if let Some(path) = entry.as_str().or_else(|| entry.get("path")?.as_str()) {
            out.push(path.to_owned());
        } else if let Some(formula) = entry.get("formula").and_then(Value::as_str) {
            out.extend(paths::formula_paths(formula));
        }
    }
    out
}

/// One record block's walk: its fields, and the names placed so far.
struct Page<'a, 'c> {
    fields: BTreeMap<&'c str, &'c CollectionField>,
    catalog: &'c dyn Catalog,
    placed: BTreeSet<&'a str>,
    /// The page's collection, and the pointer of its `kn.record-detail` (a form reads no path).
    collection: &'a str,
    detail: Option<String>,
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
    for list in HEADER_LISTS {
        values(
            node,
            list,
            &props,
            &Start {
                collection: page.collection,
                prefix: "",
                hops: HEADER_HOPS,
                missing: "This field is not part of the collection",
            },
            page,
            walk,
        );
    }
}

/// Where a list of values starts: the collection, the page's own path to it, and how many
/// relationships a value follows from there.
struct Start<'s> {
    collection: &'s str,
    prefix: &'s str,
    hops: usize,
    missing: &'s str,
}

/// Kn-dev spec p8/40 R16, R25, R26: each value of `list` is a name, a path, or a formula, over
/// the records of `start.collection`. Each shape is the props schema's finding.
fn values(node: &Value, list: &str, props: &str, start: &Start<'_>, page: &Page<'_, '_>, walk: &mut Walk<'_>) {
    let at = child(props, list);
    for (index, entry) in prop(node, list)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let at = format!("{at}/{index}");
        let named = match entry {
            Value::String(name) => Some((name.as_str(), at.clone())),
            entry => entry
                .get("path")
                .and_then(Value::as_str)
                .map(|path| (path, child(&at, "path"))),
        };
        if let Some((path, pointer)) = named {
            if field_path(start.collection, path, start.hops, &pointer, start.missing, false, walk) {
                reads(page, walk, &at, &[format!("{}{path}", start.prefix)]);
            }
        } else if let Some(expression) = entry.get("formula").and_then(Value::as_str) {
            formula(
                &Reader {
                    collection: start.collection,
                    related: true,
                    boolean: false,
                },
                expression,
                &child(&at, "formula"),
                walk,
            );
            let read: Vec<String> = paths::formula_paths(expression)
                .into_iter()
                .map(|path| format!("{}{path}", start.prefix))
                .collect();
            reads(page, walk, &at, &read);
        }
    }
}

/// R25: every name of `path` but the last is a reference to one collection, and a path ends on a
/// field that is none. True when it holds. `lenient` reports a warning whatever the view's state.
fn field_path(
    collection: &str,
    path: &str,
    hops: usize,
    at: &str,
    missing: &str,
    lenient: bool,
    walk: &mut Walk<'_>,
) -> bool {
    let catalog = walk.input.catalog;
    let count = paths::relationships(path).count();
    let hops = hops.min(catalog.path_limits().depth);
    let invalid = |message: &str, walk: &mut Walk<'_>| {
        let severity = if lenient { Severity::Warning } else { Severity::Error };
        walk.report.push(severity, PROP_INVALID, at, message);
        false
    };
    if count > hops {
        return invalid(&format!("A path here follows at most {hops} relationships"), walk);
    }
    match paths::follow(catalog, collection, path) {
        Ok(Some(end)) if count > 0 && end.references.is_some() => {
            invalid("A path ends on a field of the related record, not on a reference", walk)
        }
        Ok(_) => true,
        Err(Fault::Unknown) if lenient => {
            walk.report.push(Severity::Warning, UNKNOWN, at, missing);
            false
        }
        Err(Fault::Unknown) => {
            walk.reference(UNKNOWN, at, missing);
            false
        }
        Err(Fault::NotAReference) => invalid("A path follows only references to one collection", walk),
    }
}

/// R26: the relationship paths one record page reads, prefixes counted, stay within
/// `query.include.max-paths`; the entry that passes it is refused.
fn reads(page: &Page<'_, '_>, walk: &mut Walk<'_>, at: &str, read: &[String]) {
    if let Some(detail) = &page.detail {
        count(detail, walk, at, read);
    }
}

fn count(detail: &str, walk: &mut Walk<'_>, at: &str, read: &[String]) {
    let most = walk.input.catalog.path_limits().paths;
    let page = walk.includes.entry(detail.to_owned()).or_default();
    let before = page.len();
    page.extend(
        read.iter()
            .flat_map(|path| paths::relationships(path))
            .map(str::to_owned),
    );
    let after = page.len();
    if after > most && after > before {
        walk.report.error(
            PROP_INVALID,
            at,
            &format!("A record page reads at most {most} relationship paths"),
        );
    }
}

/// Kn-dev spec p8/40 R36: a `kn.record-list` column that is a path, against the list's literal
/// collection. In a view that exists already it is a warning.
fn list_columns(node: &Value, at: &str, walk: &mut Walk<'_>) {
    let Some(collection) = literal(node, "collection") else {
        return;
    };
    if walk.input.catalog.collection_fields(collection).is_none() {
        return;
    }
    let columns = child(&child(at, "props"), "columns");
    let mut read = BTreeSet::new();
    let most = walk.input.catalog.path_limits().paths;
    let lenient = walk.input.existing;
    for (index, name) in prop(node, "columns")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let Some(path) = name.as_str().filter(|name| paths::is_path(name)) else {
            continue;
        };
        let pointer = format!("{columns}/{index}");
        let missing = "This field is not part of the collection";
        if field_path(collection, path, COLUMN_HOPS, &pointer, missing, lenient, walk) {
            let before = read.len();
            read.extend(paths::relationships(path));
            if read.len() > most && read.len() > before {
                let severity = if lenient { Severity::Warning } else { Severity::Error };
                walk.report.push(
                    severity,
                    PROP_INVALID,
                    &pointer,
                    &format!("A list reads at most {most} relationship paths"),
                );
            }
        }
    }
}

/// Kn-dev spec p8/29 R3: `field` is a field of the record's collection that references one
/// collection (`VIEW_PROP_INVALID` otherwise), and each of `fields` is a value of that target
/// (kn-dev spec p8/40 R24). A target the catalog does not hold has no names to check.
fn related_record(node: &Value, at: &str, page: &Page<'_, '_>, walk: &mut Walk<'_>) {
    let props = child(at, "props");
    let Some(name) = literal(node, "field") else {
        return;
    };
    let pointer = child(&props, "field");
    page.known(name, &pointer, walk);
    let Some(found) = page.fields.get(name) else {
        return;
    };
    let Some(target) = found.references.as_deref() else {
        walk.report.error(
            "VIEW_PROP_INVALID",
            pointer,
            "This field is not a reference to one collection",
        );
        return;
    };
    if page.catalog.collection_fields(target).is_none() {
        return;
    }
    // R26: the block reads its own reference too.
    let prefix = format!("{name}.");
    reads(page, walk, &pointer, std::slice::from_ref(&prefix));
    values(
        node,
        "fields",
        &props,
        &Start {
            collection: target,
            prefix: &prefix,
            hops: RELATED_HOPS,
            missing: "This field is not part of the referenced collection",
        },
        page,
        walk,
    );
}

/// A related list's `field` references `owner`, the collection of its nearest record page or
/// form (kn-dev spec p8/32 R1: `None` for a form whose collection is a binding).
fn related(node: &Value, at: &str, owner: Option<&str>, page: &Page<'_, '_>, walk: &mut Walk<'_>) {
    let (Some(collection), Some(field)) = (literal(node, "collection"), literal(node, "field")) else {
        return;
    };
    let target = page
        .catalog
        .collection_fields(collection)
        .and_then(|fields| fields.iter().find(|item| item.name == field))
        .and_then(|item| item.references.as_deref());
    if owner.is_some() && target != owner {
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
                walk.report.error(INVALID, field_at, "A count measures no field");
            }
            (Some("count") | None, None) => {}
            (Some(_), None) => {
                walk.report.error(INVALID, entry_at, "This measure needs a field");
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
                    walk.report
                        .error(INVALID, field_at, "_aggregate does not take this measure of this field");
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

fn tree<'a>(
    node: &'a Value,
    at: &str,
    columns: Option<u64>,
    owner: Option<&'a str>,
    page: &mut Page<'a, '_>,
    walk: &mut Walk<'_>,
) {
    let mut columns = columns;
    let mut owner = owner;
    let outer = page.detail.clone();
    match component(node) {
        Some(RECORD_DETAIL) => page.detail = Some(at.to_owned()),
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
        Some(RELATED_LIST) => related(node, at, owner, page, walk),
        // A form inside a page (a drawer's create): its lines reference the form's records.
        Some(RECORD_FORM) => {
            owner = literal(node, "collection");
            page.detail = None;
        }
        Some(RELATED_RECORD) => related_record(node, at, page, walk),
        _ => {}
    }
    for (inner, pointer) in children(node, at) {
        tree(inner, &pointer, columns, owner, page, walk);
    }
    page.detail = outer;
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
        fields: fields.iter().map(|field| (field.name.as_str(), field)).collect(),
        catalog,
        placed: BTreeSet::new(),
        collection,
        detail: (!form).then(|| at.to_owned()),
    };
    let inner = children(node, at);
    // A form with no layout renders the generated one, which holds every field (spec p2/41: the
    // seeded setup forms place none). Its `lines` are drawn under the fields and its `rail` beside
    // them, so neither is a layout (kn-dev specs p8/32 R1a, p8/36 R42).
    let slots = child(at, "slots");
    let beside = [LINES, RAIL].map(|slot| format!("{}/", child(&slots, slot)));
    let laid_out = inner
        .iter()
        .any(|(_, pointer)| !beside.iter().any(|slot| pointer.starts_with(slot)));
    for (inner, pointer) in inner {
        tree(inner, &pointer, None, Some(collection), &mut page, walk);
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
        placement(node, &pointer, false, false, walk);
        conditions(node, &pointer, None, false, walk);
        lists(node, &pointer, walk);
    }
}

/// Every `kn.record-list` of the view, wherever it stands.
fn lists(node: &Value, at: &str, walk: &mut Walk<'_>) {
    if component(node) == Some(RECORD_LIST) {
        list_columns(node, at, walk);
    }
    for (inner, pointer) in children(node, at) {
        lists(inner, &pointer, walk);
    }
}

/// The record block a node's `visibleWhen` reads (kn-dev spec p8/24 R2): its literal collection
/// (`None` for a binding), whether it is a form, and its pointer.
#[derive(Clone)]
struct Block<'a> {
    collection: Option<&'a str>,
    form: bool,
    at: String,
}

/// Kn-dev spec p8/24 R3, R4, R17: every `visibleWhen`, against the nearest enclosing record
/// block. `hidden` says a node above, within the block, has a condition.
fn conditions<'a>(node: &'a Value, at: &str, block: Option<Block<'a>>, hidden: bool, walk: &mut Walk<'a>) {
    let key = component(node);
    let when = key.and_then(|_| node.get("visibleWhen"));
    let mut hidden = hidden;
    if let Some(when) = when {
        let pointer = child(at, "visibleWhen");
        match block.as_ref().and_then(|block| Some((block, block.collection?))) {
            Some((block, collection)) => {
                hidden = true;
                if let Some(when) = when.as_str().filter(|when| !when.trim().is_empty()) {
                    // R41: a page reads the related records; a form reads none.
                    let reader = Reader {
                        collection,
                        related: !block.form,
                        boolean: true,
                    };
                    formula(&reader, when, &pointer, walk);
                    if !block.form {
                        count(&block.at, walk, &pointer, &paths::formula_paths(when));
                    }
                }
            }
            None => walk.reference(
                WHEN_SCOPE,
                &pointer,
                "visibleWhen is for a block of a record page or form that names its collection",
            ),
        }
    }
    if hidden
        && let Some(block) = block.as_ref().filter(|block| block.form)
        && let Some(collection) = block.collection
        && matches!(
            key,
            Some(RECORD_CONTROL | TOGGLE_INPUT | SLIDER_INPUT | TAG_INPUT | SCAN_INPUT)
        )
        && let Some(name) = literal(node, "field")
        && walk.input.catalog.collection_fields(collection).is_some_and(|fields| {
            fields
                .iter()
                .any(|field| field.name == name && field.must_supply && !field.conditional)
        })
    {
        walk.reference(
            WHEN_REQUIRED_HIDDEN,
            at,
            "A form cannot hide a required field: use the field's applicableWhen",
        );
    }
    let inside = match key {
        Some(kind @ (RECORD_DETAIL | RECORD_FORM)) => Some(Block {
            collection: literal(node, "collection"),
            form: kind == RECORD_FORM,
            at: at.to_owned(),
        }),
        _ => block,
    };
    // A block's own condition hides the whole block, not fields of a form that is shown.
    let hidden = hidden && !matches!(key, Some(RECORD_DETAIL | RECORD_FORM));
    for (inner, pointer) in children(node, at) {
        conditions(inner, &pointer, inside.clone(), hidden, walk);
    }
}

/// Who reads a formula: over which collection, whether its surface reads related records (kn-dev
/// spec p8/40 R41), and whether it is a condition.
struct Reader<'r> {
    collection: &'r str,
    related: bool,
    boolean: bool,
}

/// Kn-dev spec p8/24 R4, p8/40 R25: `expression` compiles over `reader.collection` and reads no
/// protected field; a condition is BOOLEAN. A catalog that does not know the collection checks
/// nothing.
fn formula(reader: &Reader<'_>, expression: &str, at: &str, walk: &mut Walk<'_>) {
    let catalog = walk.input.catalog;
    let Some(fields) = catalog.collection_fields(reader.collection) else {
        return;
    };
    let Some(problem) = paths::compile(
        catalog,
        reader.collection,
        fields,
        expression,
        reader.related,
        reader.boolean,
    ) else {
        return;
    };
    let before = walk.report.diagnostics.len();
    if reader.boolean {
        walk.reference(WHEN_INVALID, at, "visibleWhen is not a BOOLEAN formula over the record");
    } else {
        walk.reference(FORMULA_INVALID, at, "This is not a formula over the record");
    }
    if let Some(added) = walk.report.diagnostics.get_mut(before) {
        added.formula = problem;
    }
}

/// Kn-dev spec p8/11 R2: a field, a header and a related list show the record of their nearest
/// `kn.record-detail` (kn-ui-core `record_page.rs` `detail_of`), so each needs one as an ancestor,
/// through nodes or slots; a related list may sit in a `kn.record-form` too, where it is a draft
/// grid (kn-dev spec p8/32 R1). `kn.record-section` is a container and is not refused itself, and
/// `kn.record-control` keeps its own rule (an input outside a `kn.record-form`).
fn placement(node: &Value, at: &str, in_detail: bool, in_form: bool, walk: &mut Walk<'_>) {
    let key = component(node);
    let placed = match key {
        Some(RECORD_FIELD | RECORD_HEADER | RELATED_RECORD) => in_detail,
        Some(RELATED_LIST) => in_detail || in_form,
        _ => true,
    };
    if !placed {
        walk.report.error(
            "VIEW_COMPONENT_PLACEMENT",
            at,
            "This block shows the record of an enclosing kn.record-detail",
        );
    }
    let in_detail = in_detail || key == Some(RECORD_DETAIL);
    let in_form = in_form || key == Some(RECORD_FORM);
    for (inner, pointer) in children(node, at) {
        placement(inner, &pointer, in_detail, in_form, walk);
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use core_formula::ValueType;
    use serde_json::{Value, json};

    use crate::catalog::{CollectionField, Descriptor, Metric, ModuleRoute, Slot};
    use crate::{Area, Catalog, Input, Limits, Report, validate};

    /// The seeded catalog and one collection, `jobs`.
    struct Jobs {
        components: BTreeMap<String, Descriptor>,
        fields: Vec<CollectionField>,
        /// The collection `shifts`, a job's lines.
        lines: Vec<CollectionField>,
    }

    impl Catalog for Jobs {
        fn component(&self, key: &str) -> Option<&Descriptor> {
            self.components.get(key)
        }
        fn route(&self, _name: &str) -> bool {
            true
        }
        fn adapter(&self, _adapter: &str, _operation: &str) -> bool {
            false
        }
        fn flow(&self, _name: &str) -> bool {
            true
        }
        fn module_route(&self, _module: &str, _route: &str) -> Option<ModuleRoute> {
            None
        }
        fn metric(&self, _name: &str) -> Option<Metric> {
            None
        }
        fn field_type(&self, _collection: &str, _field: &str) -> Option<ValueType> {
            None
        }
        fn collection_fields(&self, collection: &str) -> Option<&[CollectionField]> {
            match collection {
                "jobs" => Some(self.fields.as_slice()),
                "shifts" => Some(self.lines.as_slice()),
                _ => None,
            }
        }
    }

    fn jobs() -> Jobs {
        let records: Value =
            serde_json::from_str(include_str!("../../../metadata/system/records/components.json")).unwrap();
        let components = records["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| {
                let descriptor = Descriptor::from_record(record).unwrap();
                (descriptor.key.clone(), descriptor)
            })
            .collect();
        let field = |name: &str| CollectionField {
            name: name.to_owned(),
            ..CollectionField::default()
        };
        let fields = vec![
            field("status"),
            CollectionField {
                value_type: Some(ValueType::Number),
                ..field("openShifts")
            },
            CollectionField {
                protected: true,
                ..field("secret")
            },
            CollectionField {
                must_supply: true,
                ..field("title")
            },
            CollectionField {
                must_supply: true,
                conditional: true,
                ..field("reason")
            },
        ];
        let lines = vec![
            CollectionField {
                must_supply: true,
                references: Some("jobs".to_owned()),
                ..field("job")
            },
            CollectionField {
                must_supply: true,
                ..field("hours")
            },
            CollectionField {
                references: Some("sites".to_owned()),
                ..field("site")
            },
        ];
        Jobs {
            components,
            fields,
            lines,
        }
    }

    /// Kn-dev spec p8/40 R3, R5: every prop these rules check as a field says so in its schema, with
    /// the relationships the check follows, so the picker offers what a save takes.
    #[test]
    fn every_checked_field_prop_is_annotated() {
        use super::{COLUMN_HOPS, HEADER_HOPS, RELATED_HOPS};
        let checked = [
            ("kn.record-field", "/field", 0),
            ("kn.record-control", "/field", 0),
            ("kn.toggle-input", "/field", 0),
            ("kn.slider-input", "/field", 0),
            ("kn.tag-input", "/field", 0),
            ("kn.scan-input", "/field", 0),
            ("kn.record-header", "/avatarField", 0),
            ("kn.record-header", "/statusField", 0),
            ("kn.record-header", "/titleFields/items", HEADER_HOPS),
            ("kn.record-header", "/metaFields/items", HEADER_HOPS),
            ("kn.record-header", "/highlightFields/items", HEADER_HOPS),
            ("kn.related-record", "/field", 0),
            ("kn.related-record", "/fields/items", RELATED_HOPS),
            ("kn.related-list", "/field", 0),
            ("kn.related-list", "/orderField", 0),
            ("kn.related-list", "/parentField", 0),
            ("kn.related-list", "/sortField", 0),
            ("kn.related-list", "/columns/items", 0),
            ("kn.related-list", "/totals/items/properties/field", 0),
            ("kn.record-list", "/columns/items", COLUMN_HOPS),
        ];
        let catalog = jobs();
        for (key, prop, hops) in checked {
            let schema = &catalog.components[key].props_schema["properties"];
            let annotation = schema
                .pointer(&format!("{prop}/x-kn-field"))
                .unwrap_or_else(|| panic!("{key}{prop} has no x-kn-field"));
            assert_eq!(
                annotation.get("hops").and_then(Value::as_u64).unwrap_or(0),
                hops as u64,
                "{key}{prop}"
            );
        }
    }

    fn check(node: &Value) -> Report {
        let definition = json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [node]});
        let catalog = jobs();
        validate(&Input {
            definition: &definition,
            published: true,
            area: Area::App,
            catalog: &catalog,
            limits: Limits::default(),
            required_renderers: &[],
            existing: false,
            report_layout: false,
        })
    }

    fn node(catalog: &Jobs, id: &str, key: &str, props: &Value, slots: &Value) -> Value {
        json!({"kind": "component", "id": id, "type": key,
               "componentVersion": catalog.components[key].version, "props": props,
               "slots": slots, "events": {}})
    }

    fn detail(when: &str, collection: &Value) -> Value {
        let catalog = jobs();
        let mut section = node(&catalog, "s", "kn.record-section", &json!({}), &json!({"children": []}));
        section["visibleWhen"] = Value::from(when);
        node(
            &catalog,
            "d",
            "kn.record-detail",
            &json!({"collection": collection, "id": {"$route": "id"}}),
            &json!({"tabs": [section]}),
        )
    }

    fn codes(report: &Report) -> Vec<(&str, String)> {
        report
            .diagnostics
            .iter()
            .map(|item| {
                let inner = item
                    .formula
                    .iter()
                    .map(|d| d.code.as_str())
                    .collect::<Vec<_>>()
                    .join(",");
                (item.code, inner)
            })
            .collect()
    }

    /// kn-dev spec p8/24 R2, R4: the formula is BOOLEAN over the collection's fields alone and
    /// reads no protected one; a bound collection has no fields to check.
    #[test]
    fn visible_when_compiles_against_the_collection() {
        let jobs_collection = json!("jobs");
        for when in [
            "status == 'Open'",
            "openShifts > 0",
            "ISBLANK(status) || openShifts > 2",
        ] {
            let report = check(&detail(when, &jobs_collection));
            assert!(report.valid(), "{when}: {:?}", report.diagnostics);
        }
        for (when, inner) in [
            ("missing == 'x'", "UNKNOWN_FIELD"),
            ("openShifts + 1", "TYPE"),
            ("secret == 'x'", "PROTECTED_FIELD"),
        ] {
            let report = check(&detail(when, &jobs_collection));
            assert_eq!(codes(&report), [("VIEW_WHEN_INVALID", inner.to_owned())], "{when}");
            assert_eq!(report.diagnostics[0].pointer, "/nodes/0/slots/tabs/0/visibleWhen");
        }
        let report = check(&detail("true", &json!({"$route": "collection"})));
        assert_eq!(codes(&report), [("VIEW_WHEN_SCOPE", String::new())]);
    }

    /// R17: a form keeps every required field reachable.
    #[test]
    fn required_field_under_a_hidden_form_node_is_refused() {
        let catalog = jobs();
        let control =
            |id: &str, field: &str| node(&catalog, id, "kn.record-control", &json!({"field": field}), &json!({}));
        let form = |conditional: &str| {
            let mut section = node(
                &catalog,
                "s",
                "kn.record-section",
                &json!({}),
                &json!({"children": [control("c", conditional)]}),
            );
            section["visibleWhen"] = Value::from("status == 'Open'");
            let other = if conditional == "title" { "status" } else { "title" };
            let mut sections = vec![control("o", other), section];
            if conditional != "reason" {
                sections.push(control("r", "reason"));
            }
            check(&node(
                &catalog,
                "f",
                "kn.record-form",
                &json!({"collection": "jobs"}),
                &json!({"sections": sections}),
            ))
        };
        assert_eq!(codes(&form("title")), [("VIEW_WHEN_REQUIRED_HIDDEN", String::new())]);
        assert!(form("reason").valid(), "an applicableWhen field may be hidden");
        assert!(form("openShifts").valid());
    }

    /// Kn-dev spec p8/32 R1, R1a, R2: a related list sits in a form (a slot or a section), its
    /// field targets the form's collection, `lines` alone is no layout, and a grid that adds rows
    /// shows the line's required fields.
    #[test]
    fn related_list_in_a_form_is_checked() {
        let mut catalog = jobs();
        // The form's `lines` slot, when the shipped descriptor predates it.
        let form = catalog.components.get_mut("kn.record-form").unwrap();
        if !form.slots.iter().any(|slot| slot.name == "lines") {
            form.slots.push(Slot {
                name: "lines".to_owned(),
                multiple: true,
                conditional: false,
                accepts: Some(vec!["kn.related-list".to_owned()]),
            });
        }
        let lines = |field: &str, columns: &[&str]| {
            node(
                &catalog,
                "l",
                "kn.related-list",
                &json!({"collection": "shifts", "field": field, "create": true, "columns": columns}),
                &json!({}),
            )
        };
        let check = |nodes: Value| {
            let definition = json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [nodes]});
            validate(&Input {
                definition: &definition,
                published: true,
                area: Area::App,
                catalog: &catalog,
                limits: Limits::default(),
                required_renderers: &[],
                existing: false,
                report_layout: false,
            })
        };
        let form = |slots: Value| node(&catalog, "f", "kn.record-form", &json!({"collection": "jobs"}), &slots);
        let found = |report: &Report| -> Vec<(&str, String)> {
            report
                .diagnostics
                .iter()
                .map(|item| (item.code, item.pointer.clone()))
                .collect()
        };

        // `jobs` requires `title` and `reason`, but a form of lines alone keeps its flat fields.
        let report = check(form(json!({"lines": [lines("job", &["hours"])]})));
        assert_eq!(found(&report), []);

        // A section is a layout: the required fields are checked, and the list is admitted there.
        let section = node(
            &catalog,
            "s",
            "kn.record-section",
            &json!({}),
            &json!({"children": [lines("job", &["hours"])]}),
        );
        let report = check(form(json!({"sections": [section]})));
        let missing = (super::MISSING, "/nodes/0".to_owned());
        assert_eq!(found(&report), [missing.clone(), missing]);

        let at = "/nodes/0/slots/lines/0";
        let report = check(form(json!({"lines": [lines("site", &["hours", "job"])]})));
        assert_eq!(found(&report), [(super::UNKNOWN, format!("{at}/props/field"))]);

        let report = check(form(json!({"lines": [lines("job", &["site"])]})));
        assert_eq!(found(&report), [(super::MISSING, at.to_owned())]);

        // A create form inside a record page: the lines reference the form's records.
        let detail = |inner: Value| {
            node(
                &catalog,
                "d",
                "kn.record-detail",
                &json!({"collection": "shifts", "id": {"$route": "id"}}),
                &json!({"body": [inner]}),
            )
        };
        let report = check(detail(form(json!({"lines": [lines("job", &["hours"])]}))));
        assert_eq!(found(&report), []);

        // Outside a page and a form there is no record.
        let report = check(lines("job", &["hours"]));
        assert_eq!(found(&report), [("VIEW_COMPONENT_PLACEMENT", "/nodes/0".to_owned())]);
    }
}
