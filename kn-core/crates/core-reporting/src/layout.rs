//! How a report's page is drawn (kn-dev spec p11/02 R24, R25, R41): the check of `layout`, the one
//! the core makes when there is none, and the page a caller gets, a complete `view.v1` definition
//! without the parts they may not see.
//!
//! A layout can draw and nothing else: four blocks that show data, five that hold them and
//! one with the author's words, no event, action or input, and no source but this report's
//! datasets. The blocks' own rules (their props, slots and versions) are core-views', over the
//! catalog this binary carries.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use core_views::{Catalog, CollectionField, Descriptor, Metric, ModuleRoute};
use serde_json::{Map, Value, json};

use crate::access::Kind;
use crate::model::{self, Body, Definition, Node};
use crate::problem::{Problem, token};
use crate::sound::{self, Cut, Shown, What};

/// The blocks that show a dataset.
const DATA: [&str; 4] = ["kn.stat", "kn.chart", "kn.data-table", "kn.pivot"];
/// The block with words of the author's own.
const TEXT: &str = "kn.text";
/// The blocks that hold others.
const HOLDERS: [&str; 5] = ["kn.card", "kn.grid", "kn.section", "kn.tabs", "kn.tab"];
/// The props that lead somewhere or write something: a report's page does neither.
const ACTING: [&str; 7] = [
    "route",
    "params",
    "rowActions",
    "select",
    "selectState",
    "state",
    "points",
];
/// The most columns of a `kn.data-table` (its prop's own bound).
const MOST_COLUMNS: usize = 20;

/// The descriptors of the blocks a layout may use.
struct Blocks(BTreeMap<String, Descriptor>);

static BLOCKS: LazyLock<Blocks> = LazyLock::new(|| {
    let file = core_model::package::CORE_FILES
        .iter()
        .find(|(path, _)| *path == "records/components.json")
        .and_then(|(_, text)| serde_json::from_str::<Value>(text).ok())
        .unwrap_or_default();
    Blocks(
        file.get("records")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Descriptor::from_record)
            .filter(|d| allowed(&d.key))
            .map(|d| (d.key.clone(), d))
            .collect(),
    )
});

impl Catalog for Blocks {
    fn component(&self, key: &str) -> Option<&Descriptor> {
        self.0.get(key)
    }

    fn route(&self, _name: &str) -> bool {
        false
    }

    fn adapter(&self, _adapter: &str, _operation: &str) -> bool {
        false
    }

    fn flow(&self, _name: &str) -> bool {
        false
    }

    fn module_route(&self, _module: &str, _route: &str) -> Option<ModuleRoute> {
        None
    }

    fn metric(&self, _name: &str) -> Option<Metric> {
        None
    }

    fn field_type(&self, _collection: &str, _field: &str) -> Option<core_formula::ValueType> {
        None
    }

    fn collection_fields(&self, _collection: &str) -> Option<&[CollectionField]> {
        None
    }
}

/// Whether a layout may use the block `name`.
pub(crate) fn allowed(name: &str) -> bool {
    DATA.contains(&name) || HOLDERS.contains(&name) || name == TEXT
}

/// The name of the source of the `place`-th dataset. A dataset's key may hold a `_`, a source's
/// name may not.
pub(crate) fn source_name(place: usize) -> String {
    format!("d{place}")
}

/// What the blocks of one dataset may name.
#[derive(Clone, Debug, Default)]
struct Names {
    keys: BTreeSet<String>,
    values: BTreeSet<String>,
    /// A detail list.
    records: bool,
    /// Its result has a total of everything.
    total: bool,
}

/// What a dataset's definition declares.
fn declared(definition: &Definition, dataset: &model::Dataset) -> Names {
    let set = |names: &mut dyn Iterator<Item = &String>| names.cloned().collect::<BTreeSet<String>>();
    match &dataset.body {
        Body::Groups(groups) => Names {
            keys: set(&mut groups.rows.iter().chain(&groups.columns).map(|k| &k.key)),
            values: set(&mut groups.values.iter().map(|v| &v.key)),
            records: false,
            total: (groups.rows.is_empty() || groups.totals.rows)
                && (groups.columns.is_empty() || groups.totals.columns),
        },
        Body::Records(records) => Names {
            keys: set(&mut records.fields.iter().map(|f| &f.key)),
            records: true,
            ..Names::default()
        },
        Body::Blend(blend) => {
            let members: Vec<&model::Groups> = blend
                .of
                .iter()
                .filter_map(|key| {
                    definition.datasets.iter().find_map(|d| match &d.body {
                        Body::Groups(groups) if d.key == *key => Some(groups),
                        _ => None,
                    })
                })
                .collect();
            Names {
                keys: members
                    .first()
                    .map(|m| set(&mut m.rows.iter().map(|k| &k.key)))
                    .unwrap_or_default(),
                values: set(&mut blend.values.iter().map(|v| &v.key)),
                records: false,
                total: members.iter().all(|m| m.totals.rows),
            }
        }
    }
}

/// What a caller sees of a dataset; `None` when it holds nothing for them.
fn visible(datasets: &[sound::Dataset], dataset: &sound::Dataset) -> Option<Names> {
    let of = |keys: &[sound::Key]| keys.iter().map(|k| k.shown.key.clone()).collect::<BTreeSet<String>>();
    let values = |values: &[sound::ValueOf]| values.iter().map(|v| v.shown.key.clone()).collect::<BTreeSet<String>>();
    Some(match &dataset.body {
        sound::Body::Groups(groups) => {
            let groups = groups.as_ref().ok()?;
            Names {
                keys: of(&groups.keys),
                values: values(&groups.values),
                ..Names::default()
            }
        }
        sound::Body::Records(records) => Names {
            keys: records
                .as_ref()
                .ok()?
                .fields
                .iter()
                .map(|(shown, _, _)| shown.key.clone())
                .collect(),
            records: true,
            ..Names::default()
        },
        sound::Body::Blend(blend) => {
            let first = blend.closed.iter().position(|closed| !closed)?;
            let sound::Body::Groups(Ok(head)) = &datasets.get(*blend.of.get(first)?)?.body else {
                return None;
            };
            Names {
                keys: of(head.row_keys()),
                values: values(&blend.values),
                ..Names::default()
            }
        }
    })
}

/// What a path into a dataset names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Named<'p> {
    /// One of its keys, values or fields.
    Data(&'p str),
    /// A total of everything.
    Total(&'p str),
}

/// What a row's path names: `[<key>, "value"]`, `[<value>]` or `["previous", <value>]`.
fn in_row(path: &[Value]) -> Option<&str> {
    let texts: Vec<&str> = path.iter().map(Value::as_str).collect::<Option<_>>()?;
    match texts.as_slice() {
        ["previous", name] | [name] | [name, "value" | "label" | "state"] => Some(name),
        _ => None,
    }
}

/// What a `$source` binding's path names: into one entry of `rows`, or into `total`.
fn in_result(path: &[Value]) -> Option<Named<'_>> {
    match path.split_first()? {
        (first, rest) if first == "total" => in_row(rest).map(Named::Total),
        (first, rest) if first == "rows" => {
            let (place, rest) = rest.split_first()?;
            place.is_u64().then(|| in_row(rest).map(Named::Data))?
        }
        _ => None,
    }
}

/// The paths of a block that start at one row: each prop's pointer and path.
fn row_paths(node: &Node) -> Vec<(String, &Value)> {
    let mut out = Vec::new();
    for name in ["x", "xLabel", "seriesBy", "seriesLabel"] {
        out.extend(node.props.get(name).map(|path| (format!("/{name}"), path)));
    }
    for (list, member) in [("measures", "value"), ("columns", "path")] {
        for (i, entry) in node
            .props
            .get(list)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            out.extend(entry.get(member).map(|path| (format!("/{list}/{i}/{member}"), path)));
        }
    }
    out
}

/// Every `{"$…"}` object of a value, with its pointer.
fn bindings<'v>(value: &'v Value, pointer: String, out: &mut Vec<(String, &'v Map<String, Value>)>) {
    match value {
        Value::Object(map) if map.keys().any(|name| name.starts_with('$')) => out.push((pointer, map)),
        Value::Object(map) => {
            for (name, member) in map {
                bindings(member, format!("{pointer}/{}", token(name)), out);
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                bindings(item, format!("{pointer}/{i}"), out);
            }
        }
        _ => {}
    }
}

/// `{"$source": <dataset>, "path": […]}`.
fn source_of(binding: &Map<String, Value>) -> Option<(&str, &[Value])> {
    if binding.len() != 2 {
        return None;
    }
    let path = binding.get("path")?.as_array()?;
    Some((binding.get("$source")?.as_str()?, path))
}

/// The check of a layout: its problems. Names are judged by the definition, not by what the caller
/// sees, so a layout is as good for an editor as for its owner.
pub(crate) fn check(definition: &Definition) -> Vec<Problem> {
    let Some(nodes) = &definition.layout else {
        return Vec::new();
    };
    let mut check = Check {
        names: definition
            .datasets
            .iter()
            .map(|dataset| (dataset.key.as_str(), declared(definition, dataset)))
            .collect(),
        broken: &definition.broken_datasets,
        problems: Vec::new(),
    };
    nodes.iter().for_each(|node| check.node(node));
    if !check.problems.is_empty() || !definition.broken_datasets.is_empty() {
        return check.problems;
    }
    let view = view(definition, nodes.iter().map(|node| written(node, definition)).collect());
    core_views::validate(&core_views::Input {
        definition: &view,
        published: true,
        area: core_views::Area::App,
        catalog: &*BLOCKS,
        limits: core_views::Limits::default(),
        required_renderers: &[],
        existing: false,
        report_layout: true,
    })
    .diagnostics
    .into_iter()
    .filter(|item| item.severity == core_views::Severity::Error)
    .map(|item| {
        let pointer = format!("/layout{}", item.pointer);
        match item.code {
            "VIEW_COMPONENT_PLACEMENT" | "VIEW_SLOT_INVALID" | "VIEW_SLOT_UNKNOWN" => {
                let name = named_at(&view, &item.pointer);
                Problem::new(pointer, "REPORT_BLOCK_PLACEMENT", &[("name", &name)])
            }
            _ => Problem::new(pointer, "REPORT_BLOCK_INVALID", &[("problem", &item.message)]),
        }
    })
    .collect()
}

/// The type of the innermost node a pointer into a view goes through.
fn named_at(view: &Value, pointer: &str) -> String {
    let mut at = Some(view);
    let mut found = "";
    for part in pointer.split('/').skip(1) {
        at = at.and_then(|value| match part.parse::<usize>() {
            Ok(i) if value.is_array() => value.get(i),
            _ => value.get(part),
        });
        if let Some(name) = at.and_then(|value| value.get("type")).and_then(Value::as_str) {
            found = name;
        }
    }
    found.to_owned()
}

struct Check<'d> {
    names: BTreeMap<&'d str, Names>,
    broken: &'d BTreeSet<String>,
    problems: Vec<Problem>,
}

impl Check<'_> {
    fn report(&mut self, pointer: String, code: &'static str, names: &[(&str, &str)]) {
        self.problems.push(Problem::new(pointer, code, names));
    }

    fn node(&mut self, node: &Node) {
        let props = format!("{}/props", node.pointer);
        for name in ACTING.iter().filter(|name| node.props.contains_key(**name)) {
            let problem = format!("\"{name}\" does something, and a report's page only shows");
            self.report(
                format!("{props}/{name}"),
                "REPORT_BLOCK_INVALID",
                &[("problem", &problem)],
            );
        }
        let mut found = Vec::new();
        for (name, value) in &node.props {
            bindings(value, format!("{props}/{}", token(name)), &mut found);
        }
        let data = DATA.contains(&node.kind.as_str());
        for (pointer, binding) in found {
            if binding.contains_key("$message") {
                continue;
            }
            match source_of(binding).filter(|_| data) {
                Some((dataset, path)) => self.bound(&pointer, dataset, path),
                None => self.report(pointer, "REPORT_BLOCK_BINDING", &[]),
            }
        }
        if data && node.kind != "kn.stat" {
            self.source(node, &props);
        }
        for children in node.slots.values() {
            children.iter().for_each(|child| self.node(child));
        }
    }

    /// The names of `dataset`; `None`, and said, when there is no such dataset.
    fn dataset(&mut self, pointer: &str, dataset: &str) -> Option<Names> {
        let found = self.names.get(dataset).cloned();
        if found.is_none() && !self.broken.contains(dataset) {
            self.report(pointer.to_owned(), "REPORT_BLOCK_BINDING", &[]);
        }
        found
    }

    fn known(&mut self, pointer: &str, dataset: &str, names: &Names, name: &str) {
        if !names.keys.contains(name) && !names.values.contains(name) {
            self.report(
                pointer.to_owned(),
                "REPORT_BLOCK_DATA",
                &[("name", name), ("dataset", dataset)],
            );
        }
    }

    fn bound(&mut self, pointer: &str, dataset: &str, path: &[Value]) {
        let Some(names) = self.dataset(pointer, dataset) else {
            return;
        };
        match in_result(path) {
            None => self.report(format!("{pointer}/path"), "REPORT_BLOCK_BINDING", &[]),
            Some(Named::Total(_)) if !names.total => self.report(
                format!("{pointer}/path"),
                "REPORT_BLOCK_INVALID",
                &[(
                    "problem",
                    "This dataset has no total of everything: ask for it in its \"totals\"",
                )],
            ),
            Some(Named::Data(name) | Named::Total(name)) => {
                self.known(&format!("{pointer}/path"), dataset, &names, name)
            }
        }
    }

    /// A block that reads a whole dataset: its `source` and its paths into a row.
    fn source(&mut self, node: &Node, props: &str) {
        let pointer = format!("{props}/source");
        let Some(dataset) = node.props.get("source").and_then(Value::as_str) else {
            return self.report(pointer, "REPORT_BLOCK_BINDING", &[]);
        };
        let Some(names) = self.dataset(&pointer, dataset) else {
            return;
        };
        if node.kind == "kn.pivot" && names.records {
            self.report(
                pointer,
                "REPORT_BLOCK_INVALID",
                &[("problem", "A list of records has no groups: use kn.data-table")],
            );
        }
        if node.kind == "kn.chart" && node.props.get("rows") != Some(&json!(["rows"])) {
            self.report(format!("{props}/rows"), "REPORT_BLOCK_BINDING", &[]);
        }
        for (at, path) in row_paths(node) {
            let pointer = format!("{props}{at}");
            match path.as_array().and_then(|path| in_row(path)) {
                Some(name) => self.known(&pointer, dataset, &names, name),
                None => self.report(pointer, "REPORT_BLOCK_BINDING", &[]),
            }
        }
    }
}

// ---- the page -------------------------------------------------------------------------------

/// The page's `view.v1` around `nodes`: one source per dataset.
fn view(definition: &Definition, nodes: Vec<Value>) -> Value {
    let sources: Map<String, Value> = definition
        .datasets
        .iter()
        .enumerate()
        .map(|(place, dataset)| (source_name(place), json!({"kind": "report", "dataset": dataset.key})))
        .collect();
    json!({"schemaVersion": 1, "state": {}, "sources": sources, "actions": {}, "nodes": nodes})
}

/// A node as `view.v1` has it, `props` with the datasets by their sources' names.
fn node_json(id: &str, kind: &str, version: &str, props: &Map<String, Value>, slots: Value) -> Value {
    json!({
        "kind": "component", "id": id, "type": kind, "componentVersion": version,
        "props": props, "slots": slots, "events": {},
    })
}

/// `node` with nothing left out.
fn written(node: &Node, definition: &Definition) -> Value {
    let slots: Map<String, Value> = node
        .slots
        .iter()
        .map(|(name, nodes)| {
            let nodes: Vec<Value> = nodes.iter().map(|node| written(node, definition)).collect();
            (name.clone(), json!(nodes))
        })
        .collect();
    let props = sourced(&node.props, definition);
    node_json(&node.id, &node.kind, &node.version, &props, Value::Object(slots))
}

/// The props with each dataset key replaced by its source's name.
fn sourced(props: &Map<String, Value>, definition: &Definition) -> Map<String, Value> {
    fn walk(value: &mut Value, name: &dyn Fn(&str) -> Option<String>) {
        match value {
            Value::Object(map) => {
                if let Some(Value::String(source)) = map.get_mut("$source")
                    && let Some(name) = name(source)
                {
                    *source = name;
                }
                map.values_mut().for_each(|member| walk(member, name));
            }
            Value::Array(items) => items.iter_mut().for_each(|item| walk(item, name)),
            _ => {}
        }
    }
    let name = |key: &str| definition.datasets.iter().position(|d| d.key == key).map(source_name);
    let mut out = props.clone();
    out.values_mut().for_each(|value| walk(value, &name));
    if let Some(Value::String(source)) = out.get_mut("source")
        && let Some(name) = name(source)
    {
        *source = name;
    }
    out
}

fn version(key: &str) -> String {
    BLOCKS
        .0
        .get(key)
        .map_or_else(|| "1.0.0".to_owned(), |d| d.version.clone())
}

fn block(id: &str, key: &str, props: Value, children: Vec<Value>) -> Value {
    let slots = if children.is_empty() {
        json!({})
    } else {
        json!({"children": children})
    };
    let props = props.as_object().cloned().unwrap_or_default();
    node_json(id, key, &version(key), &props, slots)
}

/// The layout the caller of `datasets` gets. `datasets` is `None` when the definition has an error
/// for them: nothing runs, and every dataset says so where it would stand. Nothing of the datasets
/// at the places `left_out` is in it, their name neither (kn-dev spec p11/05 R17).
pub(crate) fn page(definition: &Definition, datasets: Option<&[sound::Dataset]>, left_out: &BTreeSet<usize>) -> Value {
    let seen: Vec<Option<Names>> = (0..definition.datasets.len())
        .map(|place| {
            let datasets = datasets?;
            visible(datasets, datasets.get(place)?)
        })
        .collect();
    let nodes = match &definition.layout {
        Some(nodes) => {
            let mut page = Page {
                definition,
                seen: &seen,
                stopped: left_out.clone(),
                left_out,
            };
            nodes.iter().filter_map(|node| page.node(node)).collect()
        }
        None => definition
            .datasets
            .iter()
            .enumerate()
            .filter(|(place, _)| !left_out.contains(place))
            .flat_map(|(place, dataset)| made(place, dataset, datasets.and_then(|all| all.get(place))))
            .collect(),
    };
    let mut page = view(definition, nodes);
    for place in left_out {
        if let Some(sources) = page["sources"].as_object_mut() {
            sources.remove(&source_name(*place));
        }
    }
    page
}

struct Page<'d> {
    definition: &'d Definition,
    /// What the caller sees of each dataset.
    seen: &'d [Option<Names>],
    /// The datasets already said to hold nothing: once is enough (R36).
    stopped: BTreeSet<usize>,
    left_out: &'d BTreeSet<usize>,
}

impl Page<'_> {
    fn place(&self, dataset: &str) -> Option<usize> {
        self.definition.datasets.iter().position(|d| d.key == dataset)
    }

    /// The node for this caller; `None` when nothing of it is left.
    fn node(&mut self, node: &Node) -> Option<Value> {
        if HOLDERS.contains(&node.kind.as_str()) {
            let mut slots = Map::new();
            for (name, children) in &node.slots {
                let children: Vec<Value> = children.iter().filter_map(|child| self.node(child)).collect();
                if !children.is_empty() {
                    slots.insert(name.clone(), json!(children));
                }
            }
            // A heading over nothing would name what was taken out.
            return (!slots.is_empty()).then(|| {
                let mut props = node.props.clone();
                if let Some(tab) = props.get("defaultTab").cloned()
                    && !slots
                        .values()
                        .filter_map(Value::as_array)
                        .flatten()
                        .any(|child| child.pointer("/props/key") == Some(&tab))
                {
                    props.remove("defaultTab");
                }
                node_json(&node.id, &node.kind, &node.version, &props, Value::Object(slots))
            });
        }
        let mut found = Vec::new();
        node.props
            .iter()
            .for_each(|(name, value)| bindings(value, name.clone(), &mut found));
        let named: Vec<(usize, Option<&str>)> = found
            .iter()
            .filter_map(|(_, binding)| source_of(binding))
            .filter_map(|(dataset, path)| {
                let name = in_result(path).map(|named| match named {
                    Named::Data(name) | Named::Total(name) => name,
                });
                Some((self.place(dataset)?, name))
            })
            .collect();
        let source = node
            .props
            .get("source")
            .and_then(Value::as_str)
            .and_then(|dataset| self.place(dataset));
        let sees = |place: usize, name: &str| {
            self.seen
                .get(place)
                .and_then(Option::as_ref)
                .is_some_and(|names| names.keys.contains(name) || names.values.contains(name))
        };
        let closed = source
            .into_iter()
            .chain(named.iter().map(|(place, _)| *place))
            .find(|place| self.left_out.contains(place) || self.seen.get(*place).is_none_or(Option::is_none));
        if let Some(place) = closed {
            return self.stopped(place, node);
        }
        if named
            .iter()
            .any(|(place, name)| name.is_some_and(|name| !sees(*place, name)))
        {
            return None;
        }
        let mut props = node.props.clone();
        let scatter = props.get("kind").and_then(Value::as_str) == Some("scatter");
        if let Some(place) = source {
            let sees_path = |path: Option<&Value>| {
                path.and_then(Value::as_array)
                    .and_then(|path| in_row(path))
                    .is_some_and(|name| sees(place, name))
            };
            for (list, member) in [("measures", "value"), ("columns", "path")] {
                if let Some(Value::Array(entries)) = props.get_mut(list) {
                    entries.retain(|entry| sees_path(entry.get(member)));
                    // Dots stand at two values: one alone draws none (kn-dev spec p11/04 R28).
                    let least = if scatter && list == "measures" { 2 } else { 1 };
                    if entries.len() < least {
                        return self.whole(place, node);
                    }
                }
            }
            if props.contains_key("x") && !sees_path(props.get("x")) {
                return self.whole(place, node);
            }
            for (path, label) in [("x", "xLabel"), ("seriesBy", "seriesLabel")] {
                if props.contains_key(path) && !sees_path(props.get(path)) {
                    // Without its split a chart would add up nothing: the table says it right.
                    return self.whole(place, node);
                }
                if props.contains_key(label) && !sees_path(props.get(label)) {
                    props.remove(label);
                }
            }
        }
        let props = sourced(&props, self.definition);
        Some(node_json(&node.id, &node.kind, &node.version, &props, json!({})))
    }

    /// The block that says a dataset holds nothing for the caller, once, without the words its
    /// author gave the parts.
    fn stopped(&mut self, place: usize, node: &Node) -> Option<Value> {
        self.stopped
            .insert(place)
            .then(|| pivot(&node.id, place, self.definition.datasets.get(place)))
    }

    /// The whole dataset in place of a block that lost what it is made of.
    fn whole(&self, place: usize, node: &Node) -> Option<Value> {
        let dataset = self.definition.datasets.get(place)?;
        // A detail list has no other form: its table went with its last column.
        (!matches!(dataset.body, Body::Records(_))).then(|| pivot(&node.id, place, Some(dataset)))
    }
}

fn pivot(id: &str, place: usize, dataset: Option<&model::Dataset>) -> Value {
    let mut props = json!({"source": source_name(place)});
    if let (Some(title), Some(props)) = (dataset.and_then(|d| d.title.as_ref()), props.as_object_mut()) {
        props.insert("title".into(), json!(shortened(title, 200)));
    }
    block(id, "kn.pivot", props, Vec::new())
}

fn shortened(text: &str, most: usize) -> String {
    text.chars().take(most).collect()
}

/// How a block writes a figure; `None` when it cannot say its currency, so a block that prints
/// numbers alone is not right for it.
fn written_as(shown: &Shown, currency: Option<&str>) -> Option<Option<Value>> {
    if shown.kind != Kind::Money {
        return (shown.kind == Kind::Number).then(|| shown.format.clone());
    }
    let mut format = shown.format.clone().unwrap_or_else(|| json!({"kind": "currency"}));
    if format.get("kind").and_then(Value::as_str) == Some("currency")
        && let Some(map) = format.as_object_mut()
    {
        map.insert("currency".into(), json!(currency?));
    }
    Some(Some(format))
}

/// The one currency of every amount, when all have the same fixed one.
fn one_currency(values: &[sound::ValueOf]) -> Option<String> {
    let mut found: Option<&String> = None;
    for value in values {
        let sides = match &value.what {
            What::Plain(plain) => vec![&**plain],
            What::Ratio(sides) => vec![&sides.0, &sides.1],
            _ => Vec::new(),
        };
        for plain in sides.into_iter().filter(|plain| plain.table.is_some()) {
            let code = plain.fixed.as_ref()?;
            if found.is_some_and(|found| found != code) {
                return None;
            }
            found = Some(code);
        }
    }
    found.cloned()
}

/// The blocks of a dataset with no layout (R24).
fn made(place: usize, dataset: &model::Dataset, sound: Option<&sound::Dataset>) -> Vec<Value> {
    let id = format!("block-{place}");
    let whole = || vec![pivot(&id, place, Some(dataset))];
    let title = shortened(dataset.title.as_deref().unwrap_or(&dataset.key), 200);
    match sound.map(|sound| &sound.body) {
        Some(sound::Body::Groups(Ok(groups))) => {
            let currency = one_currency(&groups.values);
            let figures: Vec<(&Shown, Option<Option<Value>>)> = groups
                .values
                .iter()
                .map(|value| (&value.shown, written_as(&value.shown, currency.as_deref())))
                .collect();
            if figures.is_empty() || figures.iter().any(|(_, format)| format.is_none()) {
                return whole();
            }
            let formatted = |mut props: Value, format: Option<&Value>| {
                if let (Some(format), Some(props)) = (format, props.as_object_mut()) {
                    props.insert("format".into(), format.clone());
                }
                props
            };
            // A dataset whose keys were all taken out is still a table to its author.
            let keyless = matches!(&dataset.body, Body::Groups(g) if g.rows.is_empty() && g.columns.is_empty());
            if keyless && groups.keys.is_empty() {
                let stats: Vec<Value> = figures
                    .iter()
                    .enumerate()
                    .map(|(i, (shown, format))| {
                        let at = |path: Value| json!({"$source": source_name(place), "path": path});
                        let mut props = json!({
                            "label": shortened(&shown.label, 200),
                            "value": at(json!(["total", shown.key])),
                        });
                        if groups.compare.is_some()
                            && let Some(props) = props.as_object_mut()
                        {
                            props.insert("compare".into(), at(json!(["total", "previous", shown.key])));
                        }
                        let props = formatted(props, format.as_ref().and_then(Option::as_ref));
                        block(&format!("{id}-{i}"), "kn.stat", props, Vec::new())
                    })
                    .collect();
                return if stats.len() == 1 {
                    stats
                } else {
                    vec![block(&id, "kn.grid", json!({}), stats)]
                };
            }
            let timed = |key: &sound::Key| matches!(key.cut, Some(Cut::Time(_)));
            let (rows, columns) = (groups.row_keys(), groups.column_keys());
            let same = figures
                .iter()
                .all(|(shown, format)| (shown.kind, format) == (figures[0].0.kind, &figures[0].1));
            // The one opinion of which chart fits, the builder's too (kn-dev spec p11/04 R23).
            let (offers, _) = kn_chart::suggest(&kn_chart::Shape {
                rows: rows.len(),
                columns: columns.len(),
                time: rows.first().is_some_and(timed),
                column_time: columns.first().is_some_and(timed),
                values: figures.len(),
                one_axis: same,
                withheld: groups.hidden != sound::Hidden::default(),
                ..kn_chart::Shape::default()
            });
            let best = offers.first().map(|offer| offer.kind);
            let (Some(kn_chart::Kind::Line), [over]) = (best, rows) else {
                return whole();
            };
            let measures: Vec<Value> = figures
                .iter()
                .map(|(shown, format)| {
                    let props = json!({"value": [shown.key], "label": shortened(&shown.label, 200)});
                    formatted(props, format.as_ref().and_then(Option::as_ref))
                })
                .collect();
            let mut props = json!({
                "title": title,
                "kind": "line",
                "source": source_name(place),
                "rows": ["rows"],
                "x": [over.shown.key, "value"],
                "xLabel": [over.shown.key, "label"],
                "measures": measures,
            });
            if let ([by], Some(props)) = (columns, props.as_object_mut()) {
                props.insert("seriesBy".into(), json!([by.shown.key, "value"]));
                props.insert("seriesLabel".into(), json!([by.shown.key, "label"]));
            }
            vec![block(&id, "kn.chart", props, Vec::new())]
        }
        Some(sound::Body::Records(Ok(records))) if !records.fields.is_empty() => {
            let columns: Vec<Value> = records
                .fields
                .iter()
                .take(MOST_COLUMNS)
                .map(|(shown, listed, _)| {
                    let label = shortened(&shown.label, 200);
                    // A record the caller cannot open has words in place of its number.
                    if shown.kind == Kind::Number && listed.column.part == 0 {
                        let format = shown.format.clone().unwrap_or_else(|| json!({"kind": "number"}));
                        json!({"label": label, "path": [shown.key, "value"], "format": format})
                    } else {
                        json!({"label": label, "path": [shown.key, "label"]})
                    }
                })
                .collect();
            let props = json!({"label": title, "source": source_name(place), "columns": columns});
            vec![block(&id, "kn.data-table", props, Vec::new())]
        }
        _ => whole(),
    }
}

// ---- a changed report -------------------------------------------------------------------------

/// A layout as a model writes it, with what it need not say filled in: the kind and version of
/// each block, and an id that is free.
pub(crate) fn completed(layout: &mut Value) {
    fn walk(nodes: &mut Value, taken: &mut BTreeSet<String>) {
        for node in nodes
            .as_array_mut()
            .into_iter()
            .flatten()
            .filter_map(Value::as_object_mut)
        {
            node.entry("kind").or_insert_with(|| json!("component"));
            let kind = node.get("type").and_then(Value::as_str).unwrap_or_default().to_owned();
            node.insert("componentVersion".into(), json!(version(&kind)));
            if node
                .get("id")
                .and_then(Value::as_str)
                .is_none_or(|id| !taken.insert(id.to_owned()))
            {
                node.insert("id".into(), json!(free(taken, "block")));
            }
            node.entry("props").or_insert_with(|| json!({}));
            let slots = node.get_mut("slots").and_then(Value::as_object_mut);
            slots
                .into_iter()
                .flat_map(Map::values_mut)
                .for_each(|nodes| walk(nodes, taken));
        }
    }
    walk(&mut layout["nodes"], &mut BTreeSet::new());
}

/// An id with `start` that no block has yet.
fn free(taken: &mut BTreeSet<String>, start: &str) -> String {
    let id = (1..)
        .map(|n| format!("{start}-{n}"))
        .find(|id| !taken.contains(id))
        .unwrap_or_default();
    taken.insert(id.clone());
    id
}

/// The blocks a dataset gets with no layout, as a definition writes them.
fn default_blocks(
    place: usize,
    definition: &Definition,
    sound: &[sound::Dataset],
    taken: &mut BTreeSet<String>,
) -> Vec<Value> {
    fn walk(node: &mut Value, source: &str, key: &str, taken: &mut BTreeSet<String>) {
        if let Some(node) = node.as_object_mut() {
            node.remove("events");
            node.insert("id".into(), json!(free(taken, "block")));
            if let Some(props) = node.get_mut("props") {
                named(props, source, key);
            }
            let slots = node.get_mut("slots").and_then(Value::as_object_mut);
            let nodes = slots
                .into_iter()
                .flat_map(Map::values_mut)
                .filter_map(Value::as_array_mut);
            nodes.flatten().for_each(|node| walk(node, source, key, taken));
        }
    }
    fn named(value: &mut Value, source: &str, key: &str) {
        match value {
            Value::Object(map) => {
                for (name, member) in map {
                    if matches!(name.as_str(), "source" | "$source") && *member == source {
                        *member = json!(key);
                    } else {
                        named(member, source, key);
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|item| named(item, source, key)),
            _ => {}
        }
    }
    let Some(dataset) = definition.datasets.get(place) else {
        return Vec::new();
    };
    let mut nodes = made(place, dataset, sound.get(place));
    let source = source_name(place);
    nodes
        .iter_mut()
        .for_each(|node| walk(node, &source, &dataset.key, taken));
    nodes
}

/// Each dataset's automatic blocks as a definition writes them, by its key, with ids no block of the
/// layout has (kn-dev spec p11/04 R21). A dataset the caller sees nothing of has none.
pub(crate) fn automatic(definition: &Definition, sound: &[sound::Dataset]) -> Map<String, Value> {
    fn ids(nodes: &[Node], out: &mut BTreeSet<String>) {
        for node in nodes {
            out.insert(node.id.clone());
            node.slots.values().for_each(|nodes| ids(nodes, out));
        }
    }
    let mut taken = BTreeSet::new();
    ids(definition.layout.as_deref().unwrap_or_default(), &mut taken);
    let places = definition.datasets.iter().enumerate();
    places
        .map(|(place, dataset)| {
            let blocks = default_blocks(place, definition, sound, &mut taken);
            (dataset.key.clone(), Value::Array(blocks))
        })
        .collect()
}

/// The layout of a changed report (kn-dev spec p11/03 R26): `before`'s, where the blocks of a
/// dataset of `remade` give way to the plain ones, in place, and those of a dataset that is gone
/// go. A dataset of `added` gets the plain blocks at the end.
pub(crate) fn changed(
    before: &Value,
    definition: &Definition,
    sound: &[sound::Dataset],
    remade: &BTreeSet<String>,
    added: &BTreeSet<String>,
) -> Value {
    struct Work<'a> {
        definition: &'a Definition,
        sound: &'a [sound::Dataset],
        remade: &'a BTreeSet<String>,
        taken: BTreeSet<String>,
        done: BTreeSet<usize>,
    }
    fn uses(value: &Value, out: &mut BTreeSet<String>) {
        match value {
            Value::Object(map) => {
                for (name, member) in map {
                    match member.as_str() {
                        Some(key) if matches!(name.as_str(), "source" | "$source") => {
                            out.insert(key.to_owned());
                        }
                        _ => uses(member, out),
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|item| uses(item, out)),
            _ => {}
        }
    }
    fn ids(nodes: &Value, out: &mut BTreeSet<String>) {
        for node in nodes.as_array().into_iter().flatten() {
            out.extend(node["id"].as_str().map(str::to_owned));
            let slots = node.get("slots").and_then(Value::as_object);
            slots
                .into_iter()
                .flat_map(Map::values)
                .for_each(|nodes| ids(nodes, out));
        }
    }
    impl Work<'_> {
        fn blocks(&mut self, key: &str) -> Vec<Value> {
            match self.definition.datasets.iter().position(|own| own.key == key) {
                Some(place) if self.done.insert(place) => {
                    default_blocks(place, self.definition, self.sound, &mut self.taken)
                }
                _ => Vec::new(),
            }
        }

        fn node(&mut self, node: &Value) -> Vec<Value> {
            let mut used = BTreeSet::new();
            uses(&node["props"], &mut used);
            let known = |key: &String| self.definition.datasets.iter().any(|own| own.key == *key);
            if let Some(key) = used
                .iter()
                .find(|key| !known(key) || self.remade.contains(*key))
                .cloned()
            {
                return self.blocks(&key);
            }
            let mut node = node.clone();
            let Some(slots) = node.get_mut("slots").and_then(Value::as_object_mut) else {
                return vec![node];
            };
            let full = slots
                .values()
                .any(|nodes| nodes.as_array().is_some_and(|nodes| !nodes.is_empty()));
            for nodes in slots.values_mut() {
                *nodes = nodes
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|node| self.node(node))
                    .collect();
            }
            let left = slots
                .values()
                .any(|nodes| nodes.as_array().is_some_and(|nodes| !nodes.is_empty()));
            if full && !left { Vec::new() } else { vec![node] }
        }
    }
    let mut work = Work {
        definition,
        sound,
        remade,
        taken: BTreeSet::new(),
        done: BTreeSet::new(),
    };
    ids(&before["nodes"], &mut work.taken);
    let mut nodes: Vec<Value> = before["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|node| work.node(node))
        .collect();
    for key in added {
        nodes.extend(work.blocks(key));
    }
    json!({"nodes": nodes})
}

#[cfg(test)]
mod tests;
