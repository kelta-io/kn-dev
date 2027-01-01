//! The walk over a definition.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::binding::{self, Position, is_binding};
use core_formula::ValueType;

use crate::catalog::{Catalog, Descriptor};
use crate::portability::{self, Refusal};
use crate::value::check;
use crate::{Limits, Report, Severity, child, forbidden, graph, is_name, record, state};

/// The nodes of a report's page alone (kn-dev spec p11/02 R37, R41): they read its one run.
const REPORT_NODES: [&str; 2] = ["kn.pivot", "kn.report-page"];
/// The nodes that put a report on another page, so never on a report's own (kn-dev spec p11/07 R1).
const REPORT_PLACES: [&str; 3] = [REPORT, "kn.record-reports", "kn.home-reports"];
/// The block that names a report of the workspace.
const REPORT: &str = "kn.report";
const INVALID: &str = "VIEW_INVALID";

/// `ui-views.area`. Any stored value but exactly `app` or `portal` reads as [`Area::Setup`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Area {
    /// The end-user app.
    App,
    /// The setup area (spec p2/41).
    Setup,
    /// The portal: the only views a `PORTAL` caller renders (kn-dev spec p5/10 C16).
    Portal,
}

/// What [`validate`] checks.
pub struct Input<'a> {
    /// The definition, any JSON.
    pub definition: &'a Value,
    /// Check as publishing would: references must resolve.
    pub published: bool,
    /// The view's area.
    pub area: Area,
    /// The catalog and the tenant's routes.
    pub catalog: &'a dyn Catalog,
    /// The effective limits.
    pub limits: Limits,
    /// `ui.portability.required-renderers` (kn-dev spec ops/ui-portability R7, R8).
    pub required_renderers: &'a [String],
    /// The view is stored already (kn-dev spec p8/40 R36): a list column's path that no longer
    /// holds is a warning.
    pub existing: bool,
    /// The definition is a report's layout (kn-dev spec p11/02 R41): the only place a source of
    /// kind `report` stands, since the page's one run fills it.
    pub report_layout: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct SourceFacts<'a> {
    pub(crate) control: bool,
    /// The source's `kind`, which fixes the shape of its result (kn-dev spec p8/11 R1).
    pub(crate) kind: &'a str,
    pub(crate) collection: &'a str,
    /// Its `select`. Empty when it names no field, so the read answers every field.
    pub(crate) select: &'a [Value],
    /// A query source's `include` (kn-dev spec p8/15 R28): the relationships whose
    /// `meta.label` its result carries (R32). Empty for every other source.
    pub(crate) include: &'a [Value],
}

/// The walk's state.
pub(crate) struct Walk<'a> {
    pub(crate) input: &'a Input<'a>,
    pub(crate) report: Report,
    pub(crate) state: BTreeMap<&'a str, &'a Value>,
    pub(crate) sources: BTreeMap<&'a str, SourceFacts<'a>>,
    pub(crate) edges: Vec<(String, String)>,
    actions: BTreeSet<&'a str>,
    ids: BTreeSet<String>,
    nodes: u64,
    /// State entries a node's initializer writes (kn-dev spec p2/43 R31): each at most once.
    initialized: BTreeSet<String>,
    /// The `kn.record-form`s the walk is inside, innermost last, each with its literal
    /// `collection` (kn-dev spec p2/45 R5: a value input's `field` is one of the form's).
    forms: Vec<Option<String>>,
    /// Kn-dev spec p8/28 R3, R5: how many `kn.drawer` nodes the walk is inside.
    drawer_depth: u32,
    /// Each `kn.drawer` node id, with whether it names an `openState`.
    drawers: BTreeMap<String, bool>,
    /// Kn-dev spec p8/30 R2: each `kn.record-pager`'s entry and its prop's pointer, and how many
    /// `kn.record-list`s write each entry (`selectState`).
    pagers: Vec<(String, String)>,
    selecting_lists: BTreeMap<String, u64>,
    /// Kn-dev spec p8/40 R26: each `kn.record-detail`'s relationship paths, by its pointer.
    pub(crate) includes: BTreeMap<String, BTreeSet<String>>,
    /// The view's compiled patterns, bounded together (kn-dev spec p8/37 R17b).
    patterns: std::rc::Rc<crate::pattern::Patterns>,
}

impl Walk<'_> {
    /// A cross-reference that does not resolve: a warning on a draft, an error on publish.
    pub(crate) fn reference(&mut self, code: &'static str, pointer: &str, message: &str) {
        let severity = if self.input.published {
            Severity::Error
        } else {
            Severity::Warning
        };
        self.report.push(severity, code, pointer, message);
    }
}

/// Runs every check of spec p2/29 R5 and R6 over `input`.
pub fn validate(input: &Input<'_>) -> Report {
    let mut report = Report::default();
    let Some(root) = input.definition.as_object() else {
        report.error(INVALID, "", "A definition is an object");
        return report;
    };
    if root.get("schemaVersion").and_then(Value::as_u64) != Some(1) {
        report.error(
            "VIEW_CONTRACT_UNSUPPORTED",
            "/schemaVersion",
            "This contract version is not supported",
        );
        return report;
    }
    let mut walk = Walk {
        input,
        report,
        state: BTreeMap::new(),
        sources: BTreeMap::new(),
        edges: Vec::new(),
        actions: BTreeSet::new(),
        ids: BTreeSet::new(),
        nodes: 0,
        initialized: BTreeSet::new(),
        forms: Vec::new(),
        drawer_depth: 0,
        drawers: BTreeMap::new(),
        pagers: Vec::new(),
        selecting_lists: BTreeMap::new(),
        includes: BTreeMap::new(),
        patterns: std::rc::Rc::default(),
    };
    for name in root.keys() {
        if !matches!(
            name.as_str(),
            "schemaVersion" | "state" | "sources" | "actions" | "nodes"
        ) {
            walk.report
                .error(INVALID, child("", name), "This member is not part of a definition");
        }
    }
    let empty = Map::new();
    let section = |name: &str, walk: &mut Walk<'_>| match root.get(name) {
        Some(Value::Object(members)) => Some(members),
        _ => {
            walk.report
                .error(INVALID, child("", name), "This section must be an object");
            None
        }
    };
    let state_map = section("state", &mut walk).unwrap_or(&empty);
    let source_map = section("sources", &mut walk).unwrap_or(&empty);
    let action_map = section("actions", &mut walk).unwrap_or(&empty);

    declare_state(state_map, &mut walk);
    declare_sources(source_map, &mut walk);
    walk.actions = action_map.keys().map(String::as_str).collect();
    for (name, source) in source_map {
        check_source(name, source, &mut walk);
    }
    if graph::has_cycle(&walk.edges) {
        walk.report.error(
            "VIEW_SOURCE_CYCLE",
            "/sources",
            "Sources may not depend on each other in a cycle",
        );
    }
    match root.get("nodes") {
        Some(Value::Array(nodes)) => {
            for (index, node) in nodes.iter().enumerate() {
                check_node(node, &format!("/nodes/{index}"), 1, &mut walk);
            }
            record::check(nodes, "/nodes", &mut walk);
            pager_rules(&mut walk);
        }
        _ => walk.report.error(INVALID, "/nodes", "Nodes must be a list"),
    }
    if walk.nodes > input.limits.max_nodes {
        walk.report
            .error("VIEW_LIMIT_EXCEEDED", "/nodes", "The view has too many nodes");
    }
    // After the nodes: a dialog or a form action names a node id.
    if action_map.len() as u64 > input.limits.max_actions {
        walk.report
            .error("VIEW_LIMIT_EXCEEDED", "/actions", "The view has too many actions");
    }
    for (name, action) in action_map {
        check_action(name, action, &mut walk);
    }
    walk.report
}

fn declare_state<'a>(entries: &'a Map<String, Value>, walk: &mut Walk<'a>) {
    let depth = walk.input.limits.max_depth;
    for (name, entry) in entries {
        let at = child("/state", name);
        if !is_name(name) {
            walk.report
                .error("VIEW_STATE_SCHEMA", at, "This state name is not allowed");
            continue;
        }
        let shaped = entry
            .as_object()
            .filter(|members| members.len() == 2 && members.contains_key("schema") && members.contains_key("default"));
        let Some(members) = shaped else {
            walk.report.error(
                "VIEW_STATE_SCHEMA",
                at,
                "A state entry is exactly a schema and a default",
            );
            continue;
        };
        let before = walk.report.diagnostics.len();
        state::schema(&members["schema"], &child(&at, "schema"), 1, depth, &mut walk.report);
        walk.state.insert(name, &members["schema"]);
        if walk.report.diagnostics.len() == before {
            for mismatch in state::mismatches(
                &walk.patterns,
                &members["schema"],
                &members["default"],
                &child(&at, "default"),
            ) {
                walk.report
                    .error("VIEW_STATE_DEFAULT", mismatch.pointer, &mismatch.message);
            }
        }
    }
}

fn declare_sources<'a>(sources: &'a Map<String, Value>, walk: &mut Walk<'a>) {
    if sources.len() as u64 > walk.input.limits.max_sources {
        walk.report
            .error("VIEW_LIMIT_EXCEEDED", "/sources", "The view has too many sources");
    }
    for (name, source) in sources {
        if !is_name(name) {
            walk.report.error(
                "VIEW_SOURCE_INVALID",
                child("/sources", name),
                "This source name is not allowed",
            );
            continue;
        }
        walk.sources.insert(
            name,
            SourceFacts {
                control: source.get("activation").and_then(Value::as_str) == Some("control"),
                kind: source.get("kind").and_then(Value::as_str).unwrap_or_default(),
                collection: source.get("collection").and_then(Value::as_str).unwrap_or_default(),
                select: source
                    .get("select")
                    .and_then(Value::as_array)
                    .map_or(&[], Vec::as_slice),
                include: match source.get("kind").and_then(Value::as_str) {
                    Some("query") => source
                        .get("include")
                        .and_then(Value::as_array)
                        .map_or(&[], Vec::as_slice),
                    _ => &[],
                },
            },
        );
    }
}

fn check_source(name: &str, source: &Value, walk: &mut Walk<'_>) {
    const CODE: &str = "VIEW_SOURCE_INVALID";
    let at = child("/sources", name);
    let Some(members) = source.as_object() else {
        walk.report.error(CODE, at, "A source is an object");
        return;
    };
    let kind = members.get("kind").and_then(Value::as_str);
    if kind == Some("module-route") {
        check_module_route(name, members, &at, walk);
        return;
    }
    if kind == Some("aggregate") {
        check_aggregate(name, members, &at, walk);
        return;
    }
    if kind == Some("metric") {
        check_metric(name, members, &at, walk);
        return;
    }
    if kind == Some("report") && walk.input.report_layout {
        check_report(members, &at, walk);
        return;
    }
    if !matches!(kind, Some("query" | "record")) {
        walk.report.error(
            CODE,
            child(&at, "kind"),
            "A source reads records, aggregates, a metric or a module route: kind query, record, aggregate, metric or module-route",
        );
        return;
    }
    let allowed: &[&str] = if kind == Some("query") {
        &[
            "kind",
            "collection",
            "select",
            "filter",
            "sort",
            "pageSize",
            "activation",
            "include",
        ]
    } else {
        &["kind", "collection", "id", "select", "activation"]
    };
    for member in members.keys() {
        if !allowed.contains(&member.as_str()) {
            walk.report
                .error(CODE, child(&at, member), "This member is not part of a source");
        }
    }
    let field = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .is_some_and(|name| !name.is_empty() && !forbidden(name))
    };
    if !members
        .get("collection")
        .and_then(Value::as_str)
        .is_some_and(is_collection_name)
    {
        walk.report
            .error(CODE, child(&at, "collection"), "A source names a collection");
    }
    let select = members.get("select").and_then(Value::as_array);
    if !select.is_some_and(|list| list.iter().all(|item| field(Some(item)))) {
        walk.report
            .error(CODE, child(&at, "select"), "A source selects field names");
    }
    if !matches!(
        members.get("activation").and_then(Value::as_str),
        None | Some("consumer" | "control")
    ) || members.get("activation").is_some_and(|value| !value.is_string())
    {
        walk.report
            .error(CODE, child(&at, "activation"), "Activation is consumer or control");
    }
    if kind == Some("record") {
        match members.get("id") {
            Some(Value::String(text)) if !text.is_empty() => {}
            Some(value) if is_binding(value) => {
                binding::check(value, &child(&at, "id"), Position::Source(name), walk);
            }
            _ => walk.report.error(CODE, child(&at, "id"), "A record source needs an id"),
        }
        return;
    }
    let size = members.get("pageSize").and_then(Value::as_u64);
    match size {
        Some(size) if (1..=1000).contains(&size) => {
            if size > walk.input.limits.max_source_page_size {
                walk.report.error(
                    "VIEW_LIMIT_EXCEEDED",
                    child(&at, "pageSize"),
                    "The page size is over the limit",
                );
            }
        }
        _ => walk
            .report
            .error(CODE, child(&at, "pageSize"), "A query needs a bounded page size"),
    }
    if let Some(filter) = members.get("filter") {
        check_filter(name, filter, &child(&at, "filter"), walk);
    }
    if let Some(include) = members.get("include") {
        check_include(members, include, &child(&at, "include"), walk);
    }
    if let Some(sort) = members.get("sort")
        && !sort.as_array().is_some_and(|list| {
            list.len() <= 8
                && list.iter().all(|item| {
                    item.as_str().is_some_and(|text| {
                        !text.trim_start_matches('-').is_empty() && !forbidden(text.trim_start_matches('-'))
                    })
                })
        })
    {
        walk.report
            .error(CODE, child(&at, "sort"), "Sort is a short list of field names");
    }
}

/// Kn-dev spec p11/02 R41: a `report` source names one dataset of the report whose layout this is.
/// Nothing is read for it. Whether the dataset exists is the report checker's to say.
fn check_report(members: &Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    const CODE: &str = "VIEW_SOURCE_INVALID";
    for member in members.keys() {
        if !matches!(member.as_str(), "kind" | "dataset") {
            walk.report
                .error(CODE, child(at, member), "This member is not part of a report source");
        }
    }
    let named = members.get("dataset").and_then(Value::as_str).is_some_and(|text| {
        text.len() <= 40
            && text.starts_with(|c: char| c.is_ascii_lowercase())
            && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    });
    if !named {
        walk.report
            .error(CODE, child(at, "dataset"), "A report source names a dataset by its key");
    }
}

/// Kn-dev spec p8/15 R28: a query source's `include` is 1 to 5 distinct field names, each in a
/// non-empty `select` (`VIEW_SOURCE_INVALID`) and, when the walk loaded the collection, a field
/// of it (`VIEW_SOURCE_UNRESOLVED`) that is a reference (`VIEW_SOURCE_INVALID`), at
/// `/…/include/<i>`. One level: a dotted path is not a field name.
fn check_include(members: &Map<String, Value>, include: &Value, at: &str, walk: &mut Walk<'_>) {
    const CODE: &str = "VIEW_SOURCE_INVALID";
    let names: Option<Vec<&str>> = include
        .as_array()
        .and_then(|items| items.iter().map(Value::as_str).collect());
    let shaped = names.as_ref().is_some_and(|names| {
        let distinct: BTreeSet<&str> = names.iter().copied().collect();
        (1..=5).contains(&names.len()) && distinct.len() == names.len() && names.iter().all(|name| is_field_name(name))
    });
    let Some(names) = names.filter(|_| shaped) else {
        walk.report
            .error(CODE, at, "include is one to five distinct field names");
        return;
    };
    let selected: Vec<&str> = members
        .get("select")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let collection = members.get("collection").and_then(Value::as_str).unwrap_or_default();
    let known = walk.input.catalog.collection_fields(collection);
    for (index, name) in names.into_iter().enumerate() {
        let pointer = child(at, &index.to_string());
        if !selected.is_empty() && !selected.contains(&name) {
            walk.report
                .error(CODE, pointer, "An included reference is one of the selected fields");
            continue;
        }
        let Some(fields) = known else { continue };
        match fields.iter().find(|item| item.name == name) {
            None => walk.reference(
                "VIEW_SOURCE_UNRESOLVED",
                &pointer,
                "This field is not part of the collection",
            ),
            Some(found) if found.references.is_none() => {
                walk.report.error(CODE, pointer, "Only a reference field is included");
            }
            Some(_) => {}
        }
    }
}

/// A field name as `view.v1` `$defs/fieldName` spells it.
fn is_field_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|first| first.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && name.len() <= 100
        && !forbidden(name)
}

/// A collection's name as `view.v1` `$defs/collectionName` spells it (kn-dev spec p8/35 R1): what
/// `core-model` takes for a packaged collection and `core-metadata` for a tenant's.
fn is_collection_name(name: &str) -> bool {
    name.starts_with(|first: char| first.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        && name.len() <= 100
        && !matches!(name, "links" | "relationships")
}

/// `timeBucket`'s values (kn-dev spec p2/43 R1, R6).
const TIME_BUCKETS: [&str; 8] = ["minute", "hour", "day", "week", "month", "quarter", "year", "auto"];

/// Kn-dev spec p2/43 R9, R11: an `aggregate` source reads `_aggregate` as the caller. Its shape is
/// checked here; a field of a collection the walk loaded must exist (`VIEW_SOURCE_UNRESOLVED`),
/// and the type rules of `_aggregate` hold for every field whose type the catalog knows
/// (`VIEW_SOURCE_INVALID` at the member). Read scope and field security stay run-time answers.
fn check_aggregate(name: &str, members: &Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    use core_formula::ValueType;
    const CODE: &str = "VIEW_SOURCE_INVALID";
    const ALLOWED: [&str; 10] = [
        "kind",
        "collection",
        "groupBy",
        "timeBucket",
        "sumOf",
        "avgOf",
        "minOf",
        "maxOf",
        "filter",
        "activation",
    ];
    for member in members.keys() {
        if !ALLOWED.contains(&member.as_str()) {
            walk.report.error(
                CODE,
                child(at, member),
                "This member is not part of an aggregate source",
            );
        }
    }
    let collection = members
        .get("collection")
        .and_then(Value::as_str)
        .filter(|name| is_collection_name(name));
    if collection.is_none() {
        walk.report
            .error(CODE, child(at, "collection"), "A source names a collection");
    }
    if !matches!(members.get("activation"), None | Some(Value::String(_)))
        || !matches!(
            members.get("activation").and_then(Value::as_str),
            None | Some("consumer" | "control")
        )
    {
        walk.report
            .error(CODE, child(at, "activation"), "Activation is consumer or control");
    }
    // Each list: 1 to `max` distinct field names.
    let list = |member: &str, max: usize| -> Option<Vec<&str>> {
        let items = members.get(member)?.as_array()?;
        let names: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
        let distinct: BTreeSet<&str> = names.iter().copied().collect();
        (names.len() == items.len()
            && (1..=max).contains(&names.len())
            && distinct.len() == names.len()
            && names.iter().all(|name| !name.is_empty() && !forbidden(name)))
        .then_some(names)
    };
    let mut fields: Vec<(String, &str)> = Vec::new();
    let mut group_by: Vec<&str> = Vec::new();
    if members.contains_key("groupBy") {
        match list("groupBy", 5) {
            Some(names) => {
                for (index, field) in names.iter().enumerate() {
                    fields.push((child(&child(at, "groupBy"), &index.to_string()), field));
                }
                group_by = names;
            }
            None => walk
                .report
                .error(CODE, child(at, "groupBy"), "groupBy is one to five field names"),
        }
    }
    let mut measures: Vec<(&str, String, &str)> = Vec::new();
    for measure in ["sumOf", "avgOf", "minOf", "maxOf"] {
        if !members.contains_key(measure) {
            continue;
        }
        match list(measure, 20) {
            Some(names) => {
                for (index, field) in names.into_iter().enumerate() {
                    let pointer = child(&child(at, measure), &index.to_string());
                    fields.push((pointer.clone(), field));
                    measures.push((measure, pointer, field));
                }
            }
            None => walk
                .report
                .error(CODE, child(at, measure), "A measure lists field names"),
        }
    }
    let bucket = match members.get("timeBucket") {
        None => None,
        Some(value) if is_binding(value) => {
            binding::check(value, &child(at, "timeBucket"), Position::Source(name), walk);
            None
        }
        Some(Value::String(unit)) if TIME_BUCKETS.contains(&unit.as_str()) => Some(unit.as_str()),
        Some(_) => {
            walk.report.error(
                CODE,
                child(at, "timeBucket"),
                "timeBucket is a calendar unit, auto, or a binding",
            );
            None
        }
    };
    if let Some(filter) = members.get("filter") {
        check_filter(name, filter, &child(at, "filter"), walk);
    }
    let bound = members.get("timeBucket").is_some_and(is_binding);
    if (bucket.is_some() || bound)
        && let Some(field) = group_by.first()
    {
        bounded_range(members.get("filter"), field, at, walk);
    }
    let Some(collection) = collection else {
        return;
    };
    let catalog = walk.input.catalog;
    if let Some(known) = catalog.collection_fields(collection) {
        for (pointer, field) in &fields {
            if !known.iter().any(|item| item.name == *field) {
                walk.reference(
                    "VIEW_SOURCE_UNRESOLVED",
                    pointer,
                    "This field is not part of the collection",
                );
            }
        }
    }
    let type_of = |field: &str| catalog.field_type(collection, field);
    for (measure, pointer, field) in &measures {
        let Some(found) = type_of(field) else { continue };
        let fits = match *measure {
            "sumOf" | "avgOf" => found == ValueType::Number,
            _ => matches!(found, ValueType::Number | ValueType::Date | ValueType::Datetime),
        };
        if !fits {
            walk.report
                .error(CODE, pointer.clone(), "This measure does not apply to the field's type");
        }
    }
    if let Some(unit) = bucket {
        let first = group_by.first().copied();
        let pointer = child(at, "timeBucket");
        match first.and_then(type_of) {
            Some(ValueType::Date) if matches!(unit, "minute" | "hour") => {
                walk.report
                    .error(CODE, pointer, "A DATE field has no minute or hour buckets")
            }
            Some(ValueType::Date | ValueType::Datetime) => {}
            Some(_) => walk.report.error(
                CODE,
                pointer,
                "timeBucket needs a date or date-time field first in groupBy",
            ),
            None if first.is_none() => walk.report.error(
                CODE,
                pointer,
                "timeBucket needs a date or date-time field first in groupBy",
            ),
            None => {}
        }
    }
}

/// Kn-dev spec p8/11 R3 (p2/43 R3's own rule): a bucketed aggregate reads a bounded range of its
/// first `groupBy` field, a lower bound (`gte` or `gt`) and an upper bound (`lt` or `lte`) in
/// `filter`, each a literal or a binding. A run-time `null` is the source's error, not this one.
fn bounded_range(filter: Option<&Value>, field: &str, at: &str, walk: &mut Walk<'_>) {
    let operators = filter.and_then(|filter| filter.get(field)).and_then(Value::as_object);
    let has = |names: [&str; 2]| operators.is_some_and(|map| names.iter().any(|name| map.contains_key(*name)));
    if has(["gte", "gt"]) && has(["lt", "lte"]) {
        return;
    }
    let pointer = if filter.is_some() {
        child(at, "filter")
    } else {
        at.to_owned()
    };
    walk.report.error(
        "VIEW_SOURCE_INVALID",
        pointer,
        &format!("timeBucket needs filter[{field}][gte] and filter[{field}][lt]"),
    );
}

/// A metric's name (kn-dev spec p8/09 R1): `^[a-z][a-z0-9_-]*$`, at most 100.
fn metric_name(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|first| first.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        && text.len() <= 100
}

/// Kn-dev spec p8/09 R18: a `metric` source reads `GET /api/metric-definitions/<metric>/results`
/// as the caller. Its shape is an error on its own. A name the tenant has no metric for is a
/// reference (`VIEW_SOURCE_UNRESOLVED`: a draft's warning, a publish's error); a `groupBy` or
/// `filter` field the metric does not declare as a dimension is `VIEW_SOURCE_INVALID`. Whether the
/// caller may read the metric stays a run-time answer.
fn check_metric(name: &str, members: &Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    const CODE: &str = "VIEW_SOURCE_INVALID";
    const ALLOWED: [&str; 10] = [
        "kind",
        "metric",
        "rangePreset",
        "rangeFrom",
        "rangeTo",
        "timeBucket",
        "groupBy",
        "filter",
        "compareTo",
        "activation",
    ];
    for member in members.keys() {
        if !ALLOWED.contains(&member.as_str()) {
            walk.report
                .error(CODE, child(at, member), "This member is not part of a metric source");
        }
    }
    let metric = members
        .get("metric")
        .and_then(Value::as_str)
        .filter(|text| metric_name(text));
    if metric.is_none() {
        walk.report
            .error(CODE, child(at, "metric"), "A metric source names a metric");
    }
    if members
        .get("activation")
        .is_some_and(|value| !matches!(value.as_str(), Some("consumer" | "control")))
    {
        walk.report
            .error(CODE, child(at, "activation"), "Activation is consumer or control");
    }
    // `rangePreset`, `rangeFrom` and `rangeTo`: a non-empty literal string or a binding.
    for member in ["rangePreset", "rangeFrom", "rangeTo"] {
        match members.get(member) {
            None => {}
            Some(value) if is_binding(value) => {
                binding::check(value, &child(at, member), Position::Source(name), walk);
            }
            Some(Value::String(text)) if !text.is_empty() && text.len() <= 64 => {}
            Some(_) => walk
                .report
                .error(CODE, child(at, member), "A range member is a literal or a binding"),
        }
    }
    match members.get("timeBucket") {
        None => {}
        Some(value) if is_binding(value) => {
            binding::check(value, &child(at, "timeBucket"), Position::Source(name), walk);
        }
        Some(Value::String(unit)) if TIME_BUCKETS.contains(&unit.as_str()) => {}
        Some(_) => walk.report.error(
            CODE,
            child(at, "timeBucket"),
            "timeBucket is a calendar unit, auto, or a binding",
        ),
    }
    if members
        .get("compareTo")
        .is_some_and(|value| !matches!(value.as_str(), Some("previous" | "previous-year")))
    {
        walk.report
            .error(CODE, child(at, "compareTo"), "compareTo is previous or previous-year");
    }
    // The fields named, with their pointers: each must be one of the metric's dimensions.
    let mut fields: Vec<(String, &str)> = Vec::new();
    if let Some(group) = members.get("groupBy") {
        let names: Option<Vec<&str>> = group
            .as_array()
            .filter(|items| items.len() <= 5)
            .and_then(|items| items.iter().map(Value::as_str).collect());
        let distinct = names
            .as_ref()
            .is_some_and(|names| names.iter().collect::<BTreeSet<_>>().len() == names.len());
        match names.filter(|names| distinct && names.iter().all(|n| !n.is_empty() && !forbidden(n))) {
            Some(names) => {
                for (index, field) in names.into_iter().enumerate() {
                    fields.push((child(&child(at, "groupBy"), &index.to_string()), field));
                }
            }
            None => walk
                .report
                .error(CODE, child(at, "groupBy"), "groupBy is up to five distinct field names"),
        }
    }
    if let Some(filter) = members.get("filter") {
        check_filter(name, filter, &child(at, "filter"), walk);
        if let Some(map) = filter.as_object() {
            for field in map.keys().filter(|field| !forbidden(field)) {
                fields.push((child(&child(at, "filter"), field), field.as_str()));
            }
        }
    }
    let Some(metric) = metric else {
        return;
    };
    match walk.input.catalog.metric(metric) {
        None => walk.reference(
            "VIEW_SOURCE_UNRESOLVED",
            &child(at, "metric"),
            "The tenant has no such metric",
        ),
        Some(found) => {
            let Some(dimensions) = found.dimensions else {
                return;
            };
            for (pointer, field) in fields {
                if !dimensions.iter().any(|dimension| dimension == field) {
                    walk.report
                        .error(CODE, pointer, "The metric does not declare this field as a dimension");
                }
            }
        }
    }
}

/// Kn-dev spec p11/07 R2: a `kn.report` names a report of the workspace, never somebody's own, and
/// parameters it has. Its name is a literal, so that the graph holds the report for the page.
fn check_report_block(props: &Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    let Some(named) = props.get("report") else {
        return;
    };
    let Some(name) = named.as_str() else {
        walk.report.error(
            "VIEW_PROP_INVALID",
            child(at, "report"),
            "A report block names its report, not a binding",
        );
        return;
    };
    let Some(report) = walk.input.catalog.report(name) else {
        walk.reference(
            "VIEW_SOURCE_UNRESOLVED",
            &child(at, "report"),
            "The workspace has no such report",
        );
        return;
    };
    let (Some(has), Some(given)) = (report.parameters, props.get("parameters").and_then(Value::as_object)) else {
        return;
    };
    for key in given.keys().filter(|key| !has.contains(key)) {
        walk.report.error(
            "VIEW_PROP_INVALID",
            child(&child(at, "parameters"), key),
            "The report has no such parameter",
        );
    }
}

/// The reports `definition`'s `kn.report` nodes name, each with the pointer of its name, in the
/// order of the page (kn-dev spec p11/07 R2).
pub fn report_blocks(definition: &Value) -> Vec<(String, &str)> {
    fn walk<'a>(nodes: Option<&'a Value>, at: &str, out: &mut Vec<(String, &'a str)>) {
        for (index, node) in nodes.and_then(Value::as_array).into_iter().flatten().enumerate() {
            let at = child(at, &index.to_string());
            if node.get("type").and_then(Value::as_str) == Some(REPORT)
                && let Some(name) = node.pointer("/props/report").and_then(Value::as_str)
            {
                out.push((child(&child(&at, "props"), "report"), name));
            }
            for (slot, children) in node.get("slots").and_then(Value::as_object).into_iter().flatten() {
                walk(Some(children), &child(&child(&at, "slots"), slot), out);
            }
        }
    }
    let mut found = Vec::new();
    walk(definition.get("nodes"), "/nodes", &mut found);
    found
}

/// The metrics `definition`'s `metric` sources name, each once and sorted: what a caller's
/// catalog is asked about (kn-dev spec p8/09 R18).
pub fn metric_sources(definition: &Value) -> Vec<&str> {
    let Some(sources) = definition.get("sources").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut found: Vec<&str> = sources
        .values()
        .filter(|source| source.get("kind").and_then(Value::as_str) == Some("metric"))
        .filter_map(|source| source.get("metric")?.as_str())
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// The id grammar of a module and of a route key (kn-protocol `module-routes.v1`).
fn module_key(text: &str, min: usize, max: usize) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|first| first.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && (min..=max).contains(&text.len())
}

/// Kn-dev spec p4/16 G1: a `module-route` source reads one `GET` route of a module the tenant
/// serves. Its shape is an error on its own; a module or route the tenant does not serve, or one
/// that is not a readable route, is a reference (a draft's warning, a publish's error).
fn check_module_route(name: &str, members: &Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    const CODE: &str = "VIEW_SOURCE_INVALID";
    const ALLOWED: [&str; 7] = ["kind", "module", "route", "params", "query", "pageSize", "activation"];
    for member in members.keys() {
        if !ALLOWED.contains(&member.as_str()) {
            walk.report
                .error(CODE, child(at, member), "This member is not part of a source");
        }
    }
    let module = members
        .get("module")
        .and_then(Value::as_str)
        .filter(|text| module_key(text, 2, 63));
    if module.is_none() {
        walk.report
            .error(CODE, child(at, "module"), "A module route source names a module id");
    }
    let route = members
        .get("route")
        .and_then(Value::as_str)
        .filter(|text| module_key(text, 1, 56));
    if route.is_none() {
        walk.report
            .error(CODE, child(at, "route"), "A module route source names a route key");
    }
    if members
        .get("activation")
        .is_some_and(|value| !matches!(value.as_str(), Some("consumer" | "control")))
    {
        walk.report
            .error(CODE, child(at, "activation"), "Activation is consumer or control");
    }
    if let Some(size) = members.get("pageSize") {
        match size.as_u64() {
            Some(size) if (1..=1000).contains(&size) => {
                if size > walk.input.limits.max_source_page_size {
                    walk.report.error(
                        "VIEW_LIMIT_EXCEEDED",
                        child(at, "pageSize"),
                        "The page size is over the limit",
                    );
                }
            }
            _ => walk
                .report
                .error(CODE, child(at, "pageSize"), "A page size is 1 to 1000"),
        }
    }
    let value = |value: &Value, pointer: String, walk: &mut Walk<'_>| {
        if is_binding(value) {
            binding::check(value, &pointer, Position::Source(name), walk);
        } else if value.is_object() || value.is_array() {
            walk.report
                .error(CODE, pointer, "A route value is a literal or a binding");
        }
    };
    let params = match members.get("params") {
        None => Some(0),
        Some(Value::Array(list)) if list.len() <= 8 => {
            for (index, item) in list.iter().enumerate() {
                value(item, format!("{}/{index}", child(at, "params")), walk);
            }
            Some(list.len())
        }
        Some(_) => {
            walk.report
                .error(CODE, child(at, "params"), "Params is a short list, one per * segment");
            None
        }
    };
    match members.get("query") {
        None => {}
        Some(Value::Object(query)) if query.len() <= 16 => {
            for (key, item) in query {
                let pointer = child(&child(at, "query"), key);
                if !query_key_ok(key) {
                    walk.report
                        .error(CODE, pointer, "This query parameter name is not allowed");
                    continue;
                }
                value(item, pointer, walk);
            }
        }
        Some(_) => walk
            .report
            .error(CODE, child(at, "query"), "Query maps a few names to values"),
    }
    let (Some(module), Some(route)) = (module, route) else {
        return;
    };
    match walk.input.catalog.module_route(module, route) {
        Some(found) if found.readable => {
            if params.zip(found.stars).is_some_and(|(count, stars)| count != stars) {
                walk.report.error(
                    CODE,
                    child(at, "params"),
                    "Params fills each * segment of the route's path, in order",
                );
            }
        }
        Some(_) => walk.reference(
            "VIEW_SOURCE_UNRESOLVED",
            &child(at, "route"),
            "A view reads only a signed-in GET route",
        ),
        None => walk.reference(
            "VIEW_SOURCE_UNRESOLVED",
            &child(at, "route"),
            "The tenant serves no such module route",
        ),
    }
}

/// A `module-route` source's query key (kn-dev spec p4/16 G1): `name` or `name[name]`, each part
/// a binding name; `page` and `page[...]` are the runtime's (it owns paging), so a view never
/// sets them.
fn query_key_ok(key: &str) -> bool {
    let (base, inner) = match key.split_once('[') {
        None => (key, None),
        Some((base, rest)) => match rest.strip_suffix(']') {
            Some(inner) => (base, Some(inner)),
            None => return false,
        },
    };
    base != "page" && is_name(base) && inner.is_none_or(is_name)
}

/// The `(module, route)` pairs of `definition`'s `module-route` sources, each once and sorted: what
/// a caller's catalog is asked about (kn-dev spec p4/16 G1).
pub fn module_route_sources(definition: &Value) -> Vec<(&str, &str)> {
    let Some(sources) = definition.get("sources").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut found: Vec<(&str, &str)> = sources
        .values()
        .filter(|source| source.get("kind").and_then(Value::as_str) == Some("module-route"))
        .filter_map(|source| Some((source.get("module")?.as_str()?, source.get("route")?.as_str()?)))
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

fn check_filter(owner: &str, filter: &Value, at: &str, walk: &mut Walk<'_>) {
    const CODE: &str = "VIEW_SOURCE_INVALID";
    let Some(fields) = filter.as_object() else {
        walk.report.error(CODE, at, "A filter maps fields to operators");
        return;
    };
    for (field, operators) in fields {
        let field_at = child(at, field);
        if forbidden(field) {
            walk.report.error(CODE, field_at, "This member name is not allowed");
            continue;
        }
        let Some(operators) = operators.as_object().filter(|map| !map.is_empty()) else {
            walk.report
                .error(CODE, field_at, "A filter field maps operators to values");
            continue;
        };
        for (operator, value) in operators {
            let operator_at = child(&field_at, operator);
            if is_binding(value) {
                binding::check(value, &operator_at, Position::Source(owner), walk);
            } else if let Some(items) = value.as_array() {
                check_list_operand(operator, items, &operator_at, walk);
            } else if value.is_object() {
                walk.report
                    .error(CODE, operator_at, "A filter value is a literal or a binding");
            }
        }
    }
}

/// The most items of a literal list operand (kn-dev spec p8/18 R1).
const MAX_LIST_OPERAND: usize = 500;

/// A literal array operand (kn-dev spec p8/18 R1, R2): only `in`, `containsAny` and
/// `containsAll` take one, of 1 to 500 strings, numbers or booleans, and an `in` item holds no
/// comma, since the wire form joins the items with commas.
fn check_list_operand(operator: &str, items: &[Value], at: &str, walk: &mut Walk<'_>) {
    const CODE: &str = "VIEW_SOURCE_INVALID";
    if !matches!(operator, "in" | "containsAny" | "containsAll") {
        walk.report
            .error(CODE, at, "A list value belongs to in, containsAny or containsAll");
        return;
    }
    if items.is_empty() || items.len() > MAX_LIST_OPERAND {
        walk.report.error(CODE, at, "A list value holds 1 to 500 items");
        return;
    }
    for (index, item) in items.iter().enumerate() {
        let item_at = format!("{at}/{index}");
        match item {
            Value::String(text) if operator == "in" && text.contains(',') => {
                walk.report.error(CODE, item_at, "An in item holds no comma");
            }
            Value::String(_) | Value::Number(_) | Value::Bool(_) => {}
            _ => walk
                .report
                .error(CODE, item_at, "A list item is a string, a number or a boolean"),
        }
    }
}

fn check_node(node: &Value, at: &str, depth: u64, walk: &mut Walk<'_>) {
    walk.nodes += 1;
    if depth > walk.input.limits.max_depth {
        walk.report
            .error("VIEW_LIMIT_EXCEEDED", at, "The tree is nested too deeply");
        return;
    }
    let Some(members) = node.as_object() else {
        walk.report.error(INVALID, at, "A node is an object");
        return;
    };
    let id = members.get("id").and_then(Value::as_str).unwrap_or_default();
    let shaped = id.len() <= 64
        && id.starts_with(|c: char| c.is_ascii_alphabetic())
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !shaped {
        walk.report.error(INVALID, child(at, "id"), "A node id is a short name");
    } else if !walk.ids.insert(id.to_owned()) {
        walk.report.error(
            "VIEW_NODE_DUPLICATE",
            child(at, "id"),
            "Node ids are unique across the view",
        );
    }
    if let Some(visible) = members.get("visible")
        && !visible.is_boolean()
    {
        if is_binding(visible) {
            binding::check(visible, &child(at, "visible"), Position::Visible, walk);
        } else {
            walk.report.error(
                "VIEW_BINDING_UNKNOWN",
                child(at, "visible"),
                "Visibility is a boolean or a binding",
            );
        }
    }
    match members.get("kind").and_then(Value::as_str) {
        Some("text") => check_text(members, at, walk),
        Some("component") => check_component(members, at, depth, walk),
        _ => walk
            .report
            .error(INVALID, child(at, "kind"), "A node's kind is component or text"),
    }
}

fn check_text(members: &Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    for name in members.keys() {
        if !matches!(name.as_str(), "kind" | "id" | "visible" | "value") {
            walk.report
                .error(INVALID, child(at, name), "This member is not part of a text node");
        }
    }
    match members.get("value") {
        Some(Value::String(_)) => {}
        Some(value) if is_binding(value) => binding::check(value, &child(at, "value"), Position::Text, walk),
        _ => walk
            .report
            .error(INVALID, child(at, "value"), "A text node holds text or a binding"),
    }
}

fn check_component(members: &Map<String, Value>, at: &str, depth: u64, walk: &mut Walk<'_>) {
    for name in members.keys() {
        if !matches!(
            name.as_str(),
            "kind" | "id" | "type" | "componentVersion" | "visible" | "visibleWhen" | "props" | "slots" | "events"
        ) {
            walk.report
                .error(INVALID, child(at, name), "This member is not part of a component node");
        }
    }
    if let Some(when) = members.get("visibleWhen")
        && when.as_str().is_none_or(|when| when.trim().is_empty())
    {
        walk.report
            .error(INVALID, child(at, "visibleWhen"), "visibleWhen is a formula's text");
    }
    let key = members.get("type").and_then(Value::as_str).unwrap_or_default();
    let descriptor = walk.input.catalog.component(key);
    let Some(descriptor) = descriptor else {
        walk.report.error(
            "VIEW_COMPONENT_UNKNOWN",
            child(at, "type"),
            "The catalog has no such component",
        );
        return;
    };
    let own = if walk.input.report_layout {
        &REPORT_PLACES[..]
    } else {
        &REPORT_NODES[..]
    };
    let elsewhere = own.contains(&key);
    if elsewhere || !descriptor.placements.iter().any(|placement| placement == "view") {
        walk.report.error(
            "VIEW_COMPONENT_PLACEMENT",
            child(at, "type"),
            "This component cannot be a view node",
        );
    }
    portable(descriptor, at, walk);
    let major = |version: &str| version.split('.').next().map(str::to_owned);
    let version = members
        .get("componentVersion")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if version.is_empty() || major(version) != major(&descriptor.version) {
        walk.report.error(
            "VIEW_COMPONENT_VERSION",
            child(at, "componentVersion"),
            "The component's major differs",
        );
    }
    record_actions(descriptor, members.get("props"), &child(at, "props"), walk);
    check_props(descriptor, members.get("props"), &child(at, "props"), walk);
    component_rules(descriptor, members.get("props"), &child(at, "props"), walk);
    let form = descriptor.key == crate::record::RECORD_FORM;
    if form {
        let collection = members
            .get("props")
            .and_then(|props| props.get("collection"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        walk.forms.push(collection);
    }
    control_rules(descriptor, members, at, walk);
    queue_facts(descriptor, members, at, walk);
    let drawer = descriptor.key == DRAWER;
    if drawer {
        drawer_rules(members, at, walk);
        walk.drawer_depth += 1;
    }
    check_slots(descriptor, members.get("slots"), &child(at, "slots"), depth, walk);
    if drawer {
        walk.drawer_depth -= 1;
    }
    if form {
        walk.forms.pop();
    }
    check_events(descriptor, members.get("events"), &child(at, "events"), walk);
}

/// What [`pager_rules`] needs of a node (kn-dev spec p8/30 R2): a pager's entry, a list's.
fn queue_facts(descriptor: &Descriptor, members: &Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    let prop = |name: &str| {
        members
            .get("props")
            .and_then(|props| props.get(name))
            .and_then(Value::as_str)
            .filter(|entry| !entry.is_empty())
    };
    if descriptor.key == "kn.record-pager"
        && let Some(entry) = prop("selectionState")
    {
        walk.pagers
            .push((entry.to_owned(), child(&child(at, "props"), "selectionState")));
    }
    if descriptor.key == "kn.record-list"
        && let Some(entry) = prop("selectState")
    {
        *walk.selecting_lists.entry(entry.to_owned()).or_default() += 1;
    }
}

/// Kn-dev spec p8/30 R2: a pager steps over the one record list that writes its entry. A warning
/// on a draft, an error on publish.
fn pager_rules(walk: &mut Walk<'_>) {
    for (entry, pointer) in std::mem::take(&mut walk.pagers) {
        if walk.selecting_lists.get(&entry) != Some(&1) {
            walk.reference(
                "VIEW_PAGER_LIST",
                &pointer,
                "A record pager needs exactly one record list whose selectState is its entry",
            );
        }
    }
}

/// The drawer block's catalog key (kn-dev spec p8/28 R1).
const DRAWER: &str = "kn.drawer";

/// Kn-dev spec p8/28 R3, R5: a drawer inside a drawer is refused, and the node's `openState`
/// is remembered for the action check (an `openDialog` or `closeDialog` naming it is refused).
fn drawer_rules(members: &Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    if walk.drawer_depth > 0 {
        walk.report.error(
            "VIEW_DRAWER_NESTED",
            child(at, "type"),
            "A drawer cannot be inside another drawer",
        );
    }
    let has_state = members
        .get("props")
        .and_then(|props| props.get("openState"))
        .and_then(Value::as_str)
        .is_some_and(|entry| !entry.is_empty());
    if let Some(id) = members.get("id").and_then(Value::as_str) {
        walk.drawers.insert(id.to_owned(), has_state);
    }
}

/// Kn-dev spec ops/ui-portability R6, R8, R9: a view of another area than setup names no
/// authoring code (checked first) and no runtime component a required renderer cannot draw.
fn portable(descriptor: &Descriptor, at: &str, walk: &mut Walk<'_>) {
    if walk.input.area == Area::Setup {
        return;
    }
    match portability::refusal_of(
        descriptor.authoring,
        &descriptor.renderers,
        walk.input.required_renderers,
    ) {
        None => {}
        Some(Refusal::SetupCode) => {
            let message = match walk.input.area {
                Area::Portal => "A view of area portal may not hold a setup block",
                _ => "A view of area app may not hold a setup block",
            };
            walk.report.error("VIEW_SETUP_CODE", at, message);
        }
        Some(Refusal::RendererMissing(missing)) => {
            walk.report
                .error("VIEW_RENDERER_MISSING", at, &portability::missing_message(&missing));
        }
    }
}

/// R9: the record-action keys a node's props name (a prop whose items are `x-kn-ref` to
/// `components`) are checked like nodes, each at its own pointer. A key the catalog lacks is the
/// props check's to report.
fn record_actions(descriptor: &Descriptor, props: Option<&Value>, at: &str, walk: &mut Walk<'_>) {
    let (Some(props), Some(known)) = (
        props.and_then(Value::as_object),
        descriptor.props_schema.get("properties").and_then(Value::as_object),
    ) else {
        return;
    };
    for (name, value) in props {
        let names_components = known
            .get(name)
            .and_then(|schema| schema.get("items"))
            .and_then(|items| items.get("x-kn-ref"))
            .and_then(|reference| reference.get("type"))
            .and_then(Value::as_str)
            == Some("components");
        let Some(list) = value.as_array().filter(|_| names_components) else {
            continue;
        };
        let catalog = walk.input.catalog;
        for (index, key) in list.iter().enumerate() {
            let Some(action) = key.as_str().and_then(|key| catalog.component(key)) else {
                continue;
            };
            portable(action, &format!("{}/{index}", child(at, name)), walk);
        }
    }
}

fn check_props(descriptor: &Descriptor, props: Option<&Value>, at: &str, walk: &mut Walk<'_>) {
    let Some(props) = props.and_then(Value::as_object) else {
        walk.report.error(INVALID, at, "Props must be an object");
        return;
    };
    let schema = &descriptor.props_schema;
    let known = schema.get("properties").and_then(Value::as_object);
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for name in required.iter().filter_map(Value::as_str) {
            if !props.contains_key(name) {
                walk.report.error(
                    "VIEW_PROP_REQUIRED",
                    child(at, name),
                    &format!("The prop `{name}` is required"),
                );
            }
        }
    }
    for (name, value) in props {
        let prop_at = child(at, name);
        let Some(sub) = known.and_then(|known| known.get(name)) else {
            walk.report
                .error("VIEW_PROP_UNKNOWN", prop_at, "The component declares no such prop");
            continue;
        };
        if let (Some(writes), Some(entry)) = (sub.get("x-kn-state").and_then(Value::as_str), value.as_str()) {
            check_state_ref(writes, entry, &prop_at, walk);
        }
        // Kn-dev spec p4/16 G2: a prop marked `x-kn-source` names a declared source.
        if sub.get("x-kn-source") == Some(&Value::Bool(true))
            && let Some(source) = value.as_str()
            && !walk.sources.contains_key(source)
        {
            walk.reference("VIEW_SOURCE_UNRESOLVED", &prop_at, "The source is not declared");
        }
        // Bindings are collected, then checked: the value walk holds no borrow of the report.
        let mut bindings = Vec::new();
        let mut mismatches = Vec::new();
        check(
            &walk.patterns,
            sub,
            value,
            &prop_at,
            &mut |schema, value, pointer| {
                // Kn-dev spec p3/12 D4, p8/18 R14: a relative value (`{"$user": "id"}`,
                // `{"$today": …}`, `{"$now": …}`) is a literal the prop's schema judges.
                if crate::relative::is_token(value) || !is_binding(value) {
                    return false;
                }
                bindings.push((schema.clone(), value.clone(), pointer.to_owned()));
                true
            },
            &mut mismatches,
        );
        for mismatch in mismatches {
            walk.report
                .error("VIEW_PROP_INVALID", mismatch.pointer, &mismatch.message);
        }
        for (schema, value, pointer) in bindings {
            if schema.get("x-kn-bindable") != Some(&Value::Bool(true)) {
                // An unknown tag is the stronger finding, and names the escape it is.
                let tags = ["$route", "$message", "$state", "$source", "$formula"];
                let known = value
                    .as_object()
                    .is_some_and(|map| map.keys().any(|key| tags.contains(&key.as_str())));
                let code = if known {
                    "VIEW_BINDING_POSITION"
                } else {
                    "VIEW_BINDING_UNKNOWN"
                };
                walk.report.error(code, pointer, "This prop takes a literal only");
                continue;
            }
            let text = schema.get("type").and_then(Value::as_str) == Some("string");
            let position = if text { Position::Text } else { Position::Value };
            binding::check(&value, &pointer, position, walk);
        }
    }
}

/// The props of a `date-range` initializer that name the entries it writes (kn-dev spec p2/43 R31).
const DATE_RANGE_ENTRIES: [&str; 5] = [
    "fromState",
    "toState",
    "previousFromState",
    "previousToState",
    "presetState",
];

/// What a props schema cannot say (kn-dev spec p2/43; the client's `componentRuleProblems`
/// reports the same codes at the same pointers):
/// - a `date-range` initializer's entries are written by no other initializer of the view
///   (`VIEW_STATE_ASSIGNMENT`, R31), and its `defaultPreset` is one of its `presets` (R29);
/// - `kn.chart`'s `seriesBy` splits exactly one measure (`VIEW_PROP_INVALID`, R13);
/// - a literal `kn.text` `content` is a rich text document (`VIEW_PROP_INVALID`, kn-dev spec
///   p11/04 R33: the one check is `kn-rich-text`'s);
/// - `kn.interval-tree`'s `move` (kn-dev spec p8/31 R13, R14: [`crate::interval_tree`]);
/// - `kn.record-form`'s `fieldControls` give no `value` to a derived field the user cannot edit
///   (`VIEW_PROP_INVALID`, kn-dev spec p8/16 R26; server-only: the client lacks the fields).
fn component_rules(descriptor: &Descriptor, props: Option<&Value>, at: &str, walk: &mut Walk<'_>) {
    let Some(props) = props.and_then(Value::as_object) else {
        return;
    };
    if descriptor.state_init.as_deref() == Some("date-range") {
        for name in DATE_RANGE_ENTRIES {
            let Some(entry) = props
                .get(name)
                .and_then(Value::as_str)
                .filter(|entry| !entry.is_empty())
            else {
                continue;
            };
            if !walk.initialized.insert(entry.to_owned()) {
                walk.report.error(
                    "VIEW_STATE_ASSIGNMENT",
                    child(at, name),
                    "Another date range writes this state entry",
                );
            }
        }
        if let (Some(presets), Some(default)) = (
            props.get("presets").and_then(Value::as_array),
            props.get("defaultPreset").and_then(Value::as_str),
        ) && !presets.iter().any(|key| key.as_str() == Some(default))
        {
            walk.report.error(
                "VIEW_PROP_INVALID",
                child(at, "defaultPreset"),
                "The default preset is not one of the presets",
            );
        }
    }
    if VALUE_INPUTS.contains(&descriptor.key.as_str()) {
        value_input_rules(&descriptor.key, props, at, walk);
    }
    if descriptor.key == REPORT {
        check_report_block(props, at, walk);
    }
    if descriptor.key == "kn.text"
        && let Some(Err(_)) = props.get("content").map(kn_rich_text::check)
    {
        walk.report.error(
            "VIEW_PROP_INVALID",
            child(at, "content"),
            "The text is not a rich text document",
        );
    }
    let measures = props.get("measures").and_then(Value::as_array).map(Vec::len);
    let scatter = props.get("kind").and_then(Value::as_str) == Some("scatter");
    // Kn-dev spec p11/04 R28: dots stand at two values, and none of them is a write's.
    if descriptor.key == "kn.chart" && scatter {
        if measures.is_some_and(|count| count != 2) {
            walk.report.error(
                "VIEW_PROP_INVALID",
                child(at, "measures"),
                "A scatter chart has exactly two measures",
            );
        }
        if props.contains_key("points") {
            walk.report.error(
                "VIEW_PROP_INVALID",
                child(at, "points"),
                "A scatter chart takes no single points",
            );
        }
    }
    if descriptor.key == "kn.chart"
        && !scatter
        && props.contains_key("seriesBy")
        && measures.is_some_and(|count| count > 1)
    {
        walk.report.error(
            "VIEW_PROP_INVALID",
            child(at, "seriesBy"),
            "seriesBy splits exactly one measure",
        );
    }
    // Kn-dev spec p8/36 R39: only bars lie down.
    if descriptor.key == "kn.chart"
        && props.get("orientation").and_then(Value::as_str) == Some("horizontal")
        && props
            .get("kind")
            .and_then(Value::as_str)
            .is_some_and(|kind| kind != "bar")
    {
        walk.report.error(
            "VIEW_PROP_INVALID",
            child(at, "orientation"),
            "Only a bar chart is horizontal",
        );
    }
    media_rules(&descriptor.key, props, at, walk);
    if descriptor.key == crate::interval_tree::INTERVAL_TREE {
        crate::interval_tree::check(props, at, walk);
    }
    if descriptor.key == crate::record::RECORD_FORM {
        derived_values(props, at, walk);
    }
    if descriptor.key == "kn.data-table" {
        table_columns(props, at, walk);
    }
}

/// Why a relationship's label is refused (kn-dev spec p8/15 R32).
const LABEL: &str = "A relationship's label is set only for a field in the source's include";

/// Whether `field` is in the source's `include` (kn-dev spec p8/15 R28).
fn included(source: SourceFacts<'_>, field: &str) -> bool {
    source.include.iter().any(|item| item.as_str() == Some(field))
}

/// Kn-dev spec p8/15 R31, R32: a `kn.data-table` column's path is a path into one row of its
/// source. A `reference` column names a relationship, `["relationships", <f>]`, and a column may
/// read `["relationships", <f>, "meta", "label"]`; the runtime sets that label only for a field
/// of a query source's `include`, so either needs `<f>` there (`VIEW_SOURCE_PATH_INVALID` at
/// `<f>`; a reference column with another path, at the path). A `$source` binding reaches a
/// reference's id only, never its label (kn-dev spec p8/20 R1, R3), so this is R32's whole reach. A `module-route` source's rows are the module's and stay unchecked; an undeclared
/// source is the `source` prop's own finding.
fn table_columns(props: &Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    const CODE: &str = "VIEW_SOURCE_PATH_INVALID";
    let Some(source) = props
        .get("source")
        .and_then(Value::as_str)
        .and_then(|name| walk.sources.get(name).copied())
        .filter(|source| matches!(source.kind, "record" | "query"))
    else {
        return;
    };
    let columns = props.get("columns").and_then(Value::as_array);
    for (index, column) in columns.into_iter().flatten().enumerate() {
        let Some(path) = column.get("path").and_then(Value::as_array) else {
            continue;
        };
        let path_at = format!("{}/{index}/path", child(at, "columns"));
        let segment = |index: usize| path.get(index).and_then(Value::as_str);
        let relationship = segment(0) == Some("relationships");
        let reference = column.get("format").and_then(Value::as_str) == Some("reference");
        if reference && !(relationship && path.len() == 2 && segment(1).is_some()) {
            walk.report.error(
                CODE,
                path_at,
                "A reference column's path is [\"relationships\", <field>]",
            );
            continue;
        }
        let label = reference || (relationship && segment(2) == Some("meta") && segment(3) == Some("label"));
        if label && segment(1).is_some_and(|name| !included(source, name)) {
            walk.report.error(CODE, format!("{path_at}/1"), LABEL);
        }
    }
}

/// Kn-dev spec p8/16 R26: a form's start value for a derived field the user cannot edit is
/// refused at `fieldControls/<field>/value`: the server derives that field, so it takes none. A
/// form whose `collection` is a binding has no fields to check until it renders.
fn derived_values(props: &serde_json::Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    let (Some(collection), Some(controls)) = (
        props.get("collection").and_then(Value::as_str),
        props.get("fieldControls").and_then(Value::as_object),
    ) else {
        return;
    };
    for (field, control) in controls {
        if control.get("value").is_some() && walk.input.catalog.derived_fixed(collection, field) {
            walk.report.error(
                "VIEW_PROP_INVALID",
                child(&child(&child(at, "fieldControls"), field), "value"),
                "The server derives this field, so a form gives it no value",
            );
        }
    }
}

/// Kn-dev spec p2/45 R20, R23 (the client's `mediaRuleProblems` reports the same codes at the
/// same pointers, all `VIEW_PROP_INVALID`): `kn.image` names exactly one of `url` and
/// `attachment`, and an `alt` unless it is `decorative`; `kn.map` names exactly one of `source`
/// and `field`, and a source map names its `rows`, `location` and `label`.
fn media_rules(key: &str, props: &serde_json::Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    let named = |name: &str| props.get(name).is_some_and(|value| !value.is_null() && value != "");
    let mut invalid = |name: &str, message: &str| walk.report.error("VIEW_PROP_INVALID", child(at, name), message);
    let (one, other, kind) = match key {
        "kn.image" => ("url", "attachment", "an image"),
        "kn.map" => ("source", "field", "a map"),
        _ => return,
    };
    match (named(one), named(other)) {
        (true, true) => invalid(other, &format!("{kind} names exactly one of {one} and {other}")),
        (false, false) => invalid(one, &format!("{kind} names one of {one} and {other}")),
        _ => {}
    }
    if key == "kn.image" && props.get("decorative") != Some(&Value::Bool(true)) && !named("alt") {
        invalid("alt", "An image that is not decorative needs its alt text");
    }
    if key == "kn.map" && named("source") {
        for name in ["rows", "location", "label"] {
            if !named(name) {
                invalid(name, "A map of a source names its rows, location and label");
            }
        }
    }
}

/// The value inputs of kn-dev spec p2/45 R5 and R29.
const VALUE_INPUTS: [&str; 4] = ["kn.toggle-input", "kn.slider-input", "kn.tag-input", "kn.scan-input"];

/// Kn-dev spec p2/45 R5, R7, R29: a value input writes exactly one of `state` and `field`; a
/// `field` sits inside a `kn.record-form` and, where the catalog knows its type, is one the input
/// takes; a slider over state has integer `min`, `max` and `step`. Each is `VIEW_PROP_INVALID` at
/// the prop. The client's `componentRuleProblems` reports the same, but the field's type.
fn value_input_rules(key: &str, props: &Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    let named = |name: &str| {
        props
            .get(name)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
    };
    match (named("state"), named("field")) {
        (Some(_), Some(_)) => walk.report.error(
            "VIEW_PROP_INVALID",
            child(at, "field"),
            "An input writes a state entry or a field, not both",
        ),
        (None, None) => walk.report.error(
            "VIEW_PROP_INVALID",
            child(at, "state"),
            "An input writes a state entry or a field",
        ),
        (None, Some(field)) => match walk.forms.last().cloned() {
            None => walk.report.error(
                "VIEW_PROP_INVALID",
                child(at, "field"),
                "A field input sits inside a record form",
            ),
            Some(collection) => {
                let wanted = match key {
                    "kn.toggle-input" => ValueType::Boolean,
                    "kn.slider-input" => ValueType::Number,
                    "kn.tag-input" => ValueType::Json,
                    _ => ValueType::Text,
                };
                let found = collection.and_then(|collection| walk.input.catalog.field_type(&collection, field));
                if found.is_some_and(|found| found != wanted) {
                    walk.report.error(
                        "VIEW_PROP_INVALID",
                        child(at, "field"),
                        "This input does not take a field of this type",
                    );
                }
            }
        },
        (Some(_), None) => {
            if key == "kn.slider-input" {
                for name in ["min", "max", "step"] {
                    if props.get(name).is_some_and(|value| !(value.is_i64() || value.is_u64())) {
                        walk.report.error(
                            "VIEW_PROP_INVALID",
                            child(at, name),
                            "A slider over a state entry moves by whole numbers",
                        );
                    }
                }
            }
        }
    }
}

/// What the layout and display controls' props schemas cannot say (kn-dev spec p2/44; the
/// client's `controlRuleProblems` reports the same codes at the same pointers):
/// - a `kn.tab` or `kn.accordion-item` key is unique among its siblings (R10, R15);
/// - a `kn.alert` has a `title` or a `description` (R21);
/// - a `kn.timeline` sets exactly one of `activity: true` and `source` (R32);
/// - a `kn.progress`'s `thresholds` ascend (R37).
fn control_rules(descriptor: &Descriptor, members: &Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    const INVALID_PROP: &str = "VIEW_PROP_INVALID";
    let props = members.get("props").and_then(Value::as_object);
    let props_at = child(at, "props");
    match descriptor.key.as_str() {
        "kn.tabs" | "kn.accordion" => {
            let slot = if descriptor.key == "kn.tabs" { "tabs" } else { "items" };
            let mut seen = BTreeSet::new();
            let children = members
                .get("slots")
                .and_then(|slots| slots.get(slot))
                .and_then(Value::as_array);
            for (index, node) in children.into_iter().flatten().enumerate() {
                let Some(key) = node.pointer("/props/key").and_then(Value::as_str) else {
                    continue;
                };
                if !seen.insert(key.to_owned()) {
                    walk.report.error(
                        INVALID_PROP,
                        format!("{at}/slots/{slot}/{index}/props/key"),
                        "Another sibling has this key",
                    );
                }
            }
        }
        "kn.alert" => {
            let has = |name: &str| props.is_some_and(|props| props.contains_key(name));
            if !has("title") && !has("description") {
                walk.report
                    .error(INVALID_PROP, props_at, "An alert has a title or a description");
            }
        }
        "kn.timeline" => {
            let activity = props.and_then(|props| props.get("activity")) == Some(&Value::Bool(true));
            let source = props.is_some_and(|props| props.contains_key("source"));
            if activity == source {
                walk.report.error(
                    INVALID_PROP,
                    props_at,
                    "A timeline reads its record's activity or a source, exactly one",
                );
            } else if source && !props.is_some_and(|props| props.contains_key("rows")) {
                walk.report.error(
                    "VIEW_PROP_REQUIRED",
                    child(&props_at, "rows"),
                    "A source timeline names its rows",
                );
            }
        }
        "kn.progress" => {
            let froms: Vec<f64> = props
                .and_then(|props| props.get("thresholds"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|threshold| threshold.get("from").and_then(Value::as_f64))
                .collect();
            if froms.windows(2).any(|pair| pair[0] >= pair[1]) {
                walk.report.error(
                    INVALID_PROP,
                    child(&props_at, "thresholds"),
                    "Thresholds ascend by from",
                );
            }
        }
        _ => {}
    }
}

/// Kn-dev spec p6/06 C17: a prop marked `x-kn-state` names a declared state entry whose one
/// concrete type (`null` aside) is the type the component writes. The client's
/// `stateRefProblems` reports the same codes at the same pointer.
fn check_state_ref(writes: &str, entry: &str, at: &str, walk: &mut Walk<'_>) {
    let Some(schema) = walk.state.get(entry).copied() else {
        walk.reference("VIEW_STATE_UNRESOLVED", at, "The state entry is not declared");
        return;
    };
    let types: Vec<&str> = match schema.get("type") {
        Some(Value::String(one)) => vec![one.as_str()],
        Some(Value::Array(many)) => many.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let concrete: Vec<&str> = types.into_iter().filter(|name| *name != "null").collect();
    // Kn-dev spec p2/44 R4: `string-array` is an array of strings.
    let fits = if writes == "string-array" {
        concrete == ["array"]
            && schema
                .get("items")
                .and_then(|items| items.get("type"))
                .is_some_and(|items| match items {
                    Value::String(one) => one == "string",
                    Value::Array(many) => many
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|name| *name != "null")
                        .eq(["string"]),
                    _ => false,
                })
    } else {
        concrete == [writes]
    };
    if !fits {
        walk.report.error(
            "VIEW_STATE_ASSIGNMENT",
            at,
            "The component writes a value of another type than this state entry holds",
        );
    }
}

fn check_slots(descriptor: &Descriptor, slots: Option<&Value>, at: &str, depth: u64, walk: &mut Walk<'_>) {
    let Some(slots) = slots.and_then(Value::as_object) else {
        walk.report.error(INVALID, at, "Slots must be an object");
        return;
    };
    for (name, nodes) in slots {
        let slot_at = child(at, name);
        let Some(slot) = descriptor.slots.iter().find(|slot| &slot.name == name) else {
            walk.report
                .error("VIEW_SLOT_UNKNOWN", slot_at, "The component declares no such slot");
            continue;
        };
        let Some(nodes) = nodes.as_array() else {
            walk.report
                .error("VIEW_SLOT_INVALID", slot_at, "A slot holds a list of nodes");
            continue;
        };
        if !slot.multiple && nodes.len() > 1 {
            walk.report
                .error("VIEW_SLOT_INVALID", &*slot_at, "This slot holds one node");
        }
        for (index, node) in nodes.iter().enumerate() {
            let node_at = format!("{slot_at}/{index}");
            // Kn-dev spec p2/44 R3: a slot's `accepts` names the keys its nodes may have.
            if let Some(accepts) = &slot.accepts {
                let key = node.get("type").and_then(Value::as_str);
                if node.get("kind").and_then(Value::as_str) != Some("component")
                    || !key.is_some_and(|key| accepts.iter().any(|each| each == key))
                {
                    walk.report
                        .error("VIEW_SLOT_INVALID", &*node_at, "This slot does not accept this node");
                }
            }
            check_node(node, &node_at, depth + 1, walk);
        }
    }
}

fn check_events(descriptor: &Descriptor, events: Option<&Value>, at: &str, walk: &mut Walk<'_>) {
    let Some(events) = events.and_then(Value::as_object) else {
        walk.report.error(INVALID, at, "Events must be an object");
        return;
    };
    for (name, actions) in events {
        let event_at = child(at, name);
        if !descriptor.events.iter().any(|event| event == name) {
            walk.report
                .error("VIEW_EVENT_UNKNOWN", event_at, "The component declares no such event");
            continue;
        }
        let Some(actions) = actions.as_array() else {
            walk.report
                .error("VIEW_ACTION_INVALID", event_at, "An event lists action names");
            continue;
        };
        if actions.len() as u64 > walk.input.limits.max_actions_per_event {
            walk.report
                .error("VIEW_LIMIT_EXCEEDED", &*event_at, "The event runs too many actions");
        }
        for (index, action) in actions.iter().enumerate() {
            if !action.as_str().is_some_and(|name| walk.actions.contains(name)) {
                walk.reference(
                    "VIEW_ACTION_UNRESOLVED",
                    &format!("{event_at}/{index}"),
                    "The action is not declared",
                );
            }
        }
    }
}

fn check_action(name: &str, action: &Value, walk: &mut Walk<'_>) {
    const CODE: &str = "VIEW_ACTION_INVALID";
    let at = child("/actions", name);
    if !is_name(name) {
        walk.report.error(CODE, at, "This action name is not allowed");
        return;
    }
    let Some(members) = action.as_object() else {
        walk.report.error(CODE, at, "An action is an object");
        return;
    };
    let kind = members.get("kind").and_then(Value::as_str).unwrap_or_default();
    let (allowed, required): (&[&str], &[&str]) = match kind {
        "navigate" => (&["kind", "routeId", "params"], &["routeId"]),
        "setState" => (&["kind", "name", "value"], &["name", "value"]),
        "openDialog" | "closeDialog" | "submitForm" => (&["kind", "nodeId"], &["nodeId"]),
        "toast" => (&["kind", "message", "severity"], &["message", "severity"]),
        "invoke" => (&["kind", "adapter", "operation", "input"], &["adapter", "operation"]),
        _ => {
            walk.report
                .error(CODE, child(&at, "kind"), "This action kind does not exist");
            return;
        }
    };
    for member in members.keys() {
        if !allowed.contains(&member.as_str()) {
            walk.report
                .error(CODE, child(&at, member), "This member is not part of the action");
        }
    }
    // Kn-dev spec p8/17 R3: each missing member at its own pointer, named.
    let missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|member| !members.contains_key(*member))
        .collect();
    if !missing.is_empty() {
        for member in missing {
            walk.report
                .error(CODE, child(&at, member), &format!("The action needs `{member}`"));
        }
        return;
    }
    match kind {
        "navigate" => navigate(members, &at, walk),
        "setState" => set_state(members, &at, walk),
        "toast" => toast(members, &at, walk),
        "invoke" => invoke(members, &at, walk),
        _ => {
            if matches!(kind, "openDialog" | "closeDialog")
                && members["nodeId"]
                    .as_str()
                    .is_some_and(|id| walk.drawers.get(id) == Some(&true))
            {
                walk.report.error(
                    "VIEW_DRAWER_STATE_AND_ACTION",
                    child(&at, "nodeId"),
                    "A drawer with an openState opens and closes by that state, not by an action",
                );
            }
            if !members["nodeId"].as_str().is_some_and(|id| walk.ids.contains(id)) {
                walk.reference(
                    "VIEW_ACTION_UNRESOLVED",
                    &child(&at, "nodeId"),
                    "The node is not in this view",
                );
            }
        }
    }
}

fn navigate(members: &Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    let route = members["routeId"].as_str().unwrap_or_default();
    if !walk.input.catalog.route(route) {
        walk.reference(
            "VIEW_ACTION_UNRESOLVED",
            &child(at, "routeId"),
            "The route does not exist",
        );
    }
    let Some(params) = members.get("params") else { return };
    let Some(params) = params.as_object() else {
        walk.report
            .error("VIEW_ACTION_INVALID", child(at, "params"), "Params map names to values");
        return;
    };
    for (name, value) in params {
        let param_at = format!("{}/{}", child(at, "params"), name);
        if is_binding(value) {
            binding::check(value, &param_at, Position::Value, walk);
        } else if !value.is_string() {
            walk.report.error(
                "VIEW_ACTION_INVALID",
                param_at,
                "A route parameter is text or a binding",
            );
        }
    }
}

fn set_state(members: &Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    let name = members["name"].as_str().unwrap_or_default();
    let value = &members["value"];
    let value_at = child(at, "value");
    let Some(schema) = walk.state.get(name).copied() else {
        walk.reference(
            "VIEW_STATE_UNRESOLVED",
            &child(at, "name"),
            "The state entry is not declared",
        );
        return;
    };
    if is_binding(value) {
        binding::check(value, &value_at, Position::Value, walk);
        return;
    }
    for mismatch in state::mismatches(&walk.patterns, schema, value, &value_at) {
        walk.report
            .error("VIEW_STATE_ASSIGNMENT", mismatch.pointer, &mismatch.message);
    }
}

fn toast(members: &Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    if !matches!(
        members["severity"].as_str(),
        Some("info" | "success" | "warning" | "error")
    ) {
        walk.report.error(
            "VIEW_ACTION_INVALID",
            child(at, "severity"),
            "This severity does not exist",
        );
    }
    let message = &members["message"];
    if is_binding(message) {
        binding::check(message, &child(at, "message"), Position::Text, walk);
    } else if !message.is_string() {
        walk.report.error(
            "VIEW_ACTION_INVALID",
            child(at, "message"),
            "A toast shows text or a binding",
        );
    }
}

/// The `flow` adapter and its one operation (kn-dev spec p3/12 C13).
pub const FLOW_ADAPTER: &str = "flow";
/// Launches one flow by name.
pub const FLOW_LAUNCH: &str = "flow.launch";
const FLOW_LAUNCH_MEMBERS: [&str; 4] = ["flow", "collection", "id", "input"];

/// The `flow.launch` actions of `definition`, by action name, with their literal flow name when
/// they have one (kn-dev spec p3/12 C13): the config graph's edges and the author limit's asks.
pub fn flow_launches(definition: &Value) -> Vec<(&str, Option<&str>)> {
    let Some(actions) = definition.get("actions").and_then(Value::as_object) else {
        return Vec::new();
    };
    actions
        .iter()
        .filter(|(_, action)| {
            action.get("kind").and_then(Value::as_str) == Some("invoke")
                && action.get("adapter").and_then(Value::as_str) == Some(FLOW_ADAPTER)
        })
        .map(|(name, action)| {
            let flow = action.pointer("/input/flow").and_then(Value::as_str);
            (name.as_str(), flow)
        })
        .collect()
}

/// The `module` adapter (kn-dev spec p6/06 C15): its operation is a direct action's tool key,
/// `<moduleId>.<key>` (kn-dev spec p5/16).
pub const MODULE_ADAPTER: &str = "module";

/// The operations of `definition`'s `module` invokes, each once and sorted: the direct actions a
/// caller's catalog is asked about (kn-dev spec p6/06 C15).
pub fn module_invokes(definition: &Value) -> Vec<&str> {
    let Some(actions) = definition.get("actions").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut found: Vec<&str> = actions
        .values()
        .filter(|action| {
            action.get("kind").and_then(Value::as_str) == Some("invoke")
                && action.get("adapter").and_then(Value::as_str) == Some(MODULE_ADAPTER)
        })
        .filter_map(|action| action.get("operation").and_then(Value::as_str))
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// C13: `flow` is a literal flow name (a binding is `VIEW_ACTION_INVALID`; a name that is no flow
/// `VIEW_ACTION_UNRESOLVED`, a draft's warning and a published view's error), `collection` and
/// `id` come together, and nothing else.
fn flow_launch(input: &Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    const CODE: &str = "VIEW_ACTION_INVALID";
    for member in input.keys().filter(|m| !FLOW_LAUNCH_MEMBERS.contains(&m.as_str())) {
        walk.report.error(
            CODE,
            child(at, member),
            "flow.launch takes flow, collection, id and input",
        );
    }
    if input.contains_key("collection") != input.contains_key("id") {
        walk.report
            .error(CODE, at, "flow.launch names a record by collection and id together");
    }
    let flow_at = child(at, "flow");
    match input.get("flow") {
        Some(Value::String(name)) if !name.is_empty() => {
            if !walk.input.catalog.flow(name) {
                walk.reference("VIEW_ACTION_UNRESOLVED", &flow_at, "No flow has this name");
            }
        }
        Some(_) => walk.report.error(CODE, flow_at, "flow is a flow's name, as a literal"),
        None => walk.report.error(CODE, flow_at, "flow.launch names its flow"),
    }
}

fn invoke(members: &Map<String, Value>, at: &str, walk: &mut Walk<'_>) {
    let adapter = members["adapter"].as_str().unwrap_or_default();
    if !matches!(adapter, "module" | "service" | "flow") {
        walk.report.error(
            "VIEW_ACTION_INVALID",
            child(at, "adapter"),
            "This adapter kind does not exist",
        );
        return;
    }
    let operation = members["operation"].as_str().unwrap_or_default();
    if !walk.input.catalog.adapter(adapter, operation) {
        walk.reference(
            "VIEW_ADAPTER_UNAVAILABLE",
            &child(at, "adapter"),
            "That capability is not installed",
        );
    }
    let Some(input) = members.get("input") else {
        if adapter == FLOW_ADAPTER && operation == FLOW_LAUNCH {
            walk.report
                .error("VIEW_ACTION_INVALID", child(at, "input"), "flow.launch names its flow");
        }
        return;
    };
    let Some(input) = input.as_object() else {
        walk.report
            .error("VIEW_ACTION_INVALID", child(at, "input"), "Input maps names to values");
        return;
    };
    if adapter == FLOW_ADAPTER && operation == FLOW_LAUNCH {
        flow_launch(input, &child(at, "input"), walk);
    }
    for (name, value) in input {
        if is_binding(value) {
            binding::check(
                value,
                &format!("{}/{}", child(at, "input"), name),
                Position::Value,
                walk,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use core_formula::ValueType;
    use serde_json::{Value, json};

    use crate::{Area, Catalog, CollectionField, Descriptor, Input, Limits, Metric, ModuleRoute, validate};

    /// The seeded catalog and one collection, `lines`, whose `netTotal` is derived and not
    /// editable and whose `listPrice` is derived and editable.
    struct Lines {
        components: BTreeMap<String, Descriptor>,
        fields: Vec<CollectionField>,
        fixed: BTreeSet<&'static str>,
    }

    impl Catalog for Lines {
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
            (collection == "lines").then_some(self.fields.as_slice())
        }
        fn derived_fixed(&self, collection: &str, field: &str) -> bool {
            collection == "lines" && self.fixed.contains(field)
        }
    }

    fn lines() -> Lines {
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
        let fields = ["name", "listPrice", "netTotal"]
            .map(|name| CollectionField {
                name: name.to_owned(),
                ..CollectionField::default()
            })
            .to_vec();
        Lines {
            components,
            fields,
            fixed: BTreeSet::from(["netTotal"]),
        }
    }

    fn problems(field_controls: &Value) -> Vec<String> {
        let version = lines().components["kn.record-form"].version.clone();
        let definition = json!({"schemaVersion": 1, "state": {}, "sources": {}, "actions": {}, "nodes": [
            {"kind": "component", "id": "form", "type": "kn.record-form", "componentVersion": version,
             "props": {"collection": "lines", "fieldControls": field_controls}, "slots": {}, "events": {}}]});
        let catalog = lines();
        let report = validate(&Input {
            definition: &definition,
            published: true,
            area: Area::App,
            catalog: &catalog,
            limits: Limits::default(),
            required_renderers: &["web".to_owned()],
            existing: false,
            report_layout: false,
        });
        report
            .diagnostics
            .iter()
            .map(|item| format!("{} {}", item.code, item.pointer))
            .collect()
    }

    /// Kn-dev spec p8/16 R26: a `value` for a derived field the user cannot edit is refused; one
    /// for an editable derived field, or a non-editable one's other settings, is not.
    #[test]
    fn value_on_non_editable_derived_field_is_invalid() {
        assert_eq!(
            problems(&json!({"netTotal": {"value": "5"}, "listPrice": {"value": "7"}})),
            ["VIEW_PROP_INVALID /nodes/0/props/fieldControls/netTotal/value"]
        );
        assert_eq!(
            problems(&json!({"netTotal": {"value": {"$route": "total"}}})),
            ["VIEW_PROP_INVALID /nodes/0/props/fieldControls/netTotal/value"]
        );
        assert!(problems(&json!({"listPrice": {"value": "7"}, "netTotal": {"filter": {}}})).is_empty());
    }
}
