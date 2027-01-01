//! One mounted view (kn-dev spec p2/29, p2/46 R11–R24): its typed state, the sources, the action
//! runner and the binding resolver. It lives for one admitted view version; when its session halts
//! it is dropped, and every late answer of it finds nothing to do.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::check::{
    Limits, RefKind, binding_refs, is_control, source_dependencies, source_inputs, source_order,
    walk_nodes,
};
use crate::daterange::{Clock, init_date_range};
use crate::egress::Request;
use crate::format::Locale;
use crate::io::{
    AdapterStep, HttpCont, Io, Job, PendingKind, REQUEST_TIMEOUT_MS, Reply, StepOutcome,
};
use crate::json::{
    canonical, is_binding, is_safe_integer, js_number, members, object, own_value, str_of, text_of,
};
use crate::values::{Patterns, value_problem};

/// What a binding resolved to. Missing or denied data stays missing; nothing coerces it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Resolved {
    Value(Value),
    Missing,
    Pending,
    Error,
}

/// The host's values a controller reads (R10).
pub(crate) struct Env<'a> {
    /// The session is read-only (kn-dev spec p8/10 R14): every permission it asks reports no
    /// write (`read_only.rs`).
    pub(crate) read_only: bool,
    /// The session's size class is `compact` (R39).
    pub(crate) compact: bool,
    pub(crate) catalog: &'a BTreeMap<String, Value>,
    pub(crate) manifest: &'a Value,
    /// The session's own messages over the manifest's (a definition target's, R37).
    pub(crate) messages: Option<&'a Map<String, Value>>,
    /// The served `currencies` rows (spec p10/03 R35) as the session read them; empty until a
    /// block asks ([`Controller::need_currencies`]) and the read answers.
    pub(crate) currencies: &'a [Value],
    pub(crate) now: &'a str,
    pub(crate) time_zone: &'a str,
    pub(crate) week_start: i64,
    pub(crate) slug: &'a str,
    /// The host context (`core-input.v1` `hostContext`): its `capabilities` say which device
    /// ports the host offers (kn-dev spec p2/45 R1–R3).
    pub(crate) context: &'a Value,
    /// The host's `format` and `plural` (R11).
    pub(crate) locale: &'a dyn Locale,
    /// The core's memo of formatted cell texts (R58).
    pub(crate) cells: &'a crate::models::data_table::CellMemo,
}

/// A message's entry with its values in place: a plural entry's form of `count` by the host's plural
/// rules (R11), else `other`.
pub(crate) fn filled(
    entry: &Value,
    values: &Map<String, Value>,
    locale: &dyn Locale,
) -> Option<String> {
    // A plural message: the form of `count` by the host's plural rules (R11), else `other`.
    let text = match entry {
        Value::Object(forms) => {
            let count = values.get("count").map(|count| text_of(Some(count)));
            let form = count.map(|count| locale.plural(&count));
            form.and_then(|form| forms.get(&form))
                .or_else(|| forms.get("other"))
                .and_then(Value::as_str)?
        }
        other => other.as_str()?,
    };
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close)
                if close > 0
                    && after[..close]
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_') =>
            {
                out.push_str(&text_of(values.get(&after[..close])));
                rest = &after[close + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    Some(out)
}

/// What a session's controller adds to the host's values (`Shared::env_for`).
#[derive(Default)]
pub(crate) struct Held {
    pub(crate) messages: Option<std::sync::Arc<Map<String, Value>>>,
    pub(crate) currencies: std::sync::Arc<Vec<Value>>,
    pub(crate) read_only: bool,
    /// The session's size class is `compact` (R39).
    pub(crate) compact: bool,
}

/// The shared catalog of `currencies` rows (spec p10/03 R35).
const CURRENCIES: &str = "currencies";

impl Env<'_> {
    /// The page is drawn on paper (kn-dev spec p11/05 R3): nothing can be opened there, so
    /// everything is, and a chosen list is written out.
    pub(crate) fn paper(&self) -> bool {
        self.context.get("paper") == Some(&Value::Bool(true))
    }

    /// Whether the host offers the device port `capability` (`scanner`, `location`, …).
    pub(crate) fn offers(&self, capability: &str) -> bool {
        self.context
            .get("capabilities")
            .and_then(Value::as_array)
            .is_some_and(|offered| offered.iter().any(|each| each == capability))
    }

    /// A client setting of the manifest (R36), such as `edge.connect-origins`.
    pub(crate) fn setting(&self, name: &str) -> Option<&Value> {
        self.manifest
            .get("settings")
            .and_then(|settings| settings.get(name))
    }

    /// The manifest's module route `module`/`key` when it lists `method` for this caller.
    pub(crate) fn module_route(&self, module: &str, key: &str, method: &str) -> Option<&Value> {
        self.manifest
            .get("moduleRoutes")
            .and_then(Value::as_array)?
            .iter()
            .find(|route| {
                str_of(route, "module") == Some(module)
                    && str_of(route, "key") == Some(key)
                    && route
                        .get("methods")
                        .and_then(Value::as_array)
                        .is_some_and(|methods| methods.iter().any(|m| m == method))
            })
    }

    /// A module route's workspace-relative path (`/modules/<module>/…`), each `*` the next param.
    pub(crate) fn module_path(&self, route: &Value, params: &[String]) -> String {
        unslug(&route_path(self.slug, route, params), self.slug)
    }

    /// The text of a `ui-messages` key with `{name}` filled; `None` when the manifest has none.
    pub(crate) fn message(&self, key: &str, values: &Map<String, Value>) -> Option<String> {
        let entry = self
            .messages
            .and_then(|messages| messages.get(key))
            .or_else(|| {
                self.manifest
                    .get("messages")
                    .and_then(|messages| messages.get(key))
            })?;
        filled(entry, values, self.locale)
    }
}

pub(crate) const JSON_API: &str = "application/vnd.api+json";
/// Completed reads kept for this mounted view: one read per canonical input.
const MAX_KEPT_READS: usize = 64;
/// The most collection definitions one batched read names (`filter[name][in]`).
const SCHEMA_BATCH: usize = 100;
/// The first segments of first-party keys: never a module's operation.
const FIRST_PARTY: [&str; 3] = ["kn", "shell", "core"];

/// The shared catalog key of the caller's launchable flows.
const LAUNCHABLE_FLOWS: &str = "launchable-flows";
/// The prefix of a label read's catalog key (`controller/labels.rs`).
const LABELS: &str = "labels:";
/// The prefix of the catalog keys of a list of reports (kn-dev spec p11/07).
pub(crate) const REPORT_LISTS: &str = "reports:";
const FILTER_OPERATORS: [&str; 19] = [
    "eq",
    "neq",
    "gt",
    "gte",
    "lt",
    "lte",
    "isnull",
    "contains",
    "containsAny",
    "containsAll",
    "starts",
    "ends",
    "icontains",
    "istarts",
    "iends",
    "ieq",
    "in",
    "ancestorsOf",
    "descendantOf",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadStatus {
    Queued,
    Running,
    Ready,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Paging {
    Idle,
    Loading,
    Failed,
}

#[derive(Debug, Clone)]
struct Read {
    serial: u64,
    key: String,
    spec: Value,
    status: ReadStatus,
    value: Option<Value>,
    next: Option<String>,
    paging: Paging,
    denied: bool,
    users: u32,
    slot: bool,
    http: Option<u64>,
    /// Read again with the value kept (a timeline's move, kn-dev spec p8/31 R5).
    refreshing: bool,
    /// An aggregate's answer waiting for its key labels (`controller/labels.rs`).
    held: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Blocked {
    Idle,
    Pending,
    Missing,
    Error,
}

#[derive(Debug, Clone)]
struct SourceEntry {
    key: Option<String>,
    blocked: Blocked,
}

enum Input {
    Ready { key: String, spec: Value },
    Blocked(Blocked),
}

#[derive(Debug, Clone)]
struct FailureEntry {
    failure: Value,
    event: String,
    index: usize,
}

#[derive(Debug, Clone)]
struct Run {
    node: String,
    event: String,
    list: Vec<String>,
    index: usize,
}

/// A shared catalog's read: pending, its value, or the failed answer's status.
#[derive(Debug, Clone)]
pub(crate) enum Catalog {
    Pending,
    Ready(Value),
    Error(Option<u64>),
}

#[derive(Debug, Clone)]
struct CatalogRead {
    status: Catalog,
    waiting: BTreeSet<String>,
    rows: Vec<Value>,
    pages: u32,
    path: String,
    query: Vec<(String, String)>,
}

pub(crate) struct Controller {
    pub(crate) id: u64,
    /// The session's size class is `compact`.
    pub(crate) compact: bool,
    /// The saved report a `reportPage` target opened (kn-dev spec p11/02 R34).
    pub(crate) report: Option<crate::report::ReportState>,
    session: u64,
    pub(crate) definition: Value,
    pub(crate) limits: Limits,
    state_schemas: Map<String, Value>,
    state: Map<String, Value>,
    /// The state as the view opened, so only what moved from it is a draft (`drafts.rs`).
    initial: Map<String, Value>,
    /// What the tree before this one held unsaved, by node, until each block takes its own back.
    drafts: BTreeMap<String, drafts::NodeDraft>,
    entries: BTreeMap<String, SourceEntry>,
    order: Vec<String>,
    reads: Vec<Read>,
    queue: Vec<u64>,
    holds: BTreeMap<String, u32>,
    nodes: BTreeMap<String, Value>,
    /// Each slotted node's parent and the slot it is in (a record page block reads its ancestor's
    /// record, spec p2/34 R4).
    parents: BTreeMap<String, (String, String)>,
    dialogs: BTreeSet<String>,
    /// What a block's node keeps between events (a date range's choice, its problem).
    locals: BTreeMap<String, Map<String, Value>>,
    /// The mounted blocks with their own reads, and their requests in flight by step.
    blocks: BTreeMap<String, BTreeMap<String, u64>>,
    /// Each shown block's props as last projected (bindings resolved).
    block_props: BTreeMap<String, Map<String, Value>>,
    /// Each `kn.tree` node's loaded tree, expansion, focus and selection.
    trees: BTreeMap<String, crate::models::tree_block::TreeState>,
    /// R40: the collections each block node holds on the socket.
    collection_holds: BTreeMap<String, BTreeSet<String>>,
    /// The catalogs the record blocks share, by key (`collection:<name>`, `field-types`).
    catalogs: BTreeMap<String, CatalogRead>,
    /// The definition reads in flight that name several collections at once, by their catalog
    /// key (`collections:<n>`): the names each one asked for.
    schema_batches: BTreeMap<String, Vec<String>>,
    next_batch: u64,
    /// The session's area (`app`, `setup`): a record's route prefers one of it.
    pub(crate) area: &'static str,
    /// The view is a page (`open`'s `page`, kn-dev spec p8/35 R7).
    pub(crate) framed: bool,
    /// The session's query (`open`'s `target.query`): a views-mode list's URL state.
    pub(crate) query: Map<String, Value>,
    /// Client settings written since the core last took them.
    stored_settings: Vec<(String, Value)>,
    /// The view's name: a section's collapse state is kept under `<view>/<node>`.
    pub(crate) view: String,
    /// The session's own messages over the manifest's (a definition target's, R37).
    pub(crate) messages: Option<std::sync::Arc<Map<String, Value>>>,
    /// The `currencies` rows' attributes, once read.
    currencies: std::sync::Arc<Vec<Value>>,
    /// A collection's id by name, from its definition's `relationships.collection`.
    collection_ids: BTreeMap<String, String>,
    dialog_targets: BTreeSet<String>,
    /// Kn-dev spec p8/28: the drawers (`controller/drawer.rs`).
    pub(crate) drawers: drawer::Drawers,
    /// Kn-dev spec p8/36: the split list (`controller/split.rs`).
    split: split::Split,
    /// A record write of this view succeeded since the last reconcile: a pager's list reads again
    /// (kn-dev spec p8/30 R16).
    written: bool,
    /// The session has an address of its own (`open`'s `target.query` is present, p8/28 R14a).
    pub(crate) addressed: bool,
    running: BTreeSet<(String, String)>,
    failures: BTreeMap<String, FailureEntry>,
    runs: BTreeMap<u64, Run>,
    /// Events a block raised while a run was out, each `(run, node, event)`: they wait for that
    /// run to end (kn-dev spec p8/16 R24: a form saved by a `submitForm` raises `saved` after it).
    after_runs: Vec<(u64, String, String)>,
    /// Events whose run ended, `(node, event)`, dispatched once no run is out, so two lists never
    /// run interleaved (a wizard's `done`, then the form's `saved`).
    raised: Vec<(String, String)>,
    route: Map<String, Value>,
    active: u64,
    live: bool,
    scheduled: bool,
    revision: u64,
    next_serial: u64,
    next_run: u64,
    preview: bool,
    /// A read-only session (kn-dev spec p8/10 R14, `read_only.rs`).
    read_only: bool,
    /// `$formula` bindings compiled by expression and input types (R45); `None` for one that does
    /// not compile. At most [`MAX_COMPILED`]: past it the cache starts again.
    formulas: std::cell::RefCell<BTreeMap<String, Option<core_formula::CompiledFormula>>>,
    /// The compiled patterns of its schemas (kn-dev spec p8/37 R17b).
    pub(crate) patterns: Patterns,
}

/// The compiled formula handles one view keeps (R45).
const MAX_COMPILED: usize = 256;

/// A `$formula` input's type: its state entry's schema when the binding is a `$state`, as
/// admission types it (core-views `state::formula_type`: `boolean`, `integer`, a string's
/// `x-kn-formula-type` of `NUMBER` or its `date` / `date-time` format), else its value's; `None`
/// for a null value, which leaves the binding missing.
fn formula_input_type(schema: Option<&Value>, value: &Value) -> Option<core_formula::ValueType> {
    use core_formula::ValueType;
    if let Some(schema) = schema {
        let kind = match schema.get("type") {
            Some(Value::Array(kinds)) => kinds
                .iter()
                .filter_map(Value::as_str)
                .find(|kind| *kind != "null"),
            other => other.and_then(Value::as_str),
        };
        match kind {
            Some("boolean") => return Some(ValueType::Boolean),
            Some("integer") => return Some(ValueType::Number),
            _ => {}
        }
        if str_of(schema, "x-kn-formula-type") == Some("NUMBER") {
            return Some(ValueType::Number);
        }
        match str_of(schema, "format") {
            Some("date") => return Some(ValueType::Date),
            Some("date-time") => return Some(ValueType::Datetime),
            _ => {}
        }
    }
    match value {
        Value::Bool(_) => Some(ValueType::Boolean),
        Value::Number(_) => Some(ValueType::Number),
        Value::String(_) => Some(ValueType::Text),
        Value::Array(_) | Value::Object(_) => Some(ValueType::Json),
        Value::Null => None,
    }
}

fn failure(code: &str, retryable: bool) -> Value {
    object([
        ("code", Value::from(code)),
        ("retryable", Value::Bool(retryable)),
    ])
}

impl Controller {
    pub(crate) fn new(
        io: &mut Io,
        session: u64,
        definition: Value,
        limits: Limits,
        route: Map<String, Value>,
        preview: bool,
        env: &Env<'_>,
    ) -> Self {
        let empty = Map::new();
        let declared = definition
            .get("state")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let state_schemas: Map<String, Value> = declared
            .iter()
            .map(|(name, entry)| {
                (
                    name.clone(),
                    entry.get("schema").cloned().unwrap_or(Value::Null),
                )
            })
            .collect();
        let state: Map<String, Value> = declared
            .iter()
            .map(|(name, entry)| {
                (
                    name.clone(),
                    entry.get("default").cloned().unwrap_or(Value::Null),
                )
            })
            .collect();
        let sources = definition
            .get("sources")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let order = source_order(sources).unwrap_or_default();
        let entries = order
            .iter()
            .map(|name| {
                (
                    name.clone(),
                    SourceEntry {
                        key: None,
                        blocked: Blocked::Idle,
                    },
                )
            })
            .collect();
        let mut nodes = BTreeMap::new();
        let mut parents = BTreeMap::new();
        for node in walk_nodes(definition.get("nodes")) {
            if let Some(id) = node.get("id").and_then(Value::as_str) {
                nodes.insert(id.to_owned(), node.clone());
                for (slot, children) in members(node.get("slots").filter(|slots| slots.is_object()))
                {
                    for child in children.as_array().into_iter().flatten() {
                        if let Some(child) = str_of(child, "id") {
                            parents.insert(child.to_owned(), (id.to_owned(), slot.clone()));
                        }
                    }
                }
            }
        }
        let dialog_targets = members(definition.get("actions"))
            .filter(|(_, action)| {
                matches!(str_of(action, "kind"), Some("openDialog" | "closeDialog"))
            })
            .filter_map(|(_, action)| str_of(action, "nodeId").map(str::to_owned))
            .collect();
        let mut controller = Self {
            id: io.controller_id(),
            session,
            definition,
            limits,
            state_schemas,
            state,
            initial: Map::new(),
            drafts: BTreeMap::new(),
            entries,
            order,
            reads: Vec::new(),
            queue: Vec::new(),
            holds: BTreeMap::new(),
            nodes,
            dialogs: BTreeSet::new(),
            locals: BTreeMap::new(),
            blocks: BTreeMap::new(),
            block_props: BTreeMap::new(),
            trees: BTreeMap::new(),
            collection_holds: BTreeMap::new(),
            catalogs: BTreeMap::new(),
            schema_batches: BTreeMap::new(),
            next_batch: 0,
            parents,
            query: Map::new(),
            stored_settings: Vec::new(),
            view: String::new(),
            collection_ids: BTreeMap::new(),
            area: "app",
            framed: false,
            dialog_targets,
            drawers: drawer::Drawers::default(),
            split: split::Split::default(),
            written: false,
            addressed: false,
            running: BTreeSet::new(),
            failures: BTreeMap::new(),
            runs: BTreeMap::new(),
            after_runs: Vec::new(),
            raised: Vec::new(),
            route,
            active: 0,
            live: false,
            scheduled: false,
            revision: 0,
            next_serial: 0,
            next_run: 0,
            preview,
            read_only: false,
            compact: false,
            report: None,
            messages: None,
            currencies: std::sync::Arc::default(),
            formulas: std::cell::RefCell::new(BTreeMap::new()),
            patterns: Patterns::default(),
        };
        controller.initialize(env);
        controller.initial = controller.state.clone();
        controller.drawers.nodes = controller
            .nodes
            .iter()
            .filter(|(_, node)| str_of(node, "type") == Some("kn.drawer"))
            .map(|(id, _)| id.clone())
            .collect();
        controller
    }

    /// Each node's state initializer (kn-dev spec p2/43 R31), before any source starts.
    fn initialize(&mut self, env: &Env<'_>) {
        let clock = Clock {
            now: env.now,
            time_zone: env.time_zone,
            week_start: env.week_start,
        };
        let mut writes = Vec::new();
        for node in walk_nodes(self.definition.get("nodes")) {
            if str_of(node, "kind") != Some("component") {
                continue;
            }
            let init = str_of(node, "type")
                .and_then(|key| env.catalog.get(key))
                .and_then(|entry| str_of(entry, "stateInit"));
            if init != Some("date-range") {
                continue;
            }
            if let Some(props) = node.get("props").and_then(Value::as_object) {
                writes.extend(init_date_range(props, &clock).unwrap_or_default());
            }
        }
        for (name, value) in writes {
            self.replace_state(&name, value);
        }
    }

    fn sources(&self) -> &Map<String, Value> {
        static EMPTY: std::sync::LazyLock<Map<String, Value>> = std::sync::LazyLock::new(Map::new);
        self.definition
            .get("sources")
            .and_then(Value::as_object)
            .unwrap_or(&EMPTY)
    }

    pub(crate) fn source_map(&self) -> &Map<String, Value> {
        self.sources()
    }

    pub(crate) fn state_map(&self) -> Map<String, Value> {
        self.definition
            .get("state")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }

    fn action(&self, id: &str) -> Option<&Value> {
        self.definition
            .get("actions")
            .and_then(|actions| actions.get(id))
    }

    pub(crate) fn node(&self, id: &str) -> Option<&Value> {
        self.nodes.get(id)
    }

    /// The mounted blocks that have their own reads.
    pub(crate) fn block_nodes(&self) -> Vec<String> {
        self.blocks.keys().cloned().collect()
    }

    /// A node's parent and the slot it is in.
    pub(crate) fn parent_of(&self, id: &str) -> Option<(&str, &str)> {
        self.parents
            .get(id)
            .map(|(parent, slot)| (parent.as_str(), slot.as_str()))
    }

    /// The nearest ancestor of `id` whose type is one of `keys`.
    pub(crate) fn ancestor(&self, id: &str, keys: &[&str]) -> Option<String> {
        let mut current = id;
        for _ in 0..crate::check::MAX_WALK_DEPTH {
            let (parent, _) = self.parent_of(current)?;
            let kind = self.node(parent).and_then(|node| str_of(node, "type"));
            if kind.is_some_and(|kind| keys.contains(&kind)) {
                return Some(parent.to_owned());
            }
            current = parent;
        }
        None
    }

    pub(crate) fn top_nodes(&self) -> &[Value] {
        self.definition
            .get("nodes")
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }

    // ---- lifecycle ----

    pub(crate) fn start(&mut self, io: &mut Io) {
        if !self.live {
            self.live = true;
            self.schedule(io);
        }
    }

    /// Aborts every read and retires the controller.
    pub(crate) fn stop(&mut self, io: &mut Io) {
        self.live = false;
        let nodes: Vec<String> = self.collection_holds.keys().cloned().collect();
        for node in nodes {
            self.release_collections(io, &node);
        }
        let serials: Vec<u64> = self.reads.iter().map(|read| read.serial).collect();
        for serial in serials {
            self.abandon(io, serial);
        }
        self.reads.clear();
        self.queue.clear();
        self.active = 0;
        for entry in self.entries.values_mut() {
            entry.key = None;
            entry.blocked = Blocked::Idle;
        }
        self.running.clear();
        self.after_runs.clear();
        self.raised.clear();
    }

    /// The host's values changed (context, manifest): every binding resolves again.
    pub(crate) fn touched(&mut self, io: &mut Io) {
        self.changed(io);
    }

    fn changed(&mut self, io: &mut Io) {
        self.revision += 1;
        self.schedule(io);
    }

    fn schedule(&mut self, io: &mut Io) {
        if !self.scheduled {
            self.scheduled = true;
            io.jobs.push_back(Job::Reconcile {
                controller: self.id,
            });
        }
    }

    // ---- bindings ----

    /// A literal stays itself; a binding resolves against the route, the state and the sources.
    pub(crate) fn resolve(&self, value: &Value, env: &Env<'_>) -> Resolved {
        if !is_binding(value) {
            return Resolved::Value(value.clone());
        }
        if let Some(name) = str_of(value, "$route") {
            return match own_value(&Value::Object(self.route.clone()), &Value::from(name)) {
                Some(Value::String(param)) => Resolved::Value(Value::String(param.clone())),
                _ => Resolved::Missing,
            };
        }
        if let Some(name) = str_of(value, "$state") {
            return match self.state.get(name) {
                Some(current) if self.state_schemas.contains_key(name) => {
                    Resolved::Value(current.clone())
                }
                _ => Resolved::Missing,
            };
        }
        if let Some(name) = str_of(value, "$source") {
            return self.resolve_source(name, value.get("path"));
        }
        if let Some(key) = str_of(value, "$message") {
            let mut resolved = Map::new();
            for (name, binding) in members(value.get("values").filter(|values| values.is_object()))
            {
                match self.resolve(binding, env) {
                    Resolved::Pending => return Resolved::Pending,
                    Resolved::Error => return Resolved::Error,
                    Resolved::Value(inner) => {
                        resolved.insert(name.clone(), inner);
                    }
                    Resolved::Missing => {}
                }
            }
            return Resolved::Value(Value::String(
                env.message(key, &resolved)
                    .unwrap_or_else(|| key.to_owned()),
            ));
        }
        if value.get("$formula").is_some_and(Value::is_string) {
            return self.resolve_formula(value, env);
        }
        Resolved::Error
    }

    /// A `$formula` binding (spec p2/29 R11, p2/46 R45) on `core-formula`: explicit named inputs
    /// only, each of which must resolve (a missing, pending or failed one is the binding's state);
    /// evaluated in the view's zone at the input's `now`. A compile or evaluation error is an error.
    fn resolve_formula(&self, binding: &Value, env: &Env<'_>) -> Resolved {
        use core_formula::{Engine, Environment, FieldSchema, FieldType, Limits};
        let expression = str_of(binding, "$formula").unwrap_or_default();
        let mut schema = FieldSchema::new();
        let mut values = Map::new();
        for (name, input) in members(binding.get("inputs").filter(|inputs| inputs.is_object())) {
            let value = match self.resolve(input, env) {
                Resolved::Value(value) => value,
                other => return other,
            };
            let declared = str_of(input, "$state").and_then(|state| self.state_schemas.get(state));
            let Some(value_type) = formula_input_type(declared, &value) else {
                return Resolved::Missing;
            };
            schema.insert(
                name.clone(),
                FieldType {
                    value_type,
                    nullable: true,
                },
            );
            values.insert(name.clone(), value);
        }
        let signature = format!(
            "{expression}\u{0}{}",
            schema
                .iter()
                .map(|(name, field)| format!("{name}:{:?}", field.value_type))
                .collect::<Vec<_>>()
                .join(",")
        );
        let engine = Engine::default();
        let Some(compiled) = self.compiled_as(signature, expression, &schema) else {
            return Resolved::Error;
        };
        let Ok(environment) = Environment::new(env.now, env.time_zone) else {
            return Resolved::Error;
        };
        match engine.evaluate(&compiled, &values, &environment, Limits::default()) {
            Ok(value) => Resolved::Value(value),
            Err(_) => Resolved::Error,
        }
    }

    /// `expression` compiled over `schema`'s fields, kept in the view's cache (R45).
    pub(crate) fn compiled(
        &self,
        expression: &str,
        schema: &core_formula::FieldSchema,
    ) -> Option<core_formula::CompiledFormula> {
        let signature = format!(
            "{expression}\u{0}{}",
            schema
                .iter()
                .map(|(name, field)| format!("{name}:{:?}", field.value_type))
                .collect::<Vec<_>>()
                .join(",")
        );
        self.compiled_as(signature, expression, schema)
    }

    fn compiled_as(
        &self,
        signature: String,
        expression: &str,
        schema: &core_formula::FieldSchema,
    ) -> Option<core_formula::CompiledFormula> {
        let mut cache = self.formulas.borrow_mut();
        if !cache.contains_key(&signature) && cache.len() >= MAX_COMPILED {
            cache.clear();
        }
        cache
            .entry(signature)
            .or_insert_with(|| {
                core_formula::Engine::default()
                    .compile(expression, Some(schema), core_formula::Limits::default())
                    .ok()
            })
            .clone()
    }

    fn resolve_source(&self, name: &str, path: Option<&Value>) -> Resolved {
        let segments: &[Value] = path
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let status = self.source_status(name);
        if status == Resolved::Error
            && segments.first().and_then(Value::as_str) == Some("error")
            && let Some(value) = self
                .read_of(name)
                .and_then(|read| read.value.as_ref())
                .filter(|v| v.is_object())
        {
            return walk(value, segments);
        }
        match status {
            Resolved::Value(value) => walk(&value, segments),
            other => other,
        }
    }

    // ---- sources ----

    /// The whole normalized result of a source, or why there is none.
    pub(crate) fn source_status(&self, name: &str) -> Resolved {
        match self.source_ref(name) {
            Ok(value) => Resolved::Value(value.clone()),
            Err(status) => status,
        }
    }

    /// A ready source's value, borrowed (a 1,000-row page is not copied per projection, R58);
    /// otherwise its status, as `source_status` answers it.
    pub(crate) fn source_ref(&self, name: &str) -> Result<&Value, Resolved> {
        static NULL: Value = Value::Null;
        // A report's sources are its one run's datasets (kn-dev spec p11/02 R41).
        if let (Some(report), Some(dataset)) = (&self.report, crate::report::dataset_of(self, name))
        {
            return match report.form(dataset) {
                Ok(Some(form)) => Ok(form),
                Ok(None) => Err(Resolved::Pending),
                Err(()) => Err(Resolved::Error),
            };
        }
        let Some(entry) = self.entries.get(name) else {
            return Err(Resolved::Missing);
        };
        let Some(key) = &entry.key else {
            return Err(match entry.blocked {
                Blocked::Missing => Resolved::Missing,
                Blocked::Error => Resolved::Error,
                _ => Resolved::Pending,
            });
        };
        match self.reads.iter().find(|read| &read.key == key) {
            Some(read) if read.status == ReadStatus::Ready => {
                Ok(read.value.as_ref().unwrap_or(&NULL))
            }
            Some(read) if read.status == ReadStatus::Error => Err(Resolved::Error),
            _ => Err(Resolved::Pending),
        }
    }

    /// A ready source's paging (`more`: it has a next page; `loading`; `failed`: the last page
    /// read failed).
    pub(crate) fn paging(&self, name: &str) -> (bool, bool, bool) {
        let Some(key) = self.entries.get(name).and_then(|entry| entry.key.as_ref()) else {
            return (false, false, false);
        };
        match self.reads.iter().find(|read| &read.key == key) {
            Some(read) if read.status == ReadStatus::Ready => (
                read.next.is_some(),
                read.paging == Paging::Loading,
                read.paging == Paging::Failed,
            ),
            _ => (false, false, false),
        }
    }

    /// Control sources that failed, for the view-level diagnostics.
    pub(crate) fn failed_controls(&self) -> Vec<String> {
        self.order
            .iter()
            .filter(|name| {
                is_control(self.sources().get(*name)) && self.source_status(name) == Resolved::Error
            })
            .cloned()
            .collect()
    }

    /// Every control source has answered or failed (R37).
    pub(crate) fn controls_settled(&self) -> bool {
        self.sources().iter().all(|(name, source)| {
            !is_control(Some(source)) || self.source_status(name) != Resolved::Pending
        })
    }

    /// Whether the source's read failed with `403`.
    pub(crate) fn denied(&self, name: &str) -> bool {
        self.read_of(name)
            .is_some_and(|read| read.status == ReadStatus::Error && read.denied)
    }

    pub(crate) fn hold(&mut self, io: &mut Io, names: &[String]) {
        for name in names {
            *self.holds.entry(name.clone()).or_insert(0) += 1;
        }
        self.schedule(io);
    }

    pub(crate) fn release(&mut self, io: &mut Io, names: &[String]) {
        for name in names {
            let count = self.holds.get(name).copied().unwrap_or(1).saturating_sub(1);
            if count == 0 {
                self.holds.remove(name);
            } else {
                self.holds.insert(name.clone(), count);
            }
        }
        self.schedule(io);
    }

    /// Repeats a failed read, and nothing else (spec p2/29 R8).
    pub(crate) fn retry_source(&mut self, io: &mut Io, name: &str) {
        // A report's source is its page's run, which the page's own notice repeats.
        if crate::report::dataset_of(self, name).is_some() {
            return;
        }
        let Some(key) = self.entries.get(name).and_then(|entry| entry.key.clone()) else {
            return;
        };
        let Some(position) = self.reads.iter().position(|read| read.key == key) else {
            return;
        };
        if self.reads[position].status == ReadStatus::Error {
            self.reads.remove(position);
            if let Some(entry) = self.entries.get_mut(name) {
                entry.key = None;
                entry.blocked = Blocked::Pending;
            }
            self.changed(io);
        }
    }

    /// Every source reads again (kn-dev spec p6/06 C15): an adapter's call changed records.
    pub(crate) fn reread(&mut self, io: &mut Io) {
        if !self.live {
            return;
        }
        let serials: Vec<u64> = self.reads.iter().map(|read| read.serial).collect();
        for serial in serials {
            self.abandon(io, serial);
        }
        self.reads.clear();
        for entry in self.entries.values_mut() {
            if entry.key.is_some() {
                entry.key = None;
                entry.blocked = Blocked::Pending;
            }
        }
        self.record_written(io);
    }

    /// Reads a source again with what it holds drawn meanwhile; a source not yet read is left to
    /// its own read.
    pub(crate) fn refresh_source(&mut self, io: &mut Io, name: &str) {
        let Some(key) = self.entries.get(name).and_then(|entry| entry.key.clone()) else {
            return;
        };
        let Some(read) = self.reads.iter_mut().find(|read| read.key == key) else {
            return;
        };
        if read.status != ReadStatus::Ready {
            return;
        }
        let Some(request) = list_request(&read.spec, self.limits.source_timeout_ms) else {
            return;
        };
        let cont = HttpCont::Source {
            controller: self.id,
            serial: read.serial,
        };
        if let Some(http) = read.http.take() {
            io.cancel(http);
        }
        if !read.slot {
            read.slot = true;
            self.active += 1;
        }
        read.refreshing = true;
        read.http = io.http(self.session, request, cont);
        if read.http.is_none() {
            read.refreshing = false;
            read.slot = false;
            self.active = self.active.saturating_sub(1);
        }
    }

    /// A record write of this view succeeded: the next reconcile reads a pager's list again (p8/30
    /// R16).
    pub(crate) fn record_written(&mut self, io: &mut Io) {
        self.written = true;
        self.changed(io);
    }

    /// Runs in every reconcile (kn-dev spec p8/30): a pager's page turn and remembered place, the
    /// split view's last row, and the list a pager steps over read again after a write.
    fn sync_queue(&mut self, io: &mut Io, env: &Env<'_>) {
        for node in self.block_nodes() {
            match self.type_of(&node) {
                Some(crate::models::record_pager::KEY) => {
                    crate::models::record_pager::sync(self, io, env, &node);
                }
                Some(crate::models::split_view::KEY) => {
                    crate::models::split_view::sync(self, io, &node);
                }
                _ => {}
            }
        }
        if std::mem::take(&mut self.written) {
            for (node, props) in crate::models::record_pager::lists_of(self) {
                if crate::models::record_list::phase(self, &node) == "ready" {
                    crate::models::record_list::reread(self, io, env, &node, &props);
                }
            }
        }
    }

    /// A node's catalog key.
    pub(crate) fn type_of(&self, id: &str) -> Option<&str> {
        self.node(id).and_then(|node| str_of(node, "type"))
    }

    fn needed(&self) -> BTreeSet<String> {
        fn visit(name: &str, sources: &Map<String, Value>, needed: &mut BTreeSet<String>) {
            if needed.contains(name) || !sources.contains_key(name) {
                return;
            }
            needed.insert(name.to_owned());
            for dependency in source_dependencies(sources.get(name)) {
                visit(&dependency, sources, needed);
            }
        }
        let mut needed = BTreeSet::new();
        for name in &self.order {
            if is_control(self.sources().get(name)) || self.holds.contains_key(name) {
                visit(name, self.sources(), &mut needed);
            }
        }
        needed
    }

    /// Kn-dev spec p8/31 R15: a mounted timeline's fields join its source's `select` and
    /// `include`. `false` while a definition they need is read.
    fn add_move_fields(&self, source: &Value, spec: &mut Value, env: &Env<'_>) -> bool {
        let Some(name) = self
            .sources()
            .iter()
            .find(|(_, each)| *each == source)
            .map(|(name, _)| name.as_str())
        else {
            return true;
        };
        let timelines = self
            .blocks
            .keys()
            .filter(|node| self.type_of(node) == Some(crate::models::interval_tree::KEY))
            .filter_map(|node| self.block_props.get(node));
        let collection = str_of(source, "collection").unwrap_or_default();
        let Ok((select, include)) = crate::models::interval_tree::source_needs(
            name,
            timelines,
            |key| self.catalog_status(key),
            collection,
        ) else {
            return false;
        };
        // No `select` reads every field already.
        if let Some(fields) = spec["select"]
            .as_array_mut()
            .filter(|list| !list.is_empty())
        {
            for field in select {
                if !fields.iter().any(|each| *each == field.as_str()) {
                    fields.push(Value::from(field));
                }
            }
        }
        if !include.is_empty() {
            let mut wanted = source.clone();
            let mut names = wanted["include"].as_array().cloned().unwrap_or_default();
            for field in include {
                if !names.iter().any(|each| *each == field.as_str()) {
                    names.push(Value::from(field));
                }
            }
            wanted["include"] = Value::Array(names);
            spec["include"] = include_spec(&wanted, env);
        }
        true
    }

    fn input_of(&self, source: &Value, env: &Env<'_>) -> Input {
        let kind = str_of(source, "kind").unwrap_or_default();
        // The page's one run answers it, not a read of its own.
        if kind == "report" {
            return Input::Blocked(Blocked::Idle);
        }
        let mut resolved: BTreeMap<String, Value> = BTreeMap::new();
        for (value, pointer) in source_inputs(Some(source)) {
            let value = match self.resolve(&value, env) {
                Resolved::Value(value) => value,
                Resolved::Pending => return Input::Blocked(Blocked::Pending),
                Resolved::Missing => return Input::Blocked(Blocked::Missing),
                Resolved::Error => return Input::Blocked(Blocked::Error),
            };
            if kind == "module-route"
                && pointer.starts_with("/query/")
                && (value.is_null() || value == "")
            {
                continue;
            }
            // Kn-dev spec p8/09 R18: a metric's range or bucket that resolves to nothing is
            // not sent.
            if kind == "metric"
                && !pointer.starts_with("/filter/")
                && (value.is_null() || value == "")
            {
                continue;
            }
            let usable = if kind == "module-route" {
                route_value(&pointer, &value).map(Value::String)
            } else {
                let scalar = value.is_number() || value.is_boolean() || value.is_array();
                let widened = kind == "query"
                    || (kind == "aggregate" && pointer != "/timeBucket")
                    || (kind == "metric" && pointer.starts_with("/filter/"));
                (value.is_string() || (widened && scalar)).then_some(value)
            };
            let Some(usable) = usable else {
                return Input::Blocked(Blocked::Missing);
            };
            resolved.insert(pointer, usable);
        }
        let mut spec = match kind {
            "record" => object([
                ("kind", Value::from("record")),
                (
                    "collection",
                    source.get("collection").cloned().unwrap_or(Value::Null),
                ),
                (
                    "select",
                    source.get("select").cloned().unwrap_or(Value::Null),
                ),
                ("id", Value::String(text_of(resolved.get("/id")))),
            ]),
            "module-route" => module_route_spec(source, &resolved),
            "aggregate" => aggregate_spec(source, &resolved, env.time_zone),
            "metric" => metric_spec(source, &resolved, env.time_zone),
            _ => object([
                ("kind", Value::from("query")),
                (
                    "collection",
                    source.get("collection").cloned().unwrap_or(Value::Null),
                ),
                (
                    "select",
                    source.get("select").cloned().unwrap_or(Value::Null),
                ),
                ("filter", filter_spec(source, &resolved)),
                ("sort", source.get("sort").cloned().unwrap_or(Value::Null)),
                (
                    "pageSize",
                    source.get("pageSize").cloned().unwrap_or(Value::Null),
                ),
                ("include", include_spec(source, env)),
            ]),
        };
        if kind == "query" && !self.add_move_fields(source, &mut spec, env) {
            return Input::Blocked(Blocked::Pending);
        }
        Input::Ready {
            key: canonical(&spec),
            spec,
        }
    }

    pub(crate) fn reconcile(&mut self, io: &mut Io, env: &Env<'_>) {
        self.scheduled = false;
        if !self.live {
            return;
        }
        self.sync_drawers(io, env);
        self.sync_queue(io, env);
        self.sync_split(io, env);
        let needed = self.needed();
        let mut moved = false;
        for name in self.order.clone() {
            let Some(source) = self.sources().get(&name).cloned() else {
                continue;
            };
            let input = if needed.contains(&name) {
                self.input_of(&source, env)
            } else {
                Input::Blocked(Blocked::Idle)
            };
            let key = match &input {
                Input::Ready { key, .. } => Some(key.clone()),
                Input::Blocked(_) => None,
            };
            let current = self.entries.get(&name).and_then(|entry| entry.key.clone());
            if current != key {
                moved = true;
                if let Some(old) = current {
                    self.release_read(io, &old);
                }
                if let Some(entry) = self.entries.get_mut(&name) {
                    entry.key = key;
                }
                if let Input::Ready { key, spec } = &input {
                    self.acquire_read(key, spec);
                }
            }
            if let Input::Blocked(blocked) = input
                && let Some(entry) = self.entries.get_mut(&name)
                && entry.blocked != blocked
            {
                moved = true;
                entry.blocked = blocked;
            }
        }
        self.pump(io, env);
        self.sync_labels(io, env);
        if moved {
            self.revision += 1;
        }
    }

    fn acquire_read(&mut self, key: &str, spec: &Value) {
        if let Some(read) = self.reads.iter_mut().find(|read| read.key == key) {
            read.users += 1;
            return;
        }
        self.next_serial += 1;
        self.reads.push(Read {
            serial: self.next_serial,
            key: key.to_owned(),
            spec: spec.clone(),
            status: ReadStatus::Queued,
            value: None,
            next: None,
            paging: Paging::Idle,
            denied: false,
            users: 1,
            slot: false,
            http: None,
            refreshing: false,
            held: None,
        });
        self.queue.push(self.next_serial);
    }

    fn release_read(&mut self, io: &mut Io, key: &str) {
        let Some(read) = self.reads.iter_mut().find(|read| read.key == key) else {
            return;
        };
        read.users = read.users.saturating_sub(1);
        if read.users > 0 {
            return;
        }
        if read.status == ReadStatus::Ready {
            self.trim_reads();
            return;
        }
        let serial = read.serial;
        self.abandon(io, serial);
        self.reads.retain(|read| read.serial != serial);
    }

    fn trim_reads(&mut self) {
        let mut index = 0;
        while index < self.reads.len() && self.reads.len() > MAX_KEPT_READS {
            let read = &self.reads[index];
            if read.users == 0 && read.status == ReadStatus::Ready {
                self.reads.remove(index);
            } else {
                index += 1;
            }
        }
    }

    /// Aborts a read and gives its slot back at once: a late answer finds nothing to do.
    fn abandon(&mut self, io: &mut Io, serial: u64) {
        let Some(read) = self.reads.iter_mut().find(|read| read.serial == serial) else {
            return;
        };
        if (read.refreshing || matches!(read.status, ReadStatus::Queued | ReadStatus::Running))
            && let Some(http) = read.http.take()
        {
            io.cancel(http);
        }
        if read.slot {
            read.slot = false;
            self.active = self.active.saturating_sub(1);
        }
        self.queue.retain(|queued| *queued != serial);
    }

    fn pump(&mut self, io: &mut Io, env: &Env<'_>) {
        while self.active < self.limits.max_source_concurrency {
            if self.queue.is_empty() {
                return;
            }
            let serial = self.queue.remove(0);
            self.launch(io, env, serial);
        }
    }

    fn launch(&mut self, io: &mut Io, env: &Env<'_>, serial: u64) {
        let Some(read) = self.reads.iter_mut().find(|read| read.serial == serial) else {
            return;
        };
        read.status = ReadStatus::Running;
        read.slot = true;
        self.active += 1;
        let spec = read.spec.clone();
        let cont = HttpCont::Source {
            controller: self.id,
            serial,
        };
        let timeout = self.limits.source_timeout_ms;
        let request = match str_of(&spec, "kind") {
            Some("module-route") => match self.find_route(env, &spec) {
                Some(route) => {
                    let params: Vec<String> = spec
                        .get("params")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .map(|p| text_of(Some(p)))
                        .collect();
                    let query = pairs_of(spec.get("query"));
                    let path = unslug(&route_path(env.slug, &route, &params), env.slug);
                    let mut request = Request::get(path, query, timeout);
                    request
                        .headers
                        .insert("Accept".to_owned(), Value::from(JSON_API));
                    Ok(request)
                }
                None => Err(Some(object([
                    ("status", Value::Null),
                    ("code", Value::Null),
                ]))),
            },
            Some("aggregate") => {
                let collection = str_of(&spec, "collection").unwrap_or_default();
                Ok(Request::get(
                    format!("/api/{collection}/_aggregate"),
                    aggregate_pairs(&spec),
                    timeout,
                ))
            }
            Some("metric") => {
                let metric = str_of(&spec, "metric").unwrap_or_default();
                Ok(Request::get(
                    format!("/api/metric-definitions/{metric}/results"),
                    metric_pairs(&spec),
                    timeout,
                ))
            }
            Some("record") => record_request(&spec, timeout).ok_or(None),
            _ => list_request(&spec, timeout).ok_or(None),
        };
        match request {
            Ok(request) => match io.http(self.session, request, cont) {
                Some(http) => {
                    if let Some(read) = self.reads.iter_mut().find(|read| read.serial == serial) {
                        read.http = Some(http);
                    }
                    self.label_definition(io, &spec);
                }
                None => io.jobs.push_back(Job::ReadFailed {
                    controller: self.id,
                    serial,
                    module: None,
                }),
            },
            Err(module) => io.jobs.push_back(Job::ReadFailed {
                controller: self.id,
                serial,
                module,
            }),
        }
    }

    fn find_route(&self, env: &Env<'_>, spec: &Value) -> Option<Value> {
        let module = str_of(spec, "module")?;
        let key = str_of(spec, "route")?;
        env.manifest
            .get("moduleRoutes")
            .and_then(Value::as_array)?
            .iter()
            .find(|route| {
                str_of(route, "module") == Some(module)
                    && str_of(route, "key") == Some(key)
                    && route
                        .get("methods")
                        .and_then(Value::as_array)
                        .is_some_and(|m| m.iter().any(|m| m == "GET"))
            })
            .cloned()
    }

    /// The answer of a source read.
    pub(crate) fn source_answered(
        &mut self,
        io: &mut Io,
        serial: u64,
        reply: &Reply,
        locale: &dyn Locale,
    ) {
        let Some(read) = self.reads.iter().find(|read| read.serial == serial) else {
            return;
        };
        if !read.slot {
            return;
        }
        let spec = read.spec.clone();
        // Kn-dev spec p8/15 R29: a read that refused its `include` is sent once more without it.
        if included(&spec).is_some() && include_refused(reply) {
            let mut plain = spec.clone();
            plain["plain"] = Value::Bool(true);
            let cont = HttpCont::Source {
                controller: self.id,
                serial,
            };
            if let Some(request) = list_request(&plain, self.limits.source_timeout_ms)
                && let Some(http) = io.http(self.session, request, cont)
                && let Some(read) = self.reads.iter_mut().find(|read| read.serial == serial)
            {
                read.spec = plain;
                read.http = Some(http);
                return;
            }
        }
        let mut outcome = read_outcome(&spec, reply, locale);
        if let ReadOutcome::Ready { value, .. } = &mut outcome {
            self.label_rows(&spec, reply, value);
            // Kn-dev spec p8/36 R37: the answer waits for its key labels.
            if !labels::fields_of(&spec).is_empty()
                && let Some(read) = self.reads.iter_mut().find(|read| read.serial == serial)
            {
                read.http = None;
                read.held = Some(std::mem::take(value));
                self.changed(io);
                return;
            }
        }
        self.settle_read(io, serial, outcome);
    }

    /// Kn-dev spec p8/15 R30: each row's included relationship gains `meta.label`, the included
    /// resource's `meta.displayLabel`, else its display value; a target not served gets none.
    fn label_rows(&self, spec: &Value, reply: &Reply, value: &mut Value) {
        let (Some(fields), Some(body)) = (included(spec), reply.ok_body()) else {
            return;
        };
        let served = body["included"].as_array().map_or(&[][..], Vec::as_slice);
        for row in value["data"].as_array_mut().into_iter().flatten() {
            for field in &fields {
                let linkage = &row["relationships"][field.as_str()]["data"];
                let (Some(kind), Some(id)) = (str_of(linkage, "type"), str_of(linkage, "id"))
                else {
                    continue;
                };
                let Some(resource) = served.iter().find(|each| {
                    str_of(each, "type") == Some(kind) && str_of(each, "id") == Some(id)
                }) else {
                    continue;
                };
                let label = resource["meta"]["displayLabel"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        crate::fields::display_value(resource, self.schema_of(kind))
                    });
                let relationship = &mut row["relationships"][field.as_str()];
                if !relationship["meta"].is_object() {
                    relationship["meta"] = Value::Object(Map::new());
                }
                relationship["meta"]["label"] = Value::from(label);
            }
        }
    }

    /// A read that failed before any request (an unusable query, an unknown module route).
    pub(crate) fn read_failed(&mut self, io: &mut Io, serial: u64, module: Option<Value>) {
        let outcome = match module {
            Some(error) => ReadOutcome::Failed {
                denied: false,
                value: Some(module_failure(error)),
            },
            None => ReadOutcome::Failed {
                denied: false,
                value: None,
            },
        };
        self.settle_read(io, serial, outcome);
    }

    fn settle_read(&mut self, io: &mut Io, serial: u64, outcome: ReadOutcome) {
        let Some(read) = self.reads.iter_mut().find(|read| read.serial == serial) else {
            return;
        };
        if !read.slot {
            return;
        }
        read.slot = false;
        read.http = None;
        self.active = self.active.saturating_sub(1);
        // A refresh that failed keeps what was read.
        if std::mem::take(&mut read.refreshing) && matches!(outcome, ReadOutcome::Failed { .. }) {
            self.changed(io);
            return;
        }
        match outcome {
            ReadOutcome::Ready { value, next } => {
                read.status = ReadStatus::Ready;
                read.value = Some(value);
                read.next = next;
            }
            ReadOutcome::Failed { denied, value } => {
                read.status = ReadStatus::Error;
                read.denied = denied;
                if value.is_some() {
                    read.value = value;
                }
            }
        }
        self.changed(io);
    }

    fn read_of(&self, name: &str) -> Option<&Read> {
        let key = self.entries.get(name)?.key.as_ref()?;
        self.reads.iter().find(|read| &read.key == key)
    }

    /// Reads the source's next page and appends its rows (kn-dev spec p4/16 G2).
    pub(crate) fn load_more(&mut self, io: &mut Io, env: &Env<'_>, name: &str) {
        let Some(read) = self.read_of(name) else {
            return;
        };
        let Some(link) = read.next.clone() else {
            return;
        };
        if !self.live || read.status != ReadStatus::Ready || read.paging == Paging::Loading {
            return;
        }
        let serial = read.serial;
        let spec = read.spec.clone();
        if let Some(read) = self.reads.iter_mut().find(|read| read.serial == serial) {
            read.paging = Paging::Loading;
        }
        self.changed(io);
        let timeout = self.limits.source_timeout_ms;
        let (path, query) = split_link(&link);
        if str_of(&spec, "kind") == Some("module-route") {
            let module = str_of(&spec, "module").unwrap_or_default().to_owned();
            let prefix = format!("/{}/modules/{module}", env.slug);
            if path != prefix && !path.starts_with(&format!("{prefix}/")) {
                io.jobs.push_back(Job::PageFailed {
                    controller: self.id,
                    serial,
                });
                return;
            }
            let mut request = Request::get(unslug(&path, env.slug), query, timeout);
            request
                .headers
                .insert("Accept".to_owned(), Value::from(JSON_API));
            if io
                .http(
                    self.session,
                    request,
                    HttpCont::LoadMore {
                        controller: self.id,
                        serial,
                        module: Some(module),
                    },
                )
                .is_none()
            {
                io.jobs.push_back(Job::PageFailed {
                    controller: self.id,
                    serial,
                });
            }
        } else {
            let request = Request::get(unslug(&path, env.slug), query, timeout);
            if io
                .http(
                    self.session,
                    request,
                    HttpCont::LoadMore {
                        controller: self.id,
                        serial,
                        module: None,
                    },
                )
                .is_none()
            {
                io.jobs.push_back(Job::PageFailed {
                    controller: self.id,
                    serial,
                });
            }
        }
    }

    pub(crate) fn page_answered(&mut self, io: &mut Io, serial: u64, module: bool, reply: &Reply) {
        let spec = self
            .reads
            .iter()
            .find(|read| read.serial == serial)
            .map(|read| read.spec.clone())
            .unwrap_or(Value::Null);
        let page = if module {
            match module_page(reply) {
                Ok((data, meta, next)) => Some((data, meta, next)),
                Err(_) => None,
            }
        } else {
            reply.ok_body().map(|body| {
                (
                    body.get("data").cloned(),
                    body.get("meta").cloned().unwrap_or(Value::Null),
                    next_link(body),
                )
            })
        };
        let Some(read) = self.reads.iter_mut().find(|read| read.serial == serial) else {
            return;
        };
        match page {
            Some((Some(Value::Array(rows)), meta, next)) => {
                let mut labelled = object([("data", Value::Array(rows))]);
                self.label_rows(&spec, reply, &mut labelled);
                let rows = labelled["data"].as_array().cloned().unwrap_or_default();
                let Some(read) = self.reads.iter_mut().find(|read| read.serial == serial) else {
                    return;
                };
                let mut value = read
                    .value
                    .clone()
                    .unwrap_or_else(|| Value::Object(Map::new()));
                let mut data = value
                    .get("data")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                data.extend(rows);
                if let Some(map) = value.as_object_mut() {
                    map.insert("data".to_owned(), Value::Array(data));
                    map.insert("meta".to_owned(), meta);
                }
                read.value = Some(value);
                read.next = next;
                read.paging = Paging::Idle;
            }
            _ => read.paging = Paging::Failed,
        }
        self.changed(io);
    }

    pub(crate) fn page_failed(&mut self, io: &mut Io, serial: u64) {
        let Some(read) = self.reads.iter_mut().find(|read| read.serial == serial) else {
            return;
        };
        read.paging = Paging::Failed;
        self.changed(io);
    }

    // ---- state a block writes ----

    pub(crate) fn state_value(&self, name: &str) -> Option<&Value> {
        self.state_schemas
            .contains_key(name)
            .then(|| self.state.get(name))
            .flatten()
    }

    fn replace_state(&mut self, name: &str, value: Value) -> bool {
        let Some(schema) = self.state_schemas.get(name) else {
            return false;
        };
        if value_problem(&self.patterns, schema, &value).is_some() {
            return false;
        }
        self.state.insert(name.to_owned(), value);
        true
    }

    /// A view input's edit (kn-dev spec p6/06 C17): one entry, validated, as `setState` would.
    pub(crate) fn write_state(&mut self, io: &mut Io, name: &str, value: Value) -> bool {
        if !self.live || !self.replace_state(name, value) {
            return false;
        }
        self.changed(io);
        true
    }

    /// Entries set before the view starts; one its schema refuses is left as it was.
    pub(crate) fn seed_state(&mut self, entries: Vec<(String, Value)>) {
        for (name, value) in entries {
            self.replace_state(&name, value);
        }
    }

    pub(crate) fn is_live(&self) -> bool {
        self.live
    }

    /// Several entries in one commit (kn-dev spec p2/43 R32): every value is checked first, and
    /// one that fails writes nothing.
    pub(crate) fn write_all(&mut self, io: &mut Io, entries: &[(String, Value)]) -> bool {
        if !self.live {
            return false;
        }
        let valid = entries.iter().all(|(name, value)| {
            self.state_schemas
                .get(name)
                .is_some_and(|schema| value_problem(&self.patterns, schema, value).is_none())
        });
        if !valid {
            return false;
        }
        for (name, value) in entries {
            self.state.insert(name.clone(), value.clone());
        }
        self.changed(io);
        true
    }

    /// Refresh (kn-dev spec p2/43 R32): every source whose input binds one of `names` reads again,
    /// even when no value changed. A read in flight is abandoned.
    pub(crate) fn refresh_state(&mut self, io: &mut Io, names: &[String]) {
        if !self.live {
            return;
        }
        let mut keys: BTreeSet<String> = BTreeSet::new();
        for name in &self.order {
            let Some(key) = self.entries.get(name).and_then(|entry| entry.key.clone()) else {
                continue;
            };
            let bound = source_inputs(self.sources().get(name))
                .iter()
                .filter(|(value, _)| is_binding(value))
                .flat_map(|(value, _)| binding_refs(value))
                .any(|item| item.kind == RefKind::State && names.contains(&item.name));
            if bound {
                keys.insert(key);
            }
        }
        let serials: Vec<u64> = self
            .reads
            .iter()
            .filter(|read| keys.contains(&read.key))
            .map(|read| read.serial)
            .collect();
        for serial in serials {
            self.abandon(io, serial);
        }
        self.reads.retain(|read| !keys.contains(&read.key));
        for entry in self.entries.values_mut() {
            if entry.key.as_ref().is_some_and(|key| keys.contains(key)) {
                entry.key = None;
                entry.blocked = Blocked::Pending;
            }
        }
        self.changed(io);
    }

    /// The blocks the tree shows now: a new one starts (its first reads), a gone one cancels its
    /// requests and forgets what it kept. `true` when one started or left.
    pub(crate) fn mount_blocks(
        &mut self,
        io: &mut Io,
        env: &Env<'_>,
        shown: &BTreeMap<String, (String, Map<String, Value>)>,
    ) -> bool {
        let gone: Vec<String> = self
            .blocks
            .keys()
            .filter(|node| !shown.contains_key(*node))
            .cloned()
            .collect();
        let mut moved = !gone.is_empty();
        for node in gone {
            if let Some(calls) = self.blocks.remove(&node) {
                for id in calls.into_values() {
                    io.cancel(id);
                }
            }
            self.locals.remove(&node);
            self.block_props.remove(&node);
            self.trees.remove(&node);
            self.release_collections(io, &node);
        }
        if !self.live {
            return moved;
        }
        for (node, (key, props)) in shown {
            let before = self.block_props.insert(node.clone(), props.clone());
            if before.is_some_and(|before| crate::models::blocks::restarts_on(key, &before, props))
            {
                self.restart_block(io, env, node, key);
                moved = true;
            }
        }
        for (node, (key, props)) in shown {
            if self.blocks.contains_key(node) {
                continue;
            }
            self.blocks.insert(node.clone(), BTreeMap::new());
            crate::models::blocks::start(self, io, env, node, key, props);
            self.restore_block(io, env, node, key);
            moved = true;
        }
        // A parameter's change runs the report again (kn-dev spec p11/02 R34).
        if self.report.is_some() {
            moved |= crate::models::report_page::sync(self, io, env);
        }
        moved
    }

    /// A block drops its requests and what it kept, and reads again from the start (its props
    /// changed, or `$retry` after its read failed).
    pub(crate) fn restart_block(&mut self, io: &mut Io, env: &Env<'_>, node: &str, key: &str) {
        let Some(calls) = self.blocks.get_mut(node) else {
            return;
        };
        for id in std::mem::take(calls).into_values() {
            io.cancel(id);
        }
        self.locals.remove(node);
        self.trees.remove(node);
        let props = self.block_props.get(node).cloned().unwrap_or_default();
        crate::models::blocks::start(self, io, env, node, key, &props);
        self.changed(io);
    }

    /// A block's request through egress (R44); a refused one answers as failed at once. A request
    /// of the same step in flight is cancelled first.
    pub(crate) fn block_http(
        &mut self,
        io: &mut Io,
        node: &str,
        step: &str,
        request: crate::egress::Request,
    ) -> bool {
        let Some(calls) = self.blocks.get_mut(node) else {
            return false;
        };
        if let Some(previous) = calls.remove(step) {
            io.cancel(previous);
        }
        let cont = HttpCont::Block {
            controller: self.id,
            node: node.to_owned(),
            step: step.to_owned(),
        };
        match io.http(self.session, request, cont) {
            Some(id) => {
                calls.insert(step.to_owned(), id);
                true
            }
            None => false,
        }
    }

    /// A block's own timer of `step`; one of the same step still waiting is dropped first.
    pub(crate) fn block_timer(&mut self, io: &mut Io, node: &str, step: &str, after_ms: u64) {
        let Some(calls) = self.blocks.get_mut(node) else {
            return;
        };
        if let Some(previous) = calls.remove(step) {
            io.cancel(previous);
        }
        let cont = crate::io::TimerCont::Block {
            controller: self.id,
            node: node.to_owned(),
            step: step.to_owned(),
        };
        let id = io.timer(self.session, after_ms, cont);
        calls.insert(step.to_owned(), id);
    }

    /// A block's timer fired: dropped when the block left or set it again since.
    pub(crate) fn block_fired(&mut self, io: &mut Io, env: &Env<'_>, node: &str, step: &str) {
        if self
            .blocks
            .get_mut(node)
            .and_then(|calls| calls.remove(step))
            .is_none()
        {
            return;
        }
        let key = self
            .node(node)
            .and_then(|definition| str_of(definition, "type"))
            .unwrap_or_default()
            .to_owned();
        crate::models::blocks::fired(self, io, env, node, &key, step);
    }

    /// A block's `files.pick` (R9). A pick of the same step still open is withdrawn first.
    pub(crate) fn block_pick(
        &mut self,
        io: &mut Io,
        node: &str,
        step: &str,
        accept: Option<&str>,
    ) -> bool {
        let Some(calls) = self.blocks.get_mut(node) else {
            return false;
        };
        if let Some(previous) = calls.remove(step) {
            io.cancel(previous);
        }
        let kind = PendingKind::Pick {
            controller: self.id,
            node: node.to_owned(),
            step: step.to_owned(),
        };
        let id = io.pick(self.session, accept, kind);
        calls.insert(step.to_owned(), id);
        true
    }

    /// A block's device port effect (`scanner.scan {formats, prompt}`, kn-dev spec p2/45 R1),
    /// answered `{value}`. One of the same step still open is withdrawn first.
    pub(crate) fn block_device(
        &mut self,
        io: &mut Io,
        node: &str,
        step: &str,
        kind: &str,
        fields: Value,
    ) -> bool {
        let Some(calls) = self.blocks.get_mut(node) else {
            return false;
        };
        if let Some(previous) = calls.remove(step) {
            io.cancel(previous);
        }
        let pending = PendingKind::Device {
            controller: self.id,
            node: node.to_owned(),
            step: step.to_owned(),
        };
        let id = io.device(self.session, kind, fields, pending);
        calls.insert(step.to_owned(), id);
        true
    }

    /// A block's device port answer: dropped when the block left or asked again since.
    pub(crate) fn block_device_answered(
        &mut self,
        io: &mut Io,
        env: &Env<'_>,
        node: &str,
        step: &str,
        value: &Value,
    ) {
        if self
            .blocks
            .get_mut(node)
            .and_then(|calls| calls.remove(step))
            .is_none()
        {
            return;
        }
        let key = self
            .node(node)
            .and_then(|definition| str_of(definition, "type"))
            .unwrap_or_default()
            .to_owned();
        crate::models::blocks::device(self, io, env, node, &key, step, value);
    }

    /// A block's `ink.render` (p2/45 R3), answered like a pick (`{files}`: one PNG handle with its
    /// size and SHA-256, so the bytes never enter the core). One of the same step still open is
    /// withdrawn first.
    pub(crate) fn block_ink(
        &mut self,
        io: &mut Io,
        node: &str,
        step: &str,
        request: Map<String, Value>,
    ) -> bool {
        let Some(calls) = self.blocks.get_mut(node) else {
            return false;
        };
        if let Some(previous) = calls.remove(step) {
            io.cancel(previous);
        }
        let kind = PendingKind::Pick {
            controller: self.id,
            node: node.to_owned(),
            step: step.to_owned(),
        };
        let id = io.ink(self.session, request, kind);
        calls.insert(step.to_owned(), id);
        true
    }

    /// The mounted blocks of `key`.
    pub(crate) fn mounted_of(&self, key: &str) -> Vec<String> {
        self.blocks
            .keys()
            .filter(|node| {
                self.node(node)
                    .and_then(|definition| str_of(definition, "type"))
                    == Some(key)
            })
            .cloned()
            .collect()
    }

    /// A block's `files.save` of a module route's file through egress (R44); false (nothing
    /// emitted) for a refused path. One of the same step in flight is withdrawn first.
    pub(crate) fn block_download(
        &mut self,
        io: &mut Io,
        node: &str,
        step: &str,
        path: &str,
        name: &str,
    ) -> bool {
        let Some(calls) = self.blocks.get_mut(node) else {
            return false;
        };
        if let Some(previous) = calls.remove(step) {
            io.cancel(previous);
        }
        let cont = HttpCont::Block {
            controller: self.id,
            node: node.to_owned(),
            step: step.to_owned(),
        };
        match io.download(self.session, path, name, cont) {
            Some(id) => {
                calls.insert(step.to_owned(), id);
                true
            }
            None => false,
        }
    }

    /// A block's `files.save` of a workspace file through egress (kn-dev spec p8/26 R26, a list's
    /// export or a bulk job's results; p11/05 R27, a report's file); false (nothing emitted) for a
    /// refused one, and always in a read-only session. One of the same step in flight is withdrawn first.
    pub(crate) fn block_save(
        &mut self,
        io: &mut Io,
        node: &str,
        step: &str,
        file: &crate::egress::SaveRequest<'_>,
    ) -> bool {
        let Some(calls) = self.blocks.get_mut(node) else {
            return false;
        };
        if let Some(previous) = calls.remove(step) {
            io.cancel(previous);
        }
        let cont = HttpCont::Block {
            controller: self.id,
            node: node.to_owned(),
            step: step.to_owned(),
        };
        match io.save(self.session, file, cont) {
            Some(id) => {
                calls.insert(step.to_owned(), id);
                true
            }
            None => false,
        }
    }

    /// A block's `upload` through egress (R44): the link's URL on one of the client setting
    /// `edge.connect-origins`; false (nothing emitted) for a refused one.
    pub(crate) fn block_upload(
        &mut self,
        io: &mut Io,
        env: &Env<'_>,
        node: &str,
        step: &str,
        link: (&str, Map<String, Value>, &str),
    ) -> bool {
        let Some(calls) = self.blocks.get_mut(node) else {
            return false;
        };
        if let Some(previous) = calls.remove(step) {
            io.cancel(previous);
        }
        let origins: Vec<&str> = env
            .setting("edge.connect-origins")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let cont = HttpCont::Block {
            controller: self.id,
            node: node.to_owned(),
            step: step.to_owned(),
        };
        let (url, headers, file) = link;
        match io.upload(self.session, url, headers, file, &origins, cont) {
            Some(id) => {
                calls.insert(step.to_owned(), id);
                true
            }
            None => false,
        }
    }

    /// A block's `files.pick` answer: dropped when the block left or picked again since.
    pub(crate) fn block_picked(
        &mut self,
        io: &mut Io,
        env: &Env<'_>,
        node: &str,
        step: &str,
        files: &[Value],
    ) {
        if self
            .blocks
            .get_mut(node)
            .and_then(|calls| calls.remove(step))
            .is_none()
        {
            return;
        }
        let key = self
            .node(node)
            .and_then(|definition| str_of(definition, "type"))
            .unwrap_or_default()
            .to_owned();
        crate::models::blocks::picked(self, io, env, node, &key, step, files);
    }

    /// A block's answer: dropped when the block left or the step was asked again since.
    pub(crate) fn block_answered(
        &mut self,
        io: &mut Io,
        env: &Env<'_>,
        node: &str,
        step: &str,
        reply: &Reply,
    ) {
        if self
            .blocks
            .get_mut(node)
            .and_then(|calls| calls.remove(step))
            .is_none()
        {
            return;
        }
        let key = self
            .node(node)
            .and_then(|definition| str_of(definition, "type"))
            .unwrap_or_default()
            .to_owned();
        crate::models::blocks::answered(self, io, env, node, &key, step, reply);
    }

    /// Whether a block has a request of `step` in flight.
    pub(crate) fn block_busy(&self, node: &str, step: &str) -> bool {
        self.blocks
            .get(node)
            .is_some_and(|calls| calls.contains_key(step))
    }

    /// Whether a step of `node` whose name starts with `prefix` is in flight.
    pub(crate) fn block_busy_prefix(&self, node: &str, prefix: &str) -> bool {
        self.blocks
            .get(node)
            .is_some_and(|calls| calls.keys().any(|step| step.starts_with(prefix)))
    }

    /// A collection's definition (`/api/collection-definitions/{name}`'s attributes) for `node`,
    /// read once per controller; a block waiting on it resumes when it answers.
    pub(crate) fn collection_schema(&mut self, io: &mut Io, node: &str, name: &str) -> Catalog {
        let key = format!("collection:{name}");
        let path = format!("/api/collection-definitions/{}", encode_component(name));
        self.catalog(io, node, &key, path, Vec::new())
    }

    /// A definition the session already read (a `recordPage` target's, a
    /// `collection-definitions` resource) as the shared `collection:<name>` catalog, so no block
    /// of the page reads it again (spec p2/46 R14).
    pub(crate) fn prime_collection(&mut self, resource: &Value) {
        let attributes = &resource["attributes"];
        let Some(name) = str_of(attributes, "name").filter(|name| !name.is_empty()) else {
            return;
        };
        if let Some(id) = str_of(&resource["relationships"]["collection"]["data"], "id") {
            self.collection_ids.insert(name.to_owned(), id.to_owned());
        }
        let read = CatalogRead {
            status: Catalog::Ready(attributes.clone()),
            waiting: BTreeSet::new(),
            rows: Vec::new(),
            pages: 0,
            path: format!("/api/collection-definitions/{}", encode_component(name)),
            query: Vec::new(),
        };
        self.catalogs.insert(format!("collection:{name}"), read);
    }

    /// The definitions of `names` that this controller has not asked for yet, in one read when
    /// there are two or more: `GET /api/collection-definitions?filter[name][in]=…` serves each
    /// one as `GET …/{name}` would. Each block then asks `collection_schema` for its name as
    /// before and waits on the shared read; a lone name stays its own `GET …/{name}`.
    pub(crate) fn collection_schemas<'a>(
        &mut self,
        io: &mut Io,
        names: impl IntoIterator<Item = &'a str>,
    ) {
        let missing: BTreeSet<&str> = names
            .into_iter()
            .filter(|name| !name.is_empty())
            .filter(|name| !self.catalogs.contains_key(&format!("collection:{name}")))
            .collect();
        // A read-only session's relay admits one definition per read (kn-dev spec p8/17 R17).
        if missing.len() < 2 || !crate::read_only::batch_definitions(self.read_only) {
            return;
        }
        let missing: Vec<&str> = missing.into_iter().collect();
        for chunk in missing.chunks(SCHEMA_BATCH) {
            self.next_batch += 1;
            let key = format!("collections:{}", self.next_batch);
            let query = vec![
                ("filter[name][in]".to_owned(), chunk.join(",")),
                ("page[size]".to_owned(), chunk.len().to_string()),
            ];
            if !self.catalog_read(io, &key, "/api/collection-definitions".to_owned(), query) {
                // Not sent: each block's own `GET …/{name}` asks again.
                continue;
            }
            for name in chunk {
                let read = CatalogRead {
                    status: Catalog::Pending,
                    waiting: BTreeSet::new(),
                    rows: Vec::new(),
                    pages: 0,
                    path: format!("/api/collection-definitions/{}", encode_component(name)),
                    query: Vec::new(),
                };
                self.catalogs.insert(format!("collection:{name}"), read);
            }
            self.schema_batches
                .insert(key, chunk.iter().map(|name| (*name).to_owned()).collect());
        }
    }

    /// A batched definitions read answered: each name gets its resource, a name the page does not
    /// hold is `404` (as its own `GET` would answer), a failed read fails every name.
    fn schemas_answered(&mut self, io: &mut Io, env: &Env<'_>, names: Vec<String>, reply: &Reply) {
        let mut served: BTreeMap<String, Value> = BTreeMap::new();
        let failed = match reply.ok_body() {
            Some(document) => {
                for resource in document["data"].as_array().into_iter().flatten() {
                    if let Some(name) = str_of(&resource["attributes"], "name") {
                        served.insert(name.to_owned(), resource.clone());
                    }
                }
                None
            }
            None => Some(reply.error_status()),
        };
        let mut waiting = BTreeSet::new();
        for name in names {
            let status = match (&failed, served.get(&name)) {
                (Some(status), _) => Catalog::Error(*status),
                (None, Some(resource)) => {
                    let id = str_of(&resource["relationships"]["collection"]["data"], "id");
                    if let Some(id) = id {
                        self.collection_ids.insert(name.clone(), id.to_owned());
                    }
                    Catalog::Ready(resource["attributes"].clone())
                }
                (None, None) => Catalog::Error(Some(404)),
            };
            if let Some(read) = self.catalogs.get_mut(&format!("collection:{name}")) {
                read.status = status;
                waiting.append(&mut read.waiting);
            }
        }
        self.resume_waiting(io, env, waiting);
    }

    fn resume_waiting(&mut self, io: &mut Io, env: &Env<'_>, waiting: BTreeSet<String>) {
        for node in waiting {
            if !self.blocks.contains_key(&node) {
                continue;
            }
            let block = self
                .node(&node)
                .and_then(|definition| str_of(definition, "type"))
                .unwrap_or_default()
                .to_owned();
            crate::models::blocks::resume(self, io, env, &node, &block);
        }
        self.changed(io);
    }

    /// The `field-types` catalog for `node`. A failed read is not fatal: every field is text.
    pub(crate) fn field_types(
        &mut self,
        io: &mut Io,
        node: &str,
    ) -> Option<crate::fields::FieldTypes> {
        let query = vec![("sort".to_owned(), "key".to_owned())];
        match self.catalog(
            io,
            node,
            "field-types",
            "/api/field-types".to_owned(),
            query,
        ) {
            Catalog::Pending => None,
            Catalog::Ready(rows) => Some(crate::fields::field_types_of(
                rows.as_array().map_or(&[], Vec::as_slice),
            )),
            Catalog::Error(_) => Some(crate::fields::FieldTypes::new()),
        }
    }

    /// The session's own part of the values its blocks read.
    pub(crate) fn held(&self) -> Held {
        Held {
            messages: self.messages.clone(),
            currencies: self.currencies.clone(),
            read_only: self.read_only,
            compact: self.compact,
        }
    }

    /// Asks for the `currencies` rows when one of `fields`, which a block is about to edit, is
    /// money (spec p10/03 R33, R35): once per session, and again after a failed read. The block
    /// does not wait: its picker and digits fill in when the read answers. A read-only session
    /// edits nothing, so it never asks.
    pub(crate) fn need_currencies<'a>(
        &mut self,
        io: &mut Io,
        fields: impl IntoIterator<Item = &'a Value>,
        types: &crate::fields::FieldTypes,
    ) {
        if self.read_only
            || !fields
                .into_iter()
                .any(|field| crate::fields::renderer_of(field, types) == "money")
        {
            return;
        }
        match self.catalog_status(CURRENCIES) {
            Some(Catalog::Pending | Catalog::Ready(_)) => return,
            Some(Catalog::Error(_)) | None => {}
        }
        let path = "/api/currencies".to_owned();
        // Every row: an inactive currency is not offered, but a stored amount still needs its
        // exponent (R11).
        let query: Vec<(String, String)> = [
            ("fields[currencies]", "code,exponent,name,symbol,active"),
            ("sort", "code"),
            ("page[size]", "200"),
        ]
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .into();
        let status = if self.catalog_read(io, CURRENCIES, path.clone(), query.clone()) {
            Catalog::Pending
        } else {
            Catalog::Error(None)
        };
        let read = CatalogRead {
            status,
            waiting: BTreeSet::new(),
            rows: Vec::new(),
            pages: 0,
            path,
            query,
        };
        self.catalogs.insert(CURRENCIES.to_owned(), read);
    }

    fn catalog(
        &mut self,
        io: &mut Io,
        node: &str,
        key: &str,
        path: String,
        query: Vec<(String, String)>,
    ) -> Catalog {
        if let Some(read) = self.catalogs.get_mut(key) {
            if matches!(read.status, Catalog::Pending) {
                read.waiting.insert(node.to_owned());
            }
            return read.status.clone();
        }
        let mut read = CatalogRead {
            status: Catalog::Pending,
            waiting: BTreeSet::from([node.to_owned()]),
            rows: Vec::new(),
            pages: 0,
            path: path.clone(),
            query: query.clone(),
        };
        if !self.catalog_read(io, key, path, query) {
            read.status = Catalog::Error(None);
            read.waiting.clear();
        }
        let status = read.status.clone();
        self.catalogs.insert(key.to_owned(), read);
        status
    }

    fn catalog_read(
        &mut self,
        io: &mut Io,
        key: &str,
        path: String,
        query: Vec<(String, String)>,
    ) -> bool {
        let cont = HttpCont::Catalog {
            controller: self.id,
            key: key.to_owned(),
        };
        let request = crate::egress::Request::get(path, query, crate::io::REQUEST_TIMEOUT_MS);
        io.http(self.session, request, cont).is_some()
    }

    /// A catalog's read answered: the field types follow their pages by key (`fetchAllByKey`, at
    /// most 100); the waiting blocks resume.
    pub(crate) fn catalog_answered(
        &mut self,
        io: &mut Io,
        env: &Env<'_>,
        key: &str,
        reply: &Reply,
    ) {
        if let Some(names) = self.schema_batches.remove(key) {
            self.schemas_answered(io, env, names, reply);
            return;
        }
        let Some(read) = self.catalogs.get_mut(key) else {
            return;
        };
        match reply.ok_body() {
            // Lists paged by their sort key (`fetchAllByKey`).
            Some(document)
                if key == "field-types"
                    || key == CURRENCIES
                    || key == crate::models::activity::SOURCES =>
            {
                let by = match key {
                    "field-types" => "key",
                    CURRENCIES => "code",
                    _ => "name",
                };
                let rows = document["data"].as_array().cloned().unwrap_or_default();
                let last = rows
                    .last()
                    .and_then(|row| row["attributes"][by].as_str())
                    .map(str::to_owned);
                read.rows.extend(rows);
                read.pages += 1;
                let more =
                    !document["links"]["next"].is_null() && document["links"].get("next").is_some();
                if let (true, Some(last)) = (more && read.pages < 100, last) {
                    let mut query = read.query.clone();
                    query.push((format!("filter[{by}][gt]"), last));
                    let path = read.path.clone();
                    if self.catalog_read(io, key, path, query) {
                        return;
                    }
                }
                if let Some(read) = self.catalogs.get_mut(key) {
                    let rows = std::mem::take(&mut read.rows);
                    if key == CURRENCIES {
                        self.currencies = std::sync::Arc::new(
                            rows.iter().map(|row| row["attributes"].clone()).collect(),
                        );
                    }
                    read.status = Catalog::Ready(Value::Array(rows));
                }
            }
            // Kn-dev spec p8/23 R15: the caller's launchable flows, one page (the first 200); a flow
            // beyond it is not known to be launchable, so its action stays hidden.
            Some(document)
                if key == LAUNCHABLE_FLOWS
                    || key.starts_with(LABELS)
                    || key.starts_with(REPORT_LISTS) =>
            {
                read.status = Catalog::Ready(document["data"].clone());
                crate::models::record_reports::keep(io, env, key, &document["data"]);
            }
            Some(document) => {
                read.status = Catalog::Ready(document["data"]["attributes"].clone());
                let id = str_of(
                    &document["data"]["relationships"]["collection"]["data"],
                    "id",
                );
                if let (Some(name), Some(id)) = (key.strip_prefix("collection:"), id) {
                    self.collection_ids.insert(name.to_owned(), id.to_owned());
                }
            }
            None => read.status = Catalog::Error(reply.error_status()),
        }
        let waiting = self
            .catalogs
            .get_mut(key)
            .map(|read| std::mem::take(&mut read.waiting))
            .unwrap_or_default();
        self.resume_waiting(io, env, waiting);
    }

    /// The `activity-sources` rows (kn-dev spec p8/25 R20), every page by name, once per session.
    pub(crate) fn activity_sources(&mut self, io: &mut Io, node: &str) -> Catalog {
        self.catalog(
            io,
            node,
            crate::models::activity::SOURCES,
            "/api/activity-sources".to_owned(),
            vec![("sort".to_owned(), "name".to_owned())],
        )
    }

    /// A list of reports (kn-dev spec p11/07 R1, R7), read once per session under `key`, which
    /// starts with [`REPORT_LISTS`].
    pub(crate) fn reports_list(
        &mut self,
        io: &mut Io,
        node: &str,
        key: &str,
        query: &[(&str, String)],
    ) -> Catalog {
        let query = query
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.clone()))
            .collect();
        self.catalog(io, node, key, "/api/reports".to_owned(), query)
    }

    /// A list the core kept from another session, as if it had been read under `key`.
    pub(crate) fn give_list(&mut self, key: &str, rows: Value) {
        self.catalogs
            .entry(key.to_owned())
            .or_insert_with(|| CatalogRead {
                status: Catalog::Ready(rows),
                waiting: BTreeSet::new(),
                rows: Vec::new(),
                pages: 0,
                path: String::new(),
                query: Vec::new(),
            });
    }

    /// A catalog's state as last read, without asking for it.
    pub(crate) fn catalog_status(&self, key: &str) -> Option<&Catalog> {
        self.catalogs.get(key).map(|read| &read.status)
    }

    /// A collection's definition when it has been read.
    pub(crate) fn schema_of(&self, name: &str) -> Option<&Value> {
        match self.catalog_status(&format!("collection:{name}")) {
            Some(Catalog::Ready(schema)) => Some(schema),
            _ => None,
        }
    }

    /// The field types as read so far; a failed read is an empty catalog.
    pub(crate) fn known_field_types(&self) -> crate::fields::FieldTypes {
        match self.catalog_status("field-types") {
            Some(Catalog::Ready(rows)) => {
                crate::fields::field_types_of(rows.as_array().map_or(&[], Vec::as_slice))
            }
            _ => crate::fields::FieldTypes::new(),
        }
    }

    /// A read collection's id (`list-views`' `collectionId`).
    pub(crate) fn collection_id(&self, name: &str) -> Option<&str> {
        self.collection_ids.get(name).map(String::as_str)
    }

    /// The session's query.
    pub(crate) fn route_query(&self) -> &Map<String, Value> {
        &self.query
    }

    /// A list's state changed by the user (kn-dev spec p8/34 R2): the session's query takes its
    /// list parameters and the host writes them into the address. A preview keeps it.
    pub(crate) fn write_route_query(&mut self, io: &mut Io, query: Map<String, Value>) {
        for name in crate::query::LIST_PARAMS {
            self.query.remove(name);
        }
        self.query.extend(query.clone());
        if !self.preview {
            io.route_query(self.session, query);
        }
    }

    /// The report page's chosen values go into the address (kn-dev spec p11/02 R29): the host
    /// drops every other `p.` member and pushes one entry. A page inside another has no address.
    pub(crate) fn write_parameters(&self, io: &mut Io, query: Map<String, Value>) {
        if self.addressed && !self.preview {
            io.route_query_history(self.session, query, "parameters");
        }
    }

    /// The mounted `kn.record-list` nodes with their props as last projected.
    pub(crate) fn list_nodes(&self) -> Vec<(String, Map<String, Value>)> {
        self.blocks
            .keys()
            .filter(|node| {
                self.node(node)
                    .and_then(|definition| str_of(definition, "type"))
                    == Some("kn.record-list")
            })
            .map(|node| {
                let props = self.block_props.get(node).cloned().unwrap_or_default();
                (node.clone(), props)
            })
            .collect()
    }

    /// A client setting this session stored (p8/34 R7), for the core's copy of the manifest.
    pub(crate) fn store_setting(&mut self, key: &str, value: Value) {
        self.stored_settings.push((key.to_owned(), value));
    }

    pub(crate) fn take_stored_settings(&mut self) -> Vec<(String, Value)> {
        std::mem::take(&mut self.stored_settings)
    }

    /// The session's route parameters.
    pub(crate) fn route_params(&self) -> &Map<String, Value> {
        &self.route
    }

    /// A failed catalog is read again on the next ask (a block's `$retry`).
    pub(crate) fn forget_failed_catalogs(&mut self) {
        self.catalogs
            .retain(|_, read| !matches!(read.status, Catalog::Error(_)));
    }

    /// A block holds the collections it shows on the socket (R40), in place of what it held.
    pub(crate) fn hold_collections(
        &mut self,
        io: &mut Io,
        node: &str,
        collections: BTreeSet<String>,
    ) {
        if !self.blocks.contains_key(node) {
            return;
        }
        let before = self.collection_holds.remove(node).unwrap_or_default();
        for name in collections.difference(&before) {
            io.hold_collection(name);
        }
        for name in before.difference(&collections) {
            io.release_collection(name);
        }
        if !collections.is_empty() {
            self.collection_holds.insert(node.to_owned(), collections);
        }
    }

    fn release_collections(&mut self, io: &mut Io, node: &str) {
        for name in self.collection_holds.remove(node).unwrap_or_default() {
            io.release_collection(&name);
        }
    }

    /// A held collection changed (R40, `record.changed`), or every one may have (`resync`, with
    /// `None`): each block holding it reads again what it shows of it.
    pub(crate) fn collection_changed(
        &mut self,
        io: &mut Io,
        env: &Env<'_>,
        collection: Option<&str>,
        record: Option<&str>,
    ) {
        let nodes: Vec<(String, Vec<String>)> = self
            .collection_holds
            .iter()
            .filter_map(|(node, held)| {
                let names: Vec<String> = held
                    .iter()
                    .filter(|name| collection.is_none_or(|changed| changed == name.as_str()))
                    .cloned()
                    .collect();
                (!names.is_empty()).then(|| (node.clone(), names))
            })
            .collect();
        for (node, names) in nodes {
            let key = self
                .node(&node)
                .and_then(|definition| str_of(definition, "type"))
                .unwrap_or_default()
                .to_owned();
            for name in names {
                crate::models::blocks::changed(self, io, env, &node, &key, &name, record);
            }
        }
    }

    /// A tree node's state, taken out to change; `put_tree` puts it back.
    pub(crate) fn take_tree(&mut self, node: &str) -> Option<crate::models::tree_block::TreeState> {
        if !self.blocks.contains_key(node) {
            return None;
        }
        Some(self.trees.remove(node).unwrap_or_default())
    }

    /// Puts a tree node's state back; the tree projects it again.
    pub(crate) fn put_tree(
        &mut self,
        io: &mut Io,
        node: &str,
        state: crate::models::tree_block::TreeState,
    ) {
        if self.blocks.contains_key(node) {
            self.trees.insert(node.to_owned(), state);
            self.changed(io);
        }
    }

    pub(crate) fn tree(&self, node: &str) -> Option<&crate::models::tree_block::TreeState> {
        self.trees.get(node)
    }

    /// Withdraws a block's request of `step`, if it is in flight.
    pub(crate) fn block_cancel(&mut self, io: &mut Io, node: &str, step: &str) {
        if let Some(id) = self
            .blocks
            .get_mut(node)
            .and_then(|calls| calls.remove(step))
        {
            io.cancel(id);
        }
    }

    /// A shown block's props as the tree last projected them.
    /// Whether the session is a preview (the builder's): its effects are inert.
    pub(crate) fn preview(&self) -> bool {
        self.preview
    }

    /// Whether the session is read-only (kn-dev spec p8/10 R14): it never writes.
    pub(crate) fn read_only(&self) -> bool {
        self.read_only
    }

    /// Set once, by the core, before the controller starts.
    pub(crate) fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    pub(crate) fn block_props(&self, node: &str) -> Option<&Map<String, Value>> {
        self.block_props.get(node)
    }

    /// A node's kept value.
    pub(crate) fn local(&self, node: &str, name: &str) -> Option<&Value> {
        self.locals.get(node).and_then(|kept| kept.get(name))
    }

    /// What each node keeps, with the node's type, for a changed definition of the same page.
    pub(crate) fn take_locals(&mut self) -> BTreeMap<String, (Value, Map<String, Value>)> {
        std::mem::take(&mut self.locals)
            .into_iter()
            .filter_map(|(id, kept)| {
                let kind = self.node(&id)?.get("type")?.clone();
                Some((id, (kind, kept)))
            })
            .collect()
    }

    /// Gives back what [`Self::take_locals`] took to each node that is still of its type; what this
    /// controller already keeps wins.
    pub(crate) fn give_locals(&mut self, kept: BTreeMap<String, (Value, Map<String, Value>)>) {
        let page = self.report.as_ref().map(|report| report.node.clone());
        for (id, (kind, kept)) in kept {
            let same = self.node(&id).and_then(|node| node.get("type")) == Some(&kind);
            if !same || page.as_ref() == Some(&id) {
                continue;
            }
            let now = self.locals.entry(id).or_default();
            for (name, value) in kept {
                now.entry(name).or_insert(value);
            }
        }
    }

    /// Keeps a node's value; the tree projects it again.
    pub(crate) fn set_local(&mut self, io: &mut Io, node: &str, name: &str, value: Value) {
        let kept = self.locals.entry(node.to_owned()).or_default();
        if kept.get(name) != Some(&value) {
            kept.insert(name.to_owned(), value);
            self.changed(io);
        }
    }

    // ---- nodes ----

    /// Strict boolean true mounts; pending shows chrome; anything else hides (spec p2/29 R11).
    /// A node's `visibleWhen` composes with `visible` by AND, and is not evaluated unless
    /// `visible` holds (kn-dev spec p8/24 R5).
    pub(crate) fn visibility(&self, node: &Value, env: &Env<'_>) -> Resolved {
        let visible = self.visible_binding(node, env);
        match node.get(crate::models::record_when::MEMBER) {
            Some(when) if matches!(visible, Resolved::Value(Value::Bool(true))) => {
                crate::models::record_when::visibility(self, env, node, when)
            }
            _ => visible,
        }
    }

    fn visible_binding(&self, node: &Value, env: &Env<'_>) -> Resolved {
        match node.get("visible") {
            None | Some(Value::Bool(true)) => Resolved::Value(Value::Bool(true)),
            Some(Value::Bool(false)) => Resolved::Value(Value::Bool(false)),
            Some(binding) => match self.resolve(binding, env) {
                Resolved::Value(Value::Bool(true)) => Resolved::Value(Value::Bool(true)),
                Resolved::Pending => Resolved::Pending,
                Resolved::Error => Resolved::Error,
                _ => Resolved::Value(Value::Bool(false)),
            },
        }
    }

    /// The consumer sources a mounted node reads: its props, text and action inputs.
    pub(crate) fn sources_of(&self, node: &Value) -> Vec<String> {
        fn collect(value: &Value, out: &mut Vec<Value>) {
            if is_binding(value) {
                out.push(value.clone());
            } else if let Value::Array(items) = value {
                items.iter().for_each(|item| collect(item, out));
            } else if let Value::Object(map) = value {
                map.values().for_each(|item| collect(item, out));
            }
        }
        let mut refs = Vec::new();
        if str_of(node, "kind") == Some("text") {
            collect(node.get("value").unwrap_or(&Value::Null), &mut refs);
        } else {
            collect(node.get("props").unwrap_or(&Value::Null), &mut refs);
            for (_, list) in members(node.get("events")) {
                for id in list
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    if let Some(action) = self.action(id) {
                        collect(action, &mut refs);
                    }
                }
            }
        }
        let mut names: Vec<String> = Vec::new();
        for reference in refs
            .iter()
            .flat_map(binding_refs)
            .filter(|reference| reference.kind == RefKind::Source)
        {
            if !names.contains(&reference.name) && !is_control(self.sources().get(&reference.name))
            {
                names.push(reference.name);
            }
        }
        names
    }

    pub(crate) fn is_dialog_target(&self, node: &str) -> bool {
        self.dialog_targets.contains(node) || self.is_drawer(node)
    }

    pub(crate) fn dialog_open(&self, node: &str) -> bool {
        if self.is_drawer(node) {
            return self.drawer_open(node);
        }
        self.dialogs.contains(node)
    }

    /// A plain dialog's close (a drawer's goes through [`Controller::user_close`]).
    pub(crate) fn close_dialog(&mut self, io: &mut Io, node: &str) {
        if self.dialogs.remove(node) {
            self.changed(io);
        }
    }

    // ---- actions ----

    pub(crate) fn is_pending(&self, node: &str, event: &str) -> bool {
        self.running.contains(&(node.to_owned(), event.to_owned()))
    }

    pub(crate) fn action_failure(&self, node: &str) -> Option<&Value> {
        self.failures.get(node).map(|entry| &entry.failure)
    }

    pub(crate) fn dispatch(&mut self, io: &mut Io, env: &Env<'_>, node: &str, event: &str) {
        self.run_from(io, env, node, event, 0);
    }

    /// A block's own event (one the core raises, never a renderer): its wired list runs now, or,
    /// when `after` names a run that is still out, once that run and every run its end started
    /// have ended (kn-dev spec p8/16 R24).
    pub(crate) fn raise(
        &mut self,
        io: &mut Io,
        env: &Env<'_>,
        node: &str,
        event: &str,
        after: Option<u64>,
    ) {
        match after.filter(|run| self.runs.contains_key(run)) {
            Some(run) => self
                .after_runs
                .push((run, node.to_owned(), event.to_owned())),
            None => self.dispatch(io, env, node, event),
        }
    }

    /// The raised events that waited, once no run is out.
    fn run_raised(&mut self, io: &mut Io, env: &Env<'_>) {
        while self.runs.is_empty() && !self.raised.is_empty() {
            let (node, event) = self.raised.remove(0);
            self.dispatch(io, env, &node, &event);
        }
    }

    /// The user's Retry: the failed action once more, then the rest of the event.
    pub(crate) fn retry_action(&mut self, io: &mut Io, env: &Env<'_>, node: &str) {
        let Some(entry) = self.failures.get(node) else {
            return;
        };
        if entry.failure.get("retryable") != Some(&Value::Bool(true)) {
            return;
        }
        let (event, index) = (entry.event.clone(), entry.index);
        self.run_from(io, env, node, &event, index);
    }

    pub(crate) fn dismiss_failure(&mut self, io: &mut Io, node: &str) {
        if self.failures.remove(node).is_some() {
            self.changed(io);
        }
    }

    fn run_from(&mut self, io: &mut Io, env: &Env<'_>, node_id: &str, event: &str, start: usize) {
        let key = (node_id.to_owned(), event.to_owned());
        let Some(node) = self.nodes.get(node_id) else {
            return;
        };
        if !self.live || str_of(node, "kind") != Some("component") || self.running.contains(&key) {
            return;
        }
        let list: Vec<String> = node
            .get("events")
            .and_then(|events| events.get(event))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|id| id.as_str().map(str::to_owned))
            .collect();
        self.running.insert(key);
        self.failures.remove(node_id);
        self.changed(io);
        self.next_run += 1;
        let run = self.next_run;
        self.runs.insert(
            run,
            Run {
                node: node_id.to_owned(),
                event: event.to_owned(),
                list,
                index: start,
            },
        );
        self.step(io, env, run);
    }

    /// Runs the action at the run's index: a local one at once, an adapter's up to its request.
    fn step(&mut self, io: &mut Io, env: &Env<'_>, run: u64) {
        let Some(current) = self.runs.get(&run) else {
            return;
        };
        let Some(action_id) = current.list.get(current.index).cloned() else {
            self.finish(io, env, run, true);
            return;
        };
        let action = self.action(&action_id).cloned().unwrap_or(Value::Null);
        if let Some(outcome) = self.run_action(io, env, run, &action) {
            io.jobs.push_back(Job::Resume {
                controller: self.id,
                run,
                outcome,
            });
        }
    }

    /// The outcome of a step that awaited: the next action, or the end of the run.
    pub(crate) fn resume(&mut self, io: &mut Io, env: &Env<'_>, run: u64, outcome: StepOutcome) {
        let Some(current) = self.runs.get_mut(&run) else {
            return;
        };
        match outcome {
            StepOutcome::Done => {
                current.index += 1;
                if current.index < current.list.len() {
                    self.step(io, env, run);
                } else {
                    self.finish(io, env, run, true);
                }
            }
            StepOutcome::Stop => self.finish(io, env, run, false),
            StepOutcome::Failed(failure) => {
                let entry = FailureEntry {
                    failure,
                    event: current.event.clone(),
                    index: current.index,
                };
                let node = current.node.clone();
                self.failures.insert(node, entry);
                self.finish(io, env, run, false);
            }
        }
    }

    /// The run ended: `ok` when every action of it was done.
    fn finish(&mut self, io: &mut Io, env: &Env<'_>, run: u64, ok: bool) {
        if let Some(done) = self.runs.remove(&run) {
            self.running
                .remove(&(done.node.clone(), done.event.clone()));
            self.changed(io);
            // Spec p2/45 R34: a wizard's submit ends in `done`, or back at the first refused step.
            if self.node(&done.node).and_then(|node| str_of(node, "type"))
                == Some(crate::models::wizard::KEY)
            {
                crate::models::wizard::finished(self, io, env, &done.node, &done.event, ok);
            }
            let (ended, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.after_runs)
                .into_iter()
                .partition(|(waited, _, _)| *waited == run);
            self.after_runs = waiting;
            self.raised
                .extend(ended.into_iter().map(|(_, node, event)| (node, event)));
            self.run_raised(io, env);
        }
    }

    /// The caller's launchable flows (`GET /api/launchable-flows`, the first 200, `name` and
    /// `displayName` only), read once per session for the record actions that launch one (kn-dev
    /// spec p8/23 R15); a block waiting on it resumes when it answers.
    pub(crate) fn launchable_flows(&mut self, io: &mut Io, node: &str) -> Catalog {
        let query = vec![
            ("page[size]".to_owned(), "200".to_owned()),
            (
                "fields[launchable-flows]".to_owned(),
                "name,displayName".to_owned(),
            ),
        ];
        self.catalog(
            io,
            node,
            LAUNCHABLE_FLOWS,
            "/api/launchable-flows".to_owned(),
            query,
        )
    }

    /// The launchable flows when read: each row's `id`, `name` and `displayName`.
    pub(crate) fn launchable_flows_read(&self) -> Option<&[Value]> {
        match self.catalog_status(LAUNCHABLE_FLOWS) {
            Some(Catalog::Ready(rows)) => rows.as_array().map(Vec::as_slice),
            _ => None,
        }
    }

    /// Whether a write of a record action must not run: the builder's preview, or a read-only
    /// session (kn-dev spec p8/23 R19). Reports the effect `inert` when so.
    pub(crate) fn record_action_inert(&self, io: &mut Io) -> bool {
        if self.preview || self.read_only {
            self.inert(io, "invoke");
            return true;
        }
        false
    }

    /// A record action's confirmation (kn-dev spec p8/23 R18): `prepared` is the request the
    /// answer sends. False when another confirmation is open.
    pub(crate) fn record_action_confirm(
        &mut self,
        io: &mut Io,
        prompt: Value,
        prepared: Value,
    ) -> bool {
        let pending = PendingKind::Confirm {
            controller: self.id,
            run: 0,
            record: Some(prepared),
            input: Value::Null,
        };
        io.confirm(self.session, prompt, pending).is_some()
    }

    fn inputs_of(&self, values: Option<&Value>, env: &Env<'_>) -> Option<Map<String, Value>> {
        let mut resolved = Map::new();
        for (name, value) in members(values.filter(|values| values.is_object())) {
            match self.resolve(value, env) {
                Resolved::Value(value) => {
                    resolved.insert(name.clone(), value);
                }
                _ => return None,
            }
        }
        Some(resolved)
    }

    /// A host-run record action of a block (`kn.record-detail`'s `action {key}`, R25): the host
    /// opens its own dialog for the record; in a preview it is reported inert.
    pub(crate) fn record_action(&self, io: &mut Io, node: &str, key: &str, record: Value) {
        if self.preview || crate::read_only::action_inert(self.read_only, "recordAction") {
            self.inert(io, "invoke");
            return;
        }
        io.push(object([
            ("kind", Value::from("recordAction")),
            ("session", Value::from(format!("s{}", self.session))),
            ("node", Value::from(node)),
            ("key", Value::from(key)),
            ("record", record),
        ]));
    }

    pub(crate) fn inert(&self, io: &mut Io, action: &str) {
        io.push(object([
            ("kind", Value::from("inert")),
            ("session", Value::from(format!("s{}", self.session))),
            ("action", Value::from(action)),
        ]));
    }

    /// One action: `Some` when it is done at once, `None` when an adapter's request is out.
    fn run_action(
        &mut self,
        io: &mut Io,
        env: &Env<'_>,
        run: u64,
        action: &Value,
    ) -> Option<StepOutcome> {
        let failed =
            |code: &str, retryable: bool| Some(StepOutcome::Failed(failure(code, retryable)));
        match str_of(action, "kind") {
            Some("setState") => {
                let name = str_of(action, "name").unwrap_or_default();
                let committed = match self.resolve(action.get("value").unwrap_or(&Value::Null), env)
                {
                    Resolved::Value(value) => self.replace_state(name, value),
                    _ => false,
                };
                if committed {
                    Some(StepOutcome::Done)
                } else {
                    failed("VIEW_STATE_INVALID", false)
                }
            }
            Some("navigate") => {
                if self.preview {
                    self.inert(io, "navigate");
                    return Some(StepOutcome::Done);
                }
                match self.inputs_of(action.get("params"), env) {
                    Some(params)
                        if params.values().all(Value::is_string)
                            && io.navigate(
                                env.manifest,
                                str_of(action, "routeId").unwrap_or_default(),
                                params.clone(),
                                false,
                            ) =>
                    {
                        Some(StepOutcome::Done)
                    }
                    _ => failed("VIEW_ACTION_UNRESOLVED", false),
                }
            }
            Some("openDialog") => {
                self.dialogs
                    .insert(str_of(action, "nodeId").unwrap_or_default().to_owned());
                self.changed(io);
                Some(StepOutcome::Done)
            }
            Some("closeDialog") => {
                self.dialogs
                    .remove(str_of(action, "nodeId").unwrap_or_default());
                self.changed(io);
                Some(StepOutcome::Done)
            }
            Some("toast") => match self.resolve(action.get("message").unwrap_or(&Value::Null), env)
            {
                Resolved::Value(Value::String(text)) => {
                    io.push(object([
                        ("kind", Value::from("toast")),
                        (
                            "severity",
                            action.get("severity").cloned().unwrap_or(Value::Null),
                        ),
                        ("text", Value::String(text)),
                    ]));
                    Some(StepOutcome::Done)
                }
                _ => failed("VIEW_ACTION_UNRESOLVED", false),
            },
            Some("submitForm") => {
                if self.preview || crate::read_only::action_inert(self.read_only, "submitForm") {
                    self.inert(io, "submitForm");
                    return Some(StepOutcome::Done);
                }
                // The form block's own submit: `Done` once saved, `Stop` when a check or the save
                // refused (`submitForm`, spec p2/29).
                let node = str_of(action, "nodeId").unwrap_or_default().to_owned();
                let mounted = self
                    .node(&node)
                    .and_then(|definition| str_of(definition, "type"))
                    == Some(crate::models::record_form::KEY)
                    && self.block_props(&node).is_some();
                if !mounted {
                    return failed("VIEW_ACTION_UNRESOLVED", false);
                }
                crate::models::record_form::submit(self, io, env, &node, Some(run))
            }
            Some("invoke") => {
                if self.preview || crate::read_only::action_inert(self.read_only, "invoke") {
                    self.inert(io, "invoke");
                    return Some(StepOutcome::Done);
                }
                let adapter = str_of(action, "adapter").unwrap_or_default();
                let operation = str_of(action, "operation").unwrap_or_default();
                let adapters = env.manifest.get("adapters");
                let handled = match adapter {
                    "module" => {
                        let first = operation.split('.').next().unwrap_or_default();
                        adapters.and_then(|a| a.get("module")) == Some(&Value::Bool(true))
                            && !FIRST_PARTY.contains(&first)
                            && operation.contains('.')
                    }
                    "flow" => {
                        operation == "flow.launch"
                            && adapters
                                .and_then(|a| a.get("flow"))
                                .and_then(Value::as_array)
                                .is_some_and(|table| table.iter().any(|name| name == operation))
                    }
                    _ => false,
                };
                if !handled {
                    return failed("VIEW_ADAPTER_UNAVAILABLE", false);
                }
                let Some(input) = self.inputs_of(action.get("input"), env) else {
                    return failed("VIEW_ACTION_UNRESOLVED", false);
                };
                if adapter == "module" {
                    self.module_call(io, run, operation, input)
                } else {
                    self.flow_read(io, run, input)
                }
            }
            _ => failed("VIEW_ACTION_FAILED", true),
        }
    }

    /// `POST /api/module-action-calls` (kn-dev spec p6/06 C15): one click is one call.
    fn module_call(
        &mut self,
        io: &mut Io,
        run: u64,
        operation: &str,
        mut input: Map<String, Value>,
    ) -> Option<StepOutcome> {
        let collection = input.remove("collection");
        let id = input.remove("id");
        let named = |value: &Option<Value>| {
            value
                .as_ref()
                .and_then(Value::as_str)
                .is_some_and(|text| !text.is_empty())
        };
        if (collection.is_some() || id.is_some()) && !(named(&collection) && named(&id)) {
            return Some(StepOutcome::Failed(failure("VIEW_ACTION_FAILED", false)));
        }
        let mut data = object([
            ("type", Value::from("module-action-calls")),
            (
                "attributes",
                object([
                    ("action", Value::from(operation)),
                    ("parameters", Value::Object(input)),
                    ("idempotencyKey", Value::from(io.uuid())),
                ]),
            ),
        ]);
        if let (Some(Value::String(collection)), Some(id), Some(map)) =
            (collection, id, data.as_object_mut())
        {
            let record = object([("type", Value::String(collection)), ("id", id)]);
            map.insert(
                "relationships".to_owned(),
                object([("record", object([("data", record)]))]),
            );
        }
        let module = operation.split('.').next().unwrap_or_default().to_owned();
        let request = Request::post(
            "/api/module-action-calls",
            object([("data", data)]),
            REQUEST_TIMEOUT_MS,
        );
        let cont = HttpCont::Adapter {
            controller: self.id,
            run,
            step: AdapterStep::ModuleCall { module },
        };
        self.adapter_http(io, request, cont)
    }

    /// Sends an adapter's request; one the egress policy refuses fails the step.
    fn adapter_http(
        &mut self,
        io: &mut Io,
        request: Request,
        cont: HttpCont,
    ) -> Option<StepOutcome> {
        match io.http(self.session, request, cont) {
            Some(_) => None,
            None => Some(StepOutcome::Failed(failure("VIEW_ACTION_FAILED", false))),
        }
    }

    /// `flow.launch` (kn-dev spec p3/12 C13, p8/19 R16): read the flow by name from the caller's
    /// launchable flows, confirm, launch. An empty page (not launchable) fails before the dialog.
    fn flow_read(
        &mut self,
        io: &mut Io,
        run: u64,
        input: Map<String, Value>,
    ) -> Option<StepOutcome> {
        let fail = || Some(StepOutcome::Failed(failure("VIEW_ACTION_FAILED", true)));
        let Some(flow) = input
            .get("flow")
            .and_then(Value::as_str)
            .filter(|flow| !flow.is_empty())
            .map(str::to_owned)
        else {
            return fail();
        };
        let named = |name: &str| {
            input
                .get(name)
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
        };
        let (collection, id) = (input.get("collection"), input.get("id"));
        if (collection.is_some() || id.is_some())
            && !(named("collection").is_some() && named("id").is_some())
        {
            return fail();
        }
        let record = named("collection")
            .zip(named("id"))
            .map(|(collection, id)| {
                object([("type", Value::from(collection)), ("id", Value::from(id))])
            });
        let run_input = input
            .get("input")
            .cloned()
            .unwrap_or_else(|| Value::Object(Map::new()));
        if !run_input.is_object() {
            return fail();
        }
        let query = vec![
            ("filter[name][eq]".to_owned(), flow.clone()),
            (
                "fields[launchable-flows]".to_owned(),
                "displayName".to_owned(),
            ),
        ];
        let cont = HttpCont::Adapter {
            controller: self.id,
            run,
            step: AdapterStep::FlowRead {
                flow,
                record,
                input: run_input,
            },
        };
        self.adapter_http(
            io,
            Request::get("/api/launchable-flows", query, REQUEST_TIMEOUT_MS),
            cont,
        )
    }

    /// An adapter request's answer: the run's next step.
    pub(crate) fn adapter_answered(
        &mut self,
        io: &mut Io,
        run: u64,
        step: AdapterStep,
        reply: &Reply,
    ) {
        let outcome = match step {
            AdapterStep::ModuleCall { module } => Some(self.module_answered(io, &module, reply)),
            AdapterStep::FlowRead {
                flow,
                record,
                input,
            } => self.flow_found(io, run, flow, record, input, reply),
            // Kn-dev spec p8/19 R17: launched, the page's sources read again (as `module` output).
            AdapterStep::FlowRun => Some(if reply.ok_body().is_some() {
                self.reread(io);
                StepOutcome::Done
            } else {
                StepOutcome::Failed(failure("VIEW_ACTION_FAILED", true))
            }),
        };
        if let Some(outcome) = outcome {
            io.jobs.push_back(Job::Resume {
                controller: self.id,
                run,
                outcome,
            });
        }
    }

    fn module_answered(&mut self, io: &mut Io, module: &str, reply: &Reply) -> StepOutcome {
        let Some(body) = reply.ok_body() else {
            let code = if reply.error_status() == Some(404) {
                "VIEW_ADAPTER_UNAVAILABLE"
            } else {
                "VIEW_ACTION_FAILED"
            };
            return StepOutcome::Failed(failure(code, false));
        };
        let attributes = body.get("data").and_then(|data| data.get("attributes"));
        let outcome = attributes
            .and_then(|a| a.get("outcome"))
            .and_then(Value::as_str);
        if outcome == Some("output") {
            self.reread(io);
            return StepOutcome::Done;
        }
        let name = attributes
            .and_then(|a| a.get("error"))
            .and_then(|e| e.get("name"))
            .and_then(Value::as_str);
        match name.filter(|name| outcome == Some("error") && !name.is_empty()) {
            Some(name) => {
                let mut failed = failure("VIEW_ACTION_FAILED", false);
                if let Some(map) = failed.as_object_mut() {
                    map.insert(
                        "message".to_owned(),
                        object([
                            ("key", Value::from(format!("module.{module}.errors.{name}"))),
                            ("fallback", Value::from("blocks.view.moduleError")),
                            ("values", object([("name", Value::from(name))])),
                        ]),
                    );
                }
                StepOutcome::Failed(failed)
            }
            None => StepOutcome::Failed(failure("VIEW_ACTION_FAILED", false)),
        }
    }

    fn flow_found(
        &mut self,
        io: &mut Io,
        run: u64,
        flow: String,
        record: Option<Value>,
        input: Value,
        reply: &Reply,
    ) -> Option<StepOutcome> {
        let fail = || Some(StepOutcome::Failed(failure("VIEW_ACTION_FAILED", true)));
        let Some(found) = reply
            .ok_body()
            .and_then(|body| body.get("data"))
            .and_then(|data| data.get(0))
        else {
            return fail();
        };
        let flow_id = found.get("id").cloned().unwrap_or(Value::Null);
        let display = found
            .get("attributes")
            .and_then(|a| a.get("displayName"))
            .and_then(Value::as_str)
            .filter(|n| !n.is_empty());
        let prompt = object([
            ("testId", Value::from("flow-launch")),
            ("title", Value::from("core.flows.launch.title")),
            ("confirm", Value::from("core.flows.launch.run")),
            ("cancel", Value::from("core.flows.launch.cancel")),
            ("name", Value::from(display.unwrap_or(&flow))),
        ]);
        let record_and_flow =
            object([("flow", flow_id), ("record", record.unwrap_or(Value::Null))]);
        let pending = PendingKind::Confirm {
            controller: self.id,
            run,
            record: Some(record_and_flow),
            input,
        };
        match io.confirm(self.session, prompt, pending) {
            Some(_) => None,
            None => Some(StepOutcome::Stop),
        }
    }

    /// The user's answer to a flow launch's confirm.
    pub(crate) fn confirmed(
        &mut self,
        io: &mut Io,
        env: &Env<'_>,
        run: u64,
        yes: bool,
        record: Option<Value>,
        input: Value,
    ) {
        if run == 0
            && record
                .as_ref()
                .is_some_and(|record| record.get("$unsaved").is_some())
        {
            self.unsaved_answered(io, env, yes);
            return;
        }
        if run == 0 {
            crate::models::record_actions::confirmed(self, io, yes, record.unwrap_or(Value::Null));
            return;
        }
        if !yes {
            io.jobs.push_back(Job::Resume {
                controller: self.id,
                run,
                outcome: StepOutcome::Stop,
            });
            return;
        }
        let parts = record.unwrap_or(Value::Null);
        let mut relationships = object([(
            "flow",
            object([(
                "data",
                object([
                    ("type", Value::from("flows")),
                    ("id", parts.get("flow").cloned().unwrap_or(Value::Null)),
                ]),
            )]),
        )]);
        if let (Some(record), Some(map)) = (
            parts.get("record").filter(|r| !r.is_null()),
            relationships.as_object_mut(),
        ) {
            map.insert("record".to_owned(), object([("data", record.clone())]));
        }
        let body = object([(
            "data",
            object([
                ("type", Value::from("flow-runs")),
                ("attributes", object([("input", input)])),
                ("relationships", relationships),
            ]),
        )]);
        let cont = HttpCont::Adapter {
            controller: self.id,
            run,
            step: AdapterStep::FlowRun,
        };
        if io
            .http(
                self.session,
                Request::post("/api/flow-runs", body, REQUEST_TIMEOUT_MS),
                cont,
            )
            .is_none()
        {
            let outcome = StepOutcome::Failed(failure("VIEW_ACTION_FAILED", false));
            io.jobs.push_back(Job::Resume {
                controller: self.id,
                run,
                outcome,
            });
        }
    }
}

fn walk(start: &Value, segments: &[Value]) -> Resolved {
    let mut current = start;
    for segment in segments {
        match own_value(current, segment) {
            Some(next) => current = next,
            None => return Resolved::Missing,
        }
    }
    Resolved::Value(current.clone())
}

enum ReadOutcome {
    Ready { value: Value, next: Option<String> },
    Failed { denied: bool, value: Option<Value> },
}

fn module_failure(error: Value) -> Value {
    object([
        ("data", Value::Null),
        ("meta", Value::Null),
        ("error", error),
    ])
}

fn read_outcome(spec: &Value, reply: &Reply, locale: &dyn Locale) -> ReadOutcome {
    let denied = reply.error_status() == Some(403);
    if str_of(spec, "kind") == Some("module-route") {
        return match module_page(reply) {
            Ok((data, meta, next)) => ReadOutcome::Ready {
                value: object([
                    ("data", data.unwrap_or(Value::Null)),
                    ("meta", meta),
                    ("error", Value::Null),
                ]),
                next,
            },
            Err(Some(error)) => {
                let denied = error.get("status").and_then(Value::as_u64) == Some(403);
                ReadOutcome::Failed {
                    denied,
                    value: Some(module_failure(error)),
                }
            }
            Err(None) => ReadOutcome::Failed {
                denied: false,
                value: None,
            },
        };
    }
    let Some(body) = reply.ok_body() else {
        return ReadOutcome::Failed {
            denied,
            value: None,
        };
    };
    let mut value = Map::new();
    match str_of(spec, "kind") {
        // Spec p2/43 R12: each bucket labelled in the zone the request sent (a `DATE` bucket has
        // none and names its calendar date).
        Some("aggregate") => {
            if let Some(data) = body.get("data") {
                let mut data = data.clone();
                let zone = str_of(spec, "timeZone").unwrap_or("UTC");
                crate::normalize::bucket_labels(&mut data, zone, locale);
                value.insert("data".to_owned(), data);
            }
            value.insert(
                "meta".to_owned(),
                body.get("meta").cloned().unwrap_or(Value::Null),
            );
            ReadOutcome::Ready {
                value: Value::Object(value),
                next: None,
            }
        }
        // Kn-dev spec p8/09 R18: the `metric-results` document, each bucket labelled in the zone
        // the request sent.
        Some("metric") => {
            if let Some(data) = body.get("data") {
                let mut data = data.clone();
                let zone = str_of(spec, "timeZone").unwrap_or("UTC");
                crate::normalize::bucket_labels(&mut data, zone, locale);
                value.insert("data".to_owned(), data);
            }
            value.insert(
                "meta".to_owned(),
                body.get("meta").cloned().unwrap_or(Value::Null),
            );
            ReadOutcome::Ready {
                value: Value::Object(value),
                next: None,
            }
        }
        Some("record") => {
            if let Some(data) = body.get("data") {
                value.insert("data".to_owned(), data.clone());
            }
            ReadOutcome::Ready {
                value: Value::Object(value),
                next: None,
            }
        }
        _ => {
            let size = spec.get("pageSize").and_then(Value::as_f64).unwrap_or(0.0);
            match body.get("data") {
                Some(Value::Array(rows)) if rows.len() as f64 <= size => {
                    value.insert("data".to_owned(), Value::Array(rows.clone()));
                    if let Some(meta) = body.get("meta") {
                        value.insert("meta".to_owned(), meta.clone());
                    }
                    ReadOutcome::Ready {
                        value: Value::Object(value),
                        next: next_link(body),
                    }
                }
                _ => ReadOutcome::Failed {
                    denied: false,
                    value: None,
                },
            }
        }
    }
}

/// A module route's answer: `(data, meta, next)`, or its `{status, code}` (`None` when there
/// was no answer at all).
fn module_page(reply: &Reply) -> Result<(Option<Value>, Value, Option<String>), Option<Value>> {
    let Reply::Answer {
        status,
        headers,
        body,
    } = reply
    else {
        return Err(None);
    };
    let document = body.clone().unwrap_or(Value::Null);
    if !(200..=299).contains(status) {
        return Err(Some(object([
            ("status", Value::from(*status)),
            ("code", first_code(&document)),
        ])));
    }
    let media = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .and_then(|(_, value)| value.as_str())
        .and_then(|value| value.split(';').next())
        .map(|media| media.trim().to_ascii_lowercase());
    match document.as_object() {
        Some(map) if media.as_deref() == Some(JSON_API) && map.contains_key("data") => Ok((
            map.get("data").cloned(),
            map.get("meta").cloned().unwrap_or(Value::Null),
            next_link(&document),
        )),
        _ => Err(Some(object([
            ("status", Value::from(*status)),
            ("code", Value::Null),
        ]))),
    }
}

fn first_code(document: &Value) -> Value {
    let code = document
        .get("errors")
        .and_then(|errors| errors.get(0))
        .and_then(|first| first.get("code"))
        .and_then(Value::as_str);
    let valid = code.is_some_and(|code| {
        let mut chars = code.chars();
        code.len() <= 100
            && chars.next().is_some_and(|c| c.is_ascii_uppercase())
            && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    });
    code.filter(|_| valid).map_or(Value::Null, Value::from)
}

/// The read of a document's next page (`links.next`), workspace-relative.
pub(crate) fn next_page_request(
    document: &Value,
    slug: &str,
    timeout_ms: u64,
) -> Option<crate::egress::Request> {
    let (path, query) = split_link(&next_link(document)?);
    Some(crate::egress::Request::get(
        unslug(&path, slug),
        query,
        timeout_ms,
    ))
}

/// A document's `links.next`: a string link, or a link object's `href`.
fn next_link(document: &Value) -> Option<String> {
    let next = document
        .get("links")
        .filter(|links| links.is_object())?
        .get("next")?;
    match next {
        Value::String(link) if !link.is_empty() => Some(link.clone()),
        Value::Object(_) => str_of(next, "href")
            .filter(|href| !href.is_empty())
            .map(str::to_owned),
        _ => None,
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => out.push(b' '),
            b'%' if index + 2 < bytes.len() => {
                match u8::from_str_radix(text.get(index + 1..index + 3).unwrap_or(""), 16) {
                    Ok(byte) => {
                        out.push(byte);
                        index += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            byte => out.push(byte),
        }
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A link's path and query: a path-absolute link, or an absolute one.
fn split_link(link: &str) -> (String, Vec<(String, String)>) {
    let without_fragment = link.split('#').next().unwrap_or_default();
    let rest = match without_fragment.find("://") {
        Some(at) => {
            let after = &without_fragment[at + 3..];
            after.find(['/', '?']).map_or("/", |start| &after[start..])
        }
        None => without_fragment,
    };
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let path = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    let pairs = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(name), percent_decode(value))
        })
        .collect();
    (path, pairs)
}

fn unslug(path: &str, slug: &str) -> String {
    let prefix = format!("/{slug}/");
    if path.starts_with(&prefix) {
        path[slug.len() + 1..].to_owned()
    } else {
        path.to_owned()
    }
}

pub(crate) fn encode_component(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        let keep = byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte);
        if keep {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `/{slug}/modules/<module>` and the route's path, each `*` segment the next param, encoded.
fn route_path(slug: &str, route: &Value, params: &[String]) -> String {
    let path = str_of(route, "path").unwrap_or("/");
    let below = if path == "/" { "" } else { path };
    let mut next = params.iter();
    let filled: Vec<String> = below
        .split('/')
        .map(|segment| {
            if segment == "*" {
                encode_component(next.next().map_or("", String::as_str))
            } else {
                segment.to_owned()
            }
        })
        .collect();
    format!(
        "/{slug}/modules/{}{}",
        str_of(route, "module").unwrap_or_default(),
        filled.join("/")
    )
}

/// A `module-route` input as sent (kn-dev spec p4/16 G1).
fn route_value(pointer: &str, value: &Value) -> Option<String> {
    if pointer.starts_with("/params/") {
        return value
            .as_str()
            .filter(|text| !text.is_empty() && !text.contains('/'))
            .map(str::to_owned);
    }
    match value {
        Value::Number(number) => Some(js_number(number)),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        _ => None,
    }
}

fn module_route_spec(source: &Value, inputs: &BTreeMap<String, Value>) -> Value {
    let params: Vec<Value> = source
        .get("params")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, _)| Value::String(text_of(inputs.get(&format!("/params/{index}")))))
        .collect();
    let mut query: Vec<Value> = members(source.get("query"))
        .filter(|(name, _)| inputs.contains_key(&format!("/query/{name}")))
        .map(|(name, _)| {
            Value::Array(vec![
                Value::from(name.as_str()),
                Value::String(text_of(inputs.get(&format!("/query/{name}")))),
            ])
        })
        .collect();
    if let Some(size) = source.get("pageSize").filter(|size| size.is_number()) {
        query.push(Value::Array(vec![
            Value::from("page[size]"),
            Value::String(text_of(Some(size))),
        ]));
    }
    object([
        ("kind", Value::from("module-route")),
        (
            "module",
            source.get("module").cloned().unwrap_or(Value::Null),
        ),
        ("route", source.get("route").cloned().unwrap_or(Value::Null)),
        ("params", Value::Array(params)),
        ("query", Value::Array(query)),
        (
            "pageSize",
            source.get("pageSize").cloned().unwrap_or(Value::Null),
        ),
    ])
}

fn filter_spec(source: &Value, inputs: &BTreeMap<String, Value>) -> Value {
    let mut filter = Map::new();
    for (field, operations) in members(source.get("filter").filter(|filter| filter.is_object())) {
        let ops: Map<String, Value> = members(Some(operations))
            .map(|(operator, _)| {
                (
                    operator.clone(),
                    inputs
                        .get(&format!("/filter/{field}/{operator}"))
                        .cloned()
                        .unwrap_or(Value::Null),
                )
            })
            .collect();
        filter.insert(field.clone(), Value::Object(ops));
    }
    Value::Object(filter)
}

fn aggregate_spec(source: &Value, inputs: &BTreeMap<String, Value>, time_zone: &str) -> Value {
    let bucket = source
        .get("timeBucket")
        .map(|_| Value::String(text_of(inputs.get("/timeBucket"))));
    let mut measures = Map::new();
    for measure in crate::check::MEASURES {
        if let Some(named) = source.get(measure) {
            measures.insert(measure.to_owned(), named.clone());
        }
    }
    object([
        ("kind", Value::from("aggregate")),
        (
            "collection",
            source.get("collection").cloned().unwrap_or(Value::Null),
        ),
        (
            "groupBy",
            source
                .get("groupBy")
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new())),
        ),
        ("timeBucket", bucket.clone().unwrap_or(Value::Null)),
        ("measures", Value::Object(measures)),
        ("filter", filter_spec(source, inputs)),
        (
            "timeZone",
            Value::from(if bucket.is_none() { "" } else { time_zone }),
        ),
    ])
}

/// A `metric` read (kn-dev spec p8/09 R9, R18): the literal members, the resolved range and
/// bucket, and the runtime's zone. A preset that resolved wins over `rangeFrom` and `rangeTo`, so
/// one date range input's three states can all be bound.
fn metric_spec(source: &Value, inputs: &BTreeMap<String, Value>, time_zone: &str) -> Value {
    let input = |member: &str| {
        inputs
            .get(&format!("/{member}"))
            .map_or(Value::Null, |value| Value::String(text_of(Some(value))))
    };
    let preset = input("rangePreset");
    let (from, to) = if preset.is_null() {
        (input("rangeFrom"), input("rangeTo"))
    } else {
        (Value::Null, Value::Null)
    };
    object([
        ("kind", Value::from("metric")),
        (
            "metric",
            source.get("metric").cloned().unwrap_or(Value::Null),
        ),
        ("rangePreset", preset),
        ("rangeFrom", from),
        ("rangeTo", to),
        ("timeBucket", input("timeBucket")),
        (
            "groupBy",
            source
                .get("groupBy")
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new())),
        ),
        ("filter", filter_spec(source, inputs)),
        (
            "compareTo",
            source.get("compareTo").cloned().unwrap_or(Value::Null),
        ),
        ("timeZone", Value::from(time_zone)),
    ])
}

/// The query of `GET /api/metric-definitions/<metric>/results`, sorted by name.
fn metric_pairs(spec: &Value) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for member in [
        "rangePreset",
        "rangeFrom",
        "rangeTo",
        "timeBucket",
        "compareTo",
        "timeZone",
    ] {
        if let Some(value) = spec.get(member).filter(|value| !value.is_null()) {
            pairs.push((member.to_owned(), text_of(Some(value))));
        }
    }
    if spec
        .get("groupBy")
        .and_then(Value::as_array)
        .is_some_and(|group| !group.is_empty())
    {
        pairs.push(("groupBy".to_owned(), joined(spec.get("groupBy"))));
    }
    for (field, operations) in members(spec.get("filter")) {
        for (operator, value) in members(Some(operations)) {
            pairs.push(filter_param(field, operator, value));
        }
    }
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    pairs
}

fn joined(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|item| text_of(Some(item)))
        .collect::<Vec<_>>()
        .join(",")
}

/// `filter[<field>][<op>]=<value>` as `filterParam` writes it (no checks).
fn filter_param(field: &str, operator: &str, value: &Value) -> (String, String) {
    let text = match value {
        Value::Array(_) if operator == "in" => joined(Some(value)),
        Value::Array(_) => value.to_string(),
        other => text_of(Some(other)),
    };
    (format!("filter[{field}][{operator}]"), text)
}

/// The query of `GET /api/<collection>/_aggregate`, sorted by name.
fn aggregate_pairs(spec: &Value) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    if spec
        .get("groupBy")
        .and_then(Value::as_array)
        .is_some_and(|group| !group.is_empty())
    {
        pairs.push(("groupBy".to_owned(), joined(spec.get("groupBy"))));
    }
    for measure in crate::check::MEASURES {
        let fields = spec
            .get("measures")
            .and_then(|measures| measures.get(measure));
        if fields
            .and_then(Value::as_array)
            .is_some_and(|fields| !fields.is_empty())
        {
            pairs.push((measure.to_owned(), joined(fields)));
        }
    }
    if let Some(bucket) = spec.get("timeBucket").filter(|bucket| !bucket.is_null()) {
        pairs.push(("timeBucket".to_owned(), text_of(Some(bucket))));
        pairs.push(("timeZone".to_owned(), text_of(spec.get("timeZone"))));
    }
    for (field, operations) in members(spec.get("filter")) {
        for (operator, value) in members(Some(operations)) {
            pairs.push(filter_param(field, operator, value));
        }
    }
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    pairs
}

fn collection_ok(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn field_ok(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn fields_pair(collection: &str, select: Option<&Value>) -> Option<Option<(String, String)>> {
    let names: Vec<&str> = select
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if names.is_empty() {
        return Some(None);
    }
    names
        .iter()
        .all(|name| field_ok(name))
        .then(|| Some((format!("fields[{collection}]"), names.join(","))))
}

/// A record read (`records(...).get`): `None` when the client would refuse it.
fn record_request(spec: &Value, timeout: u64) -> Option<Request> {
    let collection = str_of(spec, "collection").filter(|name| collection_ok(name))?;
    let id = str_of(spec, "id").unwrap_or_default();
    let query = fields_pair(collection, spec.get("select"))?
        .into_iter()
        .collect();
    Some(Request::get(
        format!("/api/{collection}/{}", encode_component(id)),
        query,
        timeout,
    ))
}

/// A page of a query source (`records(...).list`): `None` when the client would refuse it.
fn list_request(spec: &Value, timeout: u64) -> Option<Request> {
    let collection = str_of(spec, "collection").filter(|name| collection_ok(name))?;
    let mut query = Vec::new();
    for (field, operations) in members(spec.get("filter")) {
        if !field_ok(field) {
            return None;
        }
        for (operator, value) in members(Some(operations)) {
            if !FILTER_OPERATORS.contains(&operator.as_str()) {
                return None;
            }
            let name = format!("filter[{field}][{operator}]");
            let array_op = operator == "containsAny" || operator == "containsAll";
            let scalar = |item: &Value| item.is_string() || item.is_number() || item.is_boolean();
            if operator == "in" && value.is_string() {
                // Kn-dev spec p8/18 R3: the comma-separated string is the wire form.
                query.push((name, text_of(Some(value))));
            } else if operator == "in" {
                let items = value.as_array().filter(|items| !items.is_empty())?;
                if !items.iter().all(scalar) {
                    return None;
                }
                let texts: Vec<String> = items.iter().map(|item| text_of(Some(item))).collect();
                if texts.iter().any(|text| text.contains(',')) {
                    return None;
                }
                query.push((name, texts.join(",")));
            } else if array_op || ((operator == "eq" || operator == "neq") && value.is_array()) {
                let items = value.as_array()?;
                if !items.iter().all(scalar) {
                    return None;
                }
                query.push((name, value.to_string()));
            } else if value.is_string() || value.is_number() || value.is_boolean() {
                query.push((name, text_of(Some(value))));
            } else {
                return None;
            }
        }
    }
    if let Some(sort) = spec.get("sort").filter(|sort| !sort.is_null()) {
        let keys: Vec<&str> = sort.as_array()?.iter().filter_map(Value::as_str).collect();
        if keys.is_empty() {
            return None;
        }
        let mut seen = BTreeSet::new();
        for key in &keys {
            let name = key.strip_prefix('-').unwrap_or(key);
            let valid = match name.split_once('.') {
                Some((first, second)) => field_ok(first) && field_ok(second),
                None => field_ok(name),
            };
            if !valid || !seen.insert(name) {
                return None;
            }
        }
        query.push(("sort".to_owned(), keys.join(",")));
    }
    let size = spec.get("pageSize").filter(|size| is_safe_integer(size))?;
    query.push(("page[number]".to_owned(), "1".to_owned()));
    query.push(("page[size]".to_owned(), text_of(Some(size))));
    if let Some(pair) = fields_pair(collection, spec.get("select"))? {
        query.push(pair);
    }
    if spec.get("plain") != Some(&Value::Bool(true))
        && let Some(include) = included(spec)
    {
        query.push(("include".to_owned(), include.join(",")));
    }
    Some(Request::get(format!("/api/{collection}"), query, timeout))
}

/// Kn-dev spec p8/15 R29: a query source's `include`, leaving out each field the caller may not
/// read, so field security never fails the read; null when none is left.
fn include_spec(source: &Value, env: &Env<'_>) -> Value {
    let collection = str_of(source, "collection").unwrap_or_default();
    let names: Vec<Value> = source
        .get("include")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|name| field_ok(name))
        .filter(|name| crate::fields::field_visibility(env, collection, name) != "HIDDEN")
        .map(Value::from)
        .collect();
    if names.is_empty() {
        Value::Null
    } else {
        Value::Array(names)
    }
}

/// The fields a query read includes (with `plain`, none).
fn included(spec: &Value) -> Option<Vec<String>> {
    if str_of(spec, "kind") != Some("query") || spec.get("plain") == Some(&Value::Bool(true)) {
        return None;
    }
    let names: Vec<String> = spec
        .get("include")
        .and_then(Value::as_array)?
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    (!names.is_empty()).then_some(names)
}

/// The record blocks' rule for a refused `include` (R29): a `400` or `403` whose error names the
/// parameter `include`, or a `413`.
fn include_refused(reply: &Reply) -> bool {
    match reply {
        Reply::Answer { status: 413, .. } => true,
        Reply::Answer {
            status: 400 | 403,
            body: Some(body),
            ..
        } => body["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|error| error["source"]["parameter"] == "include"),
        _ => false,
    }
}

fn pairs_of(query: Option<&Value>) -> Vec<(String, String)> {
    query
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|pair| {
            Some((
                pair.get(0)?.as_str()?.to_owned(),
                pair.get(1)?.as_str()?.to_owned(),
            ))
        })
        .collect()
}

pub(crate) mod drafts;
mod drawer;
mod labels;
pub(crate) mod split;
pub(crate) use drawer::{PANEL, PANEL_FORM, Panel, PanelSpec};
#[cfg(test)]
mod tests;

#[cfg(test)]
mod source_operand_tests {
    use serde_json::Value;

    use super::{aggregate_pairs, list_request, metric_pairs};

    /// kn-protocol `ui/conformance/query/source-in-array.json` (kn-dev spec p8/18 R1–R4). The
    /// pairs are compared sorted: a source's `filter` members come in the map's order, which is
    /// the written order where the workspace unifies serde_json's `preserve_order` and the sorted
    /// order where it does not.
    #[test]
    fn source_list_operands() {
        let text =
            include_str!("../../../../kn-protocol/ui/conformance/query/source-in-array.json");
        let file: Value = serde_json::from_str(text).expect("source-in-array.json parses");
        for case in file["cases"].as_array().expect("cases") {
            let source = &case["source"];
            let pairs = match source["kind"].as_str() {
                Some("aggregate") => Some(aggregate_pairs(source)),
                Some("metric") => Some(metric_pairs(source)),
                _ => list_request(source, 1000).map(|request| request.query),
            };
            let expected: Option<Vec<(String, String)>> = case["expect"].as_array().map(|pairs| {
                pairs
                    .iter()
                    .map(|pair| {
                        (
                            pair[0].as_str().unwrap_or_default().to_owned(),
                            pair[1].as_str().unwrap_or_default().to_owned(),
                        )
                    })
                    .collect()
            });
            let sorted = |pairs: Option<Vec<(String, String)>>| {
                pairs.map(|mut pairs| {
                    pairs.sort();
                    pairs
                })
            };
            assert_eq!(sorted(pairs), sorted(expected), "{}", case["name"]);
        }
    }
}
