//! `kn.tree` (kn-dev spec p2/42 R1–R8, R16–R21, p2/46 R25, R51): a tree a `ui-hierarchies` row
//! defines, read a level at a time. The port of `Tree.tsx`, `tree/levels.ts`, `tree/load.ts` and
//! `tree/useTreeData.ts`: the core reads the hierarchy, each child list's page per level read and
//! its child counts through `_aggregate`, keeps what is expanded, focused, selected and checked,
//! and projects the window of visible rows the renderer draws (`rowWindow` is the core's). Key
//! presses arrive as `key {key}` and the core's `keyEffect` decides (R51). Every read is the
//! caller's: a level it may not read (`403`) is empty, and only the fields it may see are asked
//! for (R6, R7).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use core_views::relative::{FieldKind, Token};

use crate::controller::{Catalog, Controller, Env};
use crate::egress::Request;
use crate::fields::field_named;
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{js_number, object, str_of};
use crate::models::tree::{
    ChildList, KeyEffect, ROOT, RowKind, TreeData, TreeNode, TreeRow, key_effect, node_key,
    row_window, type_ahead,
};
use crate::relative;

const ROW_HEIGHT: f64 = 32.0;
const OVERSCAN: usize = 10;
const TYPE_AHEAD_MS: i64 = 500;
const DEFAULT_HEIGHT: f64 = 480.0;
const DEFAULT_PAGE: u64 = 50;
/// The walk up from search hits stops after this many level steps.
const MAX_SEARCH_STEPS: usize = 64;
/// R25: the user's own setting, read and written through `/api/me/setting-values`.
const TREE_STATE: &str = "ui.tree.state";
const SETTING_VALUES: &str = "/api/me/setting-values";
const PERSIST_DELAY_MS: u64 = 800;
const PERSIST_STEP: &str = "persist";
/// The setting's `maxProperties` and each tree's `expanded` `maxItems`.
const MAX_TREES: usize = 200;
const MAX_EXPANDED: usize = 500;

/// A pending search shows a loading root.
static EMPTY: std::sync::LazyLock<(TreeData, BTreeSet<String>)> = std::sync::LazyLock::new(|| {
    let mut data = TreeData::default();
    data.children.insert(
        ROOT.to_owned(),
        ChildList {
            loading: true,
            ..ChildList::default()
        },
    );
    (data, BTreeSet::new())
});

/// One level of `ui-hierarchy-levels.v1`.
#[derive(Debug, Clone)]
pub(crate) struct Level {
    pub(crate) key: String,
    pub(crate) collection: String,
    pub(crate) parent: Option<(String, String)>,
    pub(crate) recursive: Option<String>,
    pub(crate) label: String,
    pub(crate) sort: Option<String>,
    pub(crate) filter: Vec<(String, String, Value)>,
    /// The kind of each filter field a `{"$today": …}` stands on, from the collection's
    /// definition (kn-dev spec p8/18 R13): DATE binds a date, DATETIME the day's first instant.
    pub(crate) kinds: BTreeMap<String, FieldKind>,
    pub(crate) badge: Option<String>,
    pub(crate) status: Option<String>,
    pub(crate) search_fields: Vec<String>,
}

impl Level {
    fn from_json(value: &Value) -> Option<Self> {
        let text = |name: &str| str_of(value, name).map(str::to_owned);
        Some(Self {
            key: text("key")?,
            collection: text("collection")?,
            parent: value.get("parent").and_then(|parent| {
                Some((
                    str_of(parent, "level")?.to_owned(),
                    str_of(parent, "field")?.to_owned(),
                ))
            }),
            recursive: text("recursive"),
            label: text("label")?,
            sort: text("sort"),
            filter: value
                .get("filter")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|filter| {
                    Some((
                        str_of(filter, "field")?.to_owned(),
                        str_of(filter, "op")?.to_owned(),
                        filter.get("value").cloned().unwrap_or(Value::Null),
                    ))
                })
                .collect(),
            kinds: BTreeMap::new(),
            badge: text("badge"),
            status: text("status"),
            search_fields: value
                .get("searchFields")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|field| field.as_str().map(str::to_owned))
                .collect(),
        })
    }
}

/// The level a node key names (`<level>/<id>`), or `None` for the root.
pub(crate) fn level_of_key(key: &str) -> Option<&str> {
    key.find('/')
        .filter(|slash| *slash > 0)
        .map(|slash| &key[..slash])
}

pub(crate) fn id_of_key(key: &str) -> &str {
    key.find('/').map_or(key, |slash| &key[slash + 1..])
}

/// One read a child list makes: the level, the tie to its parent, and whether the level's
/// recursive lookup must be empty (its roots).
#[derive(Debug, Clone)]
pub(crate) struct LevelRead {
    pub(crate) level: usize,
    pub(crate) tie: Option<(String, String)>,
    pub(crate) roots_of: Option<String>,
}

/// The reads of the list under `parent` (`listReads`): the first level's (its roots when it
/// recurses), the parent's own level when it recurses, and each later level tied to it.
pub(crate) fn list_reads(levels: &[Level], parent: &str) -> Vec<LevelRead> {
    if parent == ROOT {
        return levels
            .first()
            .map(|first| LevelRead {
                level: 0,
                tie: None,
                roots_of: first.recursive.clone(),
            })
            .into_iter()
            .collect();
    }
    let parent_level = level_of_key(parent);
    let id = id_of_key(parent);
    let mut reads = Vec::new();
    for (index, level) in levels.iter().enumerate() {
        if Some(level.key.as_str()) == parent_level
            && let Some(recursive) = &level.recursive
        {
            reads.push(LevelRead {
                level: index,
                tie: Some((recursive.clone(), id.to_owned())),
                roots_of: None,
            });
        }
        if let Some((of, field)) = &level.parent
            && Some(of.as_str()) == parent_level
        {
            reads.push(LevelRead {
                level: index,
                tie: Some((field.clone(), id.to_owned())),
                roots_of: level.recursive.clone(),
            });
        }
    }
    reads
}

/// A level holds no children: it does not recurse and no later level names it.
pub(crate) fn is_leaf_level(levels: &[Level], key: &str) -> bool {
    levels
        .iter()
        .find(|level| level.key == key)
        .is_none_or(|level| level.recursive.is_none())
        && !levels
            .iter()
            .any(|level| level.parent.as_ref().is_some_and(|(of, _)| of == key))
}

/// The caller's visibility of a field (`principal-permissions.fieldPermissions`), `VISIBLE` by
/// default.
pub(crate) fn field_visibility<'a>(env: &'a Env<'_>, collection: &str, field: &str) -> &'a str {
    env.manifest
        .get("principal")
        .and_then(|principal| principal.get("permissions"))
        .and_then(|permissions| permissions.get("fieldPermissions"))
        .and_then(|fields| fields.get(collection))
        .and_then(|fields| fields.get(field))
        .and_then(Value::as_str)
        .unwrap_or("VISIBLE")
}

/// The fields one level asks for: the label and what the tree needs, never a hidden one (R7).
pub(crate) fn level_fields(level: &Level, env: &Env<'_>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in [
        Some(&level.label),
        level.badge.as_ref(),
        level.status.as_ref(),
        level.parent.as_ref().map(|(_, field)| field),
        level.recursive.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        if field_visibility(env, &level.collection, name) != "HIDDEN" && !out.contains(name) {
            out.push(name.clone());
        }
    }
    out
}

/// A level's fixed filter value as the read sends it. A relative token (kn-dev spec p8/18 R13,
/// R15) binds through `relative::bind`; `None` when it needs a user and nobody is signed in, or
/// cannot be bound: the level reads nothing (spec p3/12's rule). A string, `"$today"` included,
/// is a literal.
fn bound_value(level: &Level, field: &str, value: &Value, env: &Env<'_>) -> Option<String> {
    if relative::is_tagged(value) {
        let kind = level.kinds.get(field).copied().unwrap_or_else(|| {
            match core_views::relative::parse(value) {
                Ok(Token::User) => FieldKind::UserLookup,
                // Kn-dev spec p9/13 R5: the hierarchy's save check put it on `id` of `org-nodes`
                // or a lookup to `org-nodes`.
                Ok(Token::OrgNode) if field == "id" => FieldKind::id_of(&level.collection),
                Ok(Token::OrgNode) => FieldKind::OrgNodeLookup,
                Ok(Token::Now(_)) => FieldKind::DateTime,
                _ => FieldKind::Other,
            }
        });
        let who = relative::Who::of(env.manifest);
        return match relative::bind(value, kind, env.now, env.time_zone, who) {
            relative::Bound::Value(text) => Some(text),
            relative::Bound::Nothing | relative::Bound::Invalid => None,
        };
    }
    match value {
        Value::Null => Some("true".to_owned()),
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(js_number(number)),
        Value::Bool(flag) => Some(flag.to_string()),
        other => Some(other.to_string()),
    }
}

/// The collections whose definitions the levels' `$today` filters need.
fn kind_collections(levels: &[Level]) -> BTreeSet<String> {
    levels
        .iter()
        .filter(|level| {
            level.filter.iter().any(|(_, _, value)| {
                matches!(core_views::relative::parse(value), Ok(Token::Today(_)))
            })
        })
        .map(|level| level.collection.clone())
        .collect()
}

/// Each `$today` filter field's kind, from the definitions read; `false` while one is read. A
/// definition that cannot be read leaves the field's kind unknown, so its level reads nothing.
fn fill_kinds(controller: &mut Controller, io: &mut Io, node: &str, levels: &mut [Level]) -> bool {
    let wanted = kind_collections(levels);
    controller.collection_schemas(io, wanted.iter().map(String::as_str));
    let mut ready = true;
    for level in levels.iter_mut() {
        if !wanted.contains(&level.collection) {
            continue;
        }
        match controller.collection_schema(io, node, &level.collection) {
            Catalog::Pending => ready = false,
            Catalog::Error(_) => {}
            Catalog::Ready(schema) => {
                for (field, _, value) in &level.filter {
                    if matches!(core_views::relative::parse(value), Ok(Token::Today(_))) {
                        let kind =
                            field_named(&schema, field).map_or(FieldKind::Other, relative::kind_of);
                        level.kinds.insert(field.clone(), kind);
                    }
                }
            }
        }
    }
    ready
}

/// A tree waiting on definitions for its `$today` filters comes back here.
pub(crate) fn resume(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    let Some(mut state) = controller.take_tree(node) else {
        return;
    };
    let props = controller.block_props(node).cloned().unwrap_or_default();
    if let Some((mut levels, label)) = state.awaiting_kinds.take() {
        if fill_kinds(controller, io, node, &mut levels) {
            ready(controller, io, env, node, &props, &mut state, levels, label);
        } else {
            state.awaiting_kinds = Some((levels, label));
        }
    }
    controller.put_tree(io, node, state);
}

/// The hierarchy's levels known: what moves, the collections held, then the roots.
#[allow(clippy::too_many_arguments)]
fn ready(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    state: &mut TreeState,
    levels: Vec<Level>,
    label: String,
) {
    state.movable = levels
        .iter()
        .filter(|level| movable(env, props, state, level))
        .map(|level| level.key.clone())
        .collect();
    // R23: the tree follows its levels' collections live.
    let held = levels
        .iter()
        .map(|level| level.collection.clone())
        .collect();
    controller.hold_collections(io, node, held);
    state.hierarchy = Hierarchy::Ready { levels, label };
    load(controller, io, env, node, props, state, ROOT, Mode::First);
}

type Pairs = Vec<(String, String)>;

fn base_query(level: &Level, env: &Env<'_>) -> Option<Pairs> {
    let mut pairs = vec![(
        format!("fields[{}]", level.collection),
        level_fields(level, env).join(","),
    )];
    for (field, op, value) in &level.filter {
        pairs.push((
            format!("filter[{field}][{op}]"),
            bound_value(level, field, value, env)?,
        ));
    }
    Some(pairs)
}

fn read_query(
    read: &LevelRead,
    levels: &[Level],
    env: &Env<'_>,
    page: u64,
    size: u64,
) -> Option<Pairs> {
    let level = &levels[read.level];
    let mut pairs = base_query(level, env)?;
    if let Some((field, value)) = &read.tie {
        pairs.push((format!("filter[{field}][eq]"), value.clone()));
    }
    if let Some(roots) = &read.roots_of
        && read.tie.as_ref().is_none_or(|(field, _)| field != roots)
    {
        pairs.push((format!("filter[{roots}][isnull]"), "true".to_owned()));
    }
    pairs.push((
        "sort".to_owned(),
        level.sort.clone().unwrap_or_else(|| level.label.clone()),
    ));
    pairs.push(("page[number]".to_owned(), page.to_string()));
    pairs.push(("page[size]".to_owned(), size.to_string()));
    Some(pairs)
}

/// A record's field (`fieldValue`): an attribute, else a to-one relationship's id.
fn field_value<'a>(record: &'a Value, name: &str) -> Option<&'a Value> {
    if let Some(value) = record.get("attributes").and_then(|a| a.get(name)) {
        return Some(value);
    }
    record
        .get("relationships")
        .and_then(|r| r.get(name))
        .and_then(|r| r.get("data"))
        .and_then(|data| {
            if data.is_null() {
                Some(data)
            } else {
                data.get("id")
            }
        })
}

fn field_text(record: &Value, name: Option<&String>) -> Option<String> {
    match field_value(record, name?)? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(js_number(number)),
        _ => None,
    }
}

/// A record as a node of `level`.
pub(crate) fn node_of(levels: &[Level], level: &Level, record: &Value) -> Option<TreeNode> {
    let id = str_of(record, "id")?;
    Some(TreeNode {
        key: node_key(&level.key, id),
        level: level.key.clone(),
        id: id.to_owned(),
        label: field_text(record, Some(&level.label)).unwrap_or_else(|| id.to_owned()),
        badge: field_text(record, level.badge.as_ref()),
        status: field_text(record, level.status.as_ref()),
        leaf: is_leaf_level(levels, &level.key),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    First,
    Next,
    Reload,
}

/// One answered read of a list: its nodes, whether it pages further, its total.
#[derive(Debug, Clone)]
struct Part {
    nodes: Vec<TreeNode>,
    more: bool,
    total: u64,
}

/// One level's child counts being read: the counts found, whether every read was given, and the
/// reads still out.
#[derive(Debug, Clone, Default)]
struct CountGroup {
    ids: Vec<String>,
    found: BTreeMap<String, u64>,
    known: bool,
    remaining: usize,
}

#[derive(Debug, Clone)]
struct Load {
    mode: Mode,
    wanted: Vec<u64>,
    parts: Vec<Option<Part>>,
    page: Option<(Vec<TreeNode>, bool, u64, Vec<bool>)>,
    groups: BTreeMap<String, CountGroup>,
}

#[derive(Debug, Clone)]
enum Step {
    Hierarchy,
    List {
        parent: String,
        index: usize,
    },
    Count {
        parent: String,
        level: String,
    },
    /// A search's read: its hits on one level and field, a recursive hit's ancestors, or the
    /// parents a step of the walk wants.
    SearchHits {
        run: u64,
        level: usize,
    },
    SearchAncestors {
        run: u64,
        level: usize,
        key: String,
    },
    SearchParents {
        run: u64,
        level: usize,
    },
    /// R25's store: the setting's row read (again after a `409`), then its write.
    PrefsRead {
        retry: bool,
    },
    PrefsWrite {
        created: bool,
    },
    /// R22: a node's parent lookup written; the tree before it, to put back on a refusal.
    Move {
        target: String,
        before: Box<TreeData>,
        collection: String,
        id: String,
        lookups: Vec<(String, Option<String>)>,
    },
}

#[derive(Debug, Clone, Default)]
enum Hierarchy {
    #[default]
    Pending,
    Missing,
    Error,
    Ready {
        levels: Vec<Level>,
        label: String,
    },
}

/// A search in flight or done (R20): the criteria, the records found so far by node key, the
/// hits in the order they came, each node's parent, and the walk's step.
#[derive(Debug, Clone, Default)]
struct Search {
    run: u64,
    term: String,
    preset: Option<String>,
    records: BTreeMap<String, (usize, Value)>,
    hits: Vec<String>,
    truncated: bool,
    parent_of: BTreeMap<String, String>,
    pending: Vec<String>,
    wanted: BTreeMap<usize, BTreeSet<String>>,
    outstanding: usize,
    phase: SearchPhase,
    step: usize,
    failed: bool,
    result: Option<(TreeData, BTreeSet<String>)>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum SearchPhase {
    #[default]
    Hits,
    Ancestors,
    Parents,
    Done,
}

/// What a `kn.tree` node keeps between inputs.
#[derive(Debug, Clone, Default)]
pub(crate) struct TreeState {
    hierarchy: Hierarchy,
    /// The levels and label read, while the definitions their `$today` filters need are read.
    awaiting_kinds: Option<(Vec<Level>, String)>,
    data: TreeData,
    expanded: BTreeSet<String>,
    pages: BTreeMap<String, Vec<u64>>,
    more_reads: BTreeMap<String, Vec<bool>>,
    loads: BTreeMap<String, Load>,
    steps: BTreeMap<String, Step>,
    next_step: u64,
    root_failed: bool,
    selected: Option<String>,
    checked: BTreeSet<String>,
    focus: usize,
    scroll: f64,
    typed: String,
    typed_at: Option<i64>,
    search: Option<Search>,
    runs: u64,
    /// The chosen node's path, keys and labels, from the tree it was chosen in.
    path: Vec<(String, String)>,
    /// R25: the state last stored (or read at the start), and the one waiting to be.
    persisted: Option<Value>,
    to_write: Option<Value>,
    /// R22: a refused move's `{code, text}`.
    move_error: Option<Value>,
    /// R22: the levels whose nodes the caller may move (`reparent`, edit permission, tie field).
    movable: BTreeSet<String>,
}

fn props_str<'a>(props: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    props
        .get(name)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

fn page_size(props: &Map<String, Value>, env: &Env<'_>) -> u64 {
    let max = env
        .setting("query.page-size.max-http")
        .and_then(Value::as_u64)
        .unwrap_or(200);
    props
        .get("pageSize")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_PAGE)
        .clamp(1, max.max(1))
}

fn now_ms(env: &Env<'_>) -> Option<i64> {
    env.now
        .parse::<jiff::Timestamp>()
        .ok()
        .map(|at| at.as_millisecond())
}

impl TreeState {
    fn levels(&self) -> &[Level] {
        match &self.hierarchy {
            Hierarchy::Ready { levels, .. } => levels,
            _ => &[],
        }
    }

    fn step(&mut self, step: Step) -> String {
        self.next_step += 1;
        let token = format!("r{}", self.next_step);
        self.steps.insert(token.clone(), step);
        token
    }

    /// The tree shown: the search's result while searching (R20), else the loaded tree.
    fn view(&self) -> (&TreeData, &BTreeSet<String>) {
        match &self.search {
            Some(Search {
                result: Some((data, expanded)),
                ..
            }) => (data, expanded),
            Some(_) => (&EMPTY.0, &EMPTY.1),
            None => (&self.data, &self.expanded),
        }
    }

    fn rows(&self) -> Vec<TreeRow> {
        let (data, expanded) = self.view();
        data.visible_rows(expanded, &BTreeSet::new())
    }
}

fn http(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    state: &mut TreeState,
    step: Step,
    path: String,
    query: Pairs,
) -> bool {
    let token = state.step(step);
    let sent = controller.block_http(
        io,
        node,
        &token,
        Request::get(path, query, REQUEST_TIMEOUT_MS),
    );
    if !sent {
        state.steps.remove(&token);
    }
    sent
}

/// Drops every request of the list under `parent` (a reload, or a reset).
fn abandon(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    state: &mut TreeState,
    parent: &str,
) {
    let tokens: Vec<String> = state
        .steps
        .iter()
        .filter(|(_, step)| match step {
            Step::List { parent: p, .. } | Step::Count { parent: p, .. } => p == parent,
            _ => false,
        })
        .map(|(token, _)| token.clone())
        .collect();
    for token in tokens {
        state.steps.remove(&token);
        controller.block_cancel(io, node, &token);
    }
    state.loads.remove(parent);
}

/// Reads one page of the list under `parent` (R17): `first`, `next` (each read's next page), or
/// a `reload` that abandons one in flight.
#[allow(clippy::too_many_arguments)]
fn load(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    state: &mut TreeState,
    parent: &str,
    mode: Mode,
) {
    if state.loads.contains_key(parent) {
        if mode != Mode::Reload {
            return;
        }
        abandon(controller, io, node, state, parent);
    }
    let levels = state.levels().to_vec();
    if levels.is_empty() {
        return;
    }
    let reads = list_reads(&levels, parent);
    let before = state.pages.get(parent).cloned().unwrap_or_default();
    let wanted: Vec<u64> = if mode == Mode::Next {
        let more = state.more_reads.get(parent).cloned().unwrap_or_default();
        before
            .iter()
            .enumerate()
            .map(|(index, page)| {
                if more.get(index) == Some(&true) {
                    page + 1
                } else {
                    0
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    let current = state.data.children.get(parent).cloned().unwrap_or_default();
    state.data.children.insert(
        parent.to_owned(),
        ChildList {
            nodes: current.nodes,
            more: current.more,
            loading: true,
            total: current.total,
            error: false,
        },
    );
    let mut parts = vec![None; reads.len()];
    let size = page_size(props, env);
    let mut out = Vec::new();
    for (index, read) in reads.iter().enumerate() {
        let number = wanted.get(index).copied().unwrap_or(1);
        let query = if number == 0 {
            None
        } else {
            read_query(read, &levels, env, number, size)
        };
        match query {
            None => {
                parts[index] = Some(Part {
                    nodes: Vec::new(),
                    more: false,
                    total: 0,
                });
            }
            Some(query) => out.push((index, levels[read.level].collection.clone(), query)),
        }
    }
    state.loads.insert(
        parent.to_owned(),
        Load {
            mode,
            wanted,
            parts,
            page: None,
            groups: BTreeMap::new(),
        },
    );
    for (index, collection, query) in out {
        let step = Step::List {
            parent: parent.to_owned(),
            index,
        };
        if !http(
            controller,
            io,
            node,
            state,
            step,
            format!("/api/{collection}"),
            query,
        ) {
            return list_failed(controller, io, node, state, parent);
        }
    }
    parts_done(controller, io, env, node, props, state, parent);
}

fn list_failed(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    state: &mut TreeState,
    parent: &str,
) {
    abandon(controller, io, node, state, parent);
    if parent == ROOT {
        state.root_failed = true;
    }
    let nodes = state
        .data
        .children
        .get(parent)
        .map(|list| list.nodes.clone())
        .unwrap_or_default();
    state.data.children.insert(
        parent.to_owned(),
        ChildList {
            nodes,
            more: false,
            loading: false,
            total: None,
            error: true,
        },
    );
}

/// Every read of the list answered: its page, then its nodes' child counts.
#[allow(clippy::too_many_arguments)]
fn parts_done(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    state: &mut TreeState,
    parent: &str,
) {
    let Some(load) = state.loads.get_mut(parent) else {
        return;
    };
    if load.page.is_some() || load.parts.iter().any(Option::is_none) {
        return;
    }
    let parts: Vec<Part> = load.parts.iter().flatten().cloned().collect();
    let nodes: Vec<TreeNode> = parts.iter().flat_map(|part| part.nodes.clone()).collect();
    let more_reads: Vec<bool> = parts.iter().map(|part| part.more).collect();
    load.page = Some((
        nodes.clone(),
        more_reads.iter().any(|more| *more),
        parts.iter().map(|part| part.total).sum(),
        more_reads,
    ));
    let levels = state.levels().to_vec();
    let mut groups: BTreeMap<String, CountGroup> = BTreeMap::new();
    for each in nodes.iter().filter(|each| !each.leaf) {
        groups
            .entry(each.level.clone())
            .or_insert_with(|| CountGroup {
                known: true,
                ..CountGroup::default()
            })
            .ids
            .push(each.id.clone());
    }
    let mut out = Vec::new();
    for (level_key, group) in &mut groups {
        group.found = group.ids.iter().map(|id| (id.clone(), 0)).collect();
        for read in list_reads(&levels, &node_key(level_key, "_")) {
            let Some((field, _)) = &read.tie else {
                continue;
            };
            let level = &levels[read.level];
            let Some(mut pairs) = base_query(level, env) else {
                continue;
            };
            pairs.remove(0);
            pairs.push(("groupBy".to_owned(), field.clone()));
            pairs.push((format!("filter[{field}][in]"), group.ids.join(",")));
            if let Some(roots) = &read.roots_of
                && roots != field
            {
                pairs.push((format!("filter[{roots}][isnull]"), "true".to_owned()));
            }
            group.remaining += 1;
            out.push((
                level_key.clone(),
                field.clone(),
                format!("/api/{}/_aggregate", level.collection),
                pairs,
            ));
        }
    }
    if let Some(load) = state.loads.get_mut(parent) {
        load.groups = groups;
    }
    for (level, _field, path, pairs) in out {
        let step = Step::Count {
            parent: parent.to_owned(),
            level: level.clone(),
        };
        if !http(controller, io, node, state, step, path, pairs)
            && let Some(group) = state
                .loads
                .get_mut(parent)
                .and_then(|load| load.groups.get_mut(&level))
        {
            group.known = false;
            group.remaining -= 1;
        }
    }
    counts_done(controller, io, env, node, props, state, parent);
}

/// Every count answered: the page joins the list (R16, R17), and an expanded node of it reads
/// its own list.
#[allow(clippy::too_many_arguments)]
fn counts_done(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    state: &mut TreeState,
    parent: &str,
) {
    let Some(pending) = state.loads.get(parent) else {
        return;
    };
    if pending.groups.values().any(|group| group.remaining > 0) {
        return;
    }
    let Some(done) = state.loads.remove(parent) else {
        return;
    };
    let Some((nodes, more, total, more_reads)) = done.page else {
        return;
    };
    let before = state.pages.get(parent).cloned().unwrap_or_default();
    let pages = if done.mode == Mode::Next {
        before
            .iter()
            .enumerate()
            .map(|(index, number)| match done.wanted.get(index) {
                Some(0) | None => *number,
                Some(wanted) => *wanted,
            })
            .collect()
    } else {
        vec![1; more_reads.len()]
    };
    state.pages.insert(parent.to_owned(), pages);
    state.more_reads.insert(parent.to_owned(), more_reads);
    for each in &nodes {
        if each.leaf {
            state.data.counts.insert(each.key.clone(), 0);
        }
    }
    for (level, group) in &done.groups {
        if group.known {
            for id in &group.ids {
                state.data.counts.insert(
                    node_key(level, id),
                    group.found.get(id).copied().unwrap_or(0),
                );
            }
        }
    }
    let keys: Vec<String> = nodes.iter().map(|each| each.key.clone()).collect();
    for each in nodes {
        state.data.nodes.insert(each.key.clone(), each);
    }
    let old = state.data.children.get(parent).cloned().unwrap_or_default();
    let list_nodes = if done.mode == Mode::Next {
        let mut out = old.nodes.clone();
        out.extend(keys.iter().filter(|key| !old.nodes.contains(key)).cloned());
        out
    } else {
        keys.clone()
    };
    state.data.children.insert(
        parent.to_owned(),
        ChildList {
            nodes: list_nodes,
            more,
            loading: false,
            total: Some(total),
            error: false,
        },
    );
    for key in keys {
        let leaf = state.data.nodes.get(&key).is_none_or(|each| each.leaf);
        if state.expanded.contains(&key) && !state.data.children.contains_key(&key) && !leaf {
            load(controller, io, env, node, props, state, &key, Mode::First);
        }
    }
}

fn search_limit(props: &Map<String, Value>) -> u64 {
    props
        .get("searchLimit")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_PAGE)
        .clamp(1, 200)
}

/// A preset's level and statuses (R8), by key.
fn preset_of(props: &Map<String, Value>, key: &str) -> Option<(String, Vec<String>)> {
    props
        .get("presets")
        .and_then(Value::as_array)?
        .iter()
        .find(|preset| str_of(preset, "key") == Some(key))
        .and_then(|preset| {
            Some((
                str_of(preset, "level")?.to_owned(),
                preset
                    .get("statuses")
                    .and_then(Value::as_array)?
                    .iter()
                    .filter_map(|status| status.as_str().map(str::to_owned))
                    .collect(),
            ))
        })
}

fn link_of(record: &Value, field: &str) -> Option<String> {
    field_value(record, field)
        .and_then(Value::as_str)
        .filter(|link| !link.is_empty())
        .map(str::to_owned)
}

/// Starts a search for `term` and `preset` (R20), or ends one when both are empty. A search in
/// flight is abandoned.
#[allow(clippy::too_many_arguments)]
fn search(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    state: &mut TreeState,
    term: String,
    preset: Option<String>,
) {
    let tokens: Vec<String> = state
        .steps
        .iter()
        .filter(|(_, step)| {
            matches!(
                step,
                Step::SearchHits { .. } | Step::SearchAncestors { .. } | Step::SearchParents { .. }
            )
        })
        .map(|(token, _)| token.clone())
        .collect();
    for token in tokens {
        state.steps.remove(&token);
        controller.block_cancel(io, node, &token);
    }
    let trimmed = term.trim().to_owned();
    let criteria = preset.as_deref().and_then(|key| preset_of(props, key));
    if trimmed.is_empty() && criteria.is_none() {
        state.search = None;
        return;
    }
    state.runs += 1;
    let run = state.runs;
    state.search = Some(Search {
        run,
        term: term.clone(),
        preset: preset.clone(),
        ..Search::default()
    });
    let levels = state.levels().to_vec();
    let limit = search_limit(props);
    let mut out = Vec::new();
    for (index, level) in levels.iter().enumerate() {
        if criteria.as_ref().is_some_and(|(of, _)| of != &level.key) {
            continue;
        }
        let fields: Vec<Option<String>> = if trimmed.is_empty() {
            vec![None]
        } else if level.search_fields.is_empty() {
            vec![Some(level.label.clone())]
        } else {
            level.search_fields.iter().cloned().map(Some).collect()
        };
        for field in fields {
            if field
                .as_ref()
                .is_some_and(|field| field_visibility(env, &level.collection, field) == "HIDDEN")
            {
                continue;
            }
            let Some(mut pairs) = base_query(level, env) else {
                continue;
            };
            if let Some(field) = &field {
                pairs.push((format!("filter[{field}][icontains]"), trimmed.clone()));
            }
            if let (Some((_, statuses)), Some(status)) = (&criteria, &level.status) {
                pairs.push((format!("filter[{status}][in]"), statuses.join(",")));
            }
            pairs.push((
                "sort".to_owned(),
                level.sort.clone().unwrap_or_else(|| level.label.clone()),
            ));
            pairs.push(("page[size]".to_owned(), limit.to_string()));
            out.push((index, format!("/api/{}", level.collection), pairs));
        }
    }
    for (level, path, pairs) in out {
        if http(
            controller,
            io,
            node,
            state,
            Step::SearchHits { run, level },
            path,
            pairs,
        ) && let Some(search) = state.search.as_mut()
        {
            search.outstanding += 1;
        }
    }
    search_settled(controller, io, env, node, state);
}

/// A search's reads of one phase answered: the walk's next phase, or its result.
fn search_settled(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    state: &mut TreeState,
) {
    let levels = state.levels().to_vec();
    loop {
        let Some(search) = state.search.as_mut() else {
            return;
        };
        if search.outstanding > 0 || search.failed || search.phase == SearchPhase::Done {
            return;
        }
        match search.phase {
            SearchPhase::Hits => {
                search.pending = search.hits.clone();
                search.phase = SearchPhase::Ancestors;
                // The first step's walk below.
                walk_step(controller, io, env, node, state, &levels);
            }
            SearchPhase::Ancestors => {
                search.phase = SearchPhase::Parents;
                let run = search.run;
                let mut out = Vec::new();
                for (level, ids) in std::mem::take(&mut search.wanted) {
                    let missing: Vec<String> = ids
                        .into_iter()
                        .filter(|id| {
                            !search
                                .records
                                .contains_key(&node_key(&levels[level].key, id))
                        })
                        .collect();
                    if missing.is_empty() {
                        continue;
                    }
                    let mut pairs = base_query(&levels[level], env).unwrap_or_default();
                    pairs.push(("filter[id][in]".to_owned(), missing.join(",")));
                    pairs.push(("page[size]".to_owned(), missing.len().to_string()));
                    out.push((level, format!("/api/{}", levels[level].collection), pairs));
                }
                for (level, path, pairs) in out {
                    if http(
                        controller,
                        io,
                        node,
                        state,
                        Step::SearchParents { run, level },
                        path,
                        pairs,
                    ) && let Some(search) = state.search.as_mut()
                    {
                        search.outstanding += 1;
                    }
                }
            }
            SearchPhase::Parents => {
                search.step += 1;
                if search.pending.is_empty() || search.step >= MAX_SEARCH_STEPS {
                    finish_search(state, &levels);
                    return;
                }
                search.phase = SearchPhase::Ancestors;
                walk_step(controller, io, env, node, state, &levels);
            }
            SearchPhase::Done => return,
        }
    }
}

/// One step of the walk up (R20): a recursive node's ancestors through `ancestorsOf`, any other
/// node's parent through its lookup, wanted by level for the next batch.
fn walk_step(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    state: &mut TreeState,
    levels: &[Level],
) {
    let Some(search) = state.search.as_mut() else {
        return;
    };
    let run = search.run;
    let mut out = Vec::new();
    for key in std::mem::take(&mut search.pending) {
        let Some((index, record)) = search.records.get(&key).cloned() else {
            continue;
        };
        if search.parent_of.contains_key(&key) {
            continue;
        }
        let level = &levels[index];
        if let Some(recursive) = &level.recursive
            && link_of(&record, recursive).is_some()
        {
            let id = str_of(&record, "id").unwrap_or_default();
            let mut pairs = base_query(level, env).unwrap_or_default();
            pairs.push((format!("filter[{recursive}][ancestorsOf]"), id.to_owned()));
            out.push((
                index,
                key.clone(),
                format!("/api/{}", level.collection),
                pairs,
            ));
            continue;
        }
        match &level.parent {
            Some((of, field)) => match link_of(&record, field) {
                Some(tie) => {
                    search.parent_of.insert(key.clone(), node_key(of, &tie));
                    if let Some(at) = levels.iter().position(|each| &each.key == of) {
                        search.wanted.entry(at).or_default().insert(tie);
                    }
                }
                None => {
                    search.parent_of.insert(key.clone(), ROOT.to_owned());
                }
            },
            None => {
                search.parent_of.insert(key.clone(), ROOT.to_owned());
            }
        }
    }
    for (level, key, path, pairs) in out {
        if http(
            controller,
            io,
            node,
            state,
            Step::SearchAncestors { run, level, key },
            path,
            pairs,
        ) && let Some(search) = state.search.as_mut()
        {
            search.outstanding += 1;
        }
    }
}

/// The loaded rows of the first level by id, when a later level reads the same collection (kn-dev
/// spec p9/13 R8: two levels of one collection, such as the org tree's `top` and `nodes`).
fn shared_top_rows(
    data: &TreeData,
    levels: &[Level],
) -> Option<(String, BTreeMap<String, TreeNode>)> {
    let top = levels.first()?;
    if !levels[1..]
        .iter()
        .any(|level| level.collection == top.collection)
    {
        return None;
    }
    let rows = data
        .nodes
        .values()
        .filter(|node| node.level == top.key)
        .map(|node| (node.id.clone(), node.clone()))
        .collect();
    Some((top.collection.clone(), rows))
}

/// Kn-dev spec p9/13 R8: a hit and its path placed across two levels of one collection. The
/// entry nearest the hit whose id is a loaded first-level row is that row: the path starts there
/// and what it held above is dropped, so the row is drawn once, at the top. `None`: the path
/// reaches no first-level row, and the hit is not shown.
fn merged_into_top(
    found: TreeNode,
    path: Vec<TreeNode>,
    levels: &[Level],
    collection: &str,
    top_rows: &BTreeMap<String, TreeNode>,
) -> Option<(TreeNode, Vec<TreeNode>)> {
    let mut full = path;
    full.push(found);
    let at = full.iter().rposition(|entry| {
        top_rows.contains_key(&entry.id)
            && levels
                .iter()
                .find(|level| level.key == entry.level)
                .is_some_and(|level| level.collection == collection)
    })?;
    let top = top_rows.get(&full[at].id)?.clone();
    let mut rest: Vec<TreeNode> = full.split_off(at + 1);
    match rest.pop() {
        Some(hit) => {
            rest.insert(0, top);
            Some((hit, rest))
        }
        None => Some((top, Vec::new())),
    }
}

/// The hits with their paths as tree data (`searchData`).
fn finish_search(state: &mut TreeState, levels: &[Level]) {
    let shared = shared_top_rows(&state.data, levels);
    let Some(search) = state.search.as_mut() else {
        return;
    };
    let node_for = |key: &str| -> Option<TreeNode> {
        let (index, record) = search.records.get(key)?;
        node_of(levels, &levels[*index], record)
    };
    let mut hits = Vec::new();
    for key in &search.hits {
        let Some(found) = node_for(key) else {
            continue;
        };
        let mut path = Vec::new();
        let mut seen = BTreeSet::from([key.clone()]);
        let mut parent = search.parent_of.get(key).cloned();
        while let Some(step) = parent.filter(|step| step != ROOT && !seen.contains(step)) {
            seen.insert(step.clone());
            // An unreadable ancestor: the hit shows under the last readable one, or as a root.
            let Some(at) = node_for(&step) else {
                break;
            };
            path.insert(0, at);
            parent = search.parent_of.get(&step).cloned();
        }
        match &shared {
            Some((collection, top_rows)) => {
                if let Some(placed) = merged_into_top(found, path, levels, collection, top_rows) {
                    hits.push(placed);
                }
            }
            None => hits.push((found, path)),
        }
    }
    search.result = Some(crate::models::tree::search_data(&hits));
    search.phase = SearchPhase::Done;
}

/// A search read's answer: a `403` level is empty; any other failure fails the search.
#[allow(clippy::too_many_arguments)]
fn search_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    state: &mut TreeState,
    step: Step,
    reply: &Reply,
) {
    let levels = state.levels().to_vec();
    let limit = search_limit(props);
    let Some(search) = state.search.as_mut() else {
        return;
    };
    let (Step::SearchHits { run, .. }
    | Step::SearchAncestors { run, .. }
    | Step::SearchParents { run, .. }) = &step
    else {
        return;
    };
    if *run != search.run {
        return;
    }
    search.outstanding = search.outstanding.saturating_sub(1);
    let rows: Vec<Value> = match reply.ok_body() {
        Some(document) => {
            if matches!(step, Step::SearchHits { .. })
                && document["meta"]["page"]["total"].as_u64().unwrap_or(0) > limit
            {
                search.truncated = true;
            }
            document["data"].as_array().cloned().unwrap_or_default()
        }
        None if reply.error_status() == Some(403) => Vec::new(),
        None => {
            search.failed = true;
            return;
        }
    };
    match step {
        Step::SearchHits { level, .. } => {
            for record in rows {
                let Some(id) = str_of(&record, "id") else {
                    continue;
                };
                let key = node_key(&levels[level].key, id);
                if !search.records.contains_key(&key) {
                    search.records.insert(key.clone(), (level, record));
                    search.hits.push(key);
                }
            }
        }
        Step::SearchAncestors { level, key, .. } => {
            let mut parent = ROOT.to_owned();
            for ancestor in &rows {
                let Some(id) = str_of(ancestor, "id") else {
                    continue;
                };
                let ancestor_key = node_key(&levels[level].key, id);
                search
                    .records
                    .entry(ancestor_key.clone())
                    .or_insert_with(|| (level, ancestor.clone()));
                search.parent_of.insert(ancestor_key.clone(), parent);
                parent = ancestor_key;
            }
            search.parent_of.insert(key, parent);
            let recursive = levels[level].recursive.clone().unwrap_or_default();
            if let (Some(top), Some((of, field))) = (rows.first(), &levels[level].parent)
                && link_of(top, &recursive).is_none()
                && let Some(tie) = link_of(top, field)
            {
                let top_key = node_key(&levels[level].key, str_of(top, "id").unwrap_or_default());
                search.parent_of.insert(top_key, node_key(of, &tie));
                if let Some(at) = levels.iter().position(|each| &each.key == of) {
                    search.wanted.entry(at).or_default().insert(tie);
                }
            }
        }
        Step::SearchParents { level, .. } => {
            for record in rows {
                let Some(id) = str_of(&record, "id") else {
                    continue;
                };
                let key = node_key(&levels[level].key, id);
                search.records.insert(key.clone(), (level, record));
                search.pending.push(key);
            }
        }
        _ => {}
    }
    search_settled(controller, io, env, node, state);
}

/// The key this tree's state is kept under (R25): `persistKey`, else the hierarchy's name; an
/// empty `persistKey` keeps nothing.
fn store_key(props: &Map<String, Value>) -> Option<String> {
    match props.get("persistKey").and_then(Value::as_str) {
        Some("") => None,
        Some(key) => Some(key.to_owned()),
        None => props_str(props, "hierarchy").map(str::to_owned),
    }
}

/// One tree's stored state, cleaned: string keys, a selected key or null, a whole scroll.
fn preference_of(value: &Value) -> Option<Value> {
    let record = value.as_object()?;
    let expanded: Vec<Value> = record
        .get("expanded")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|key| key.is_string())
        .cloned()
        .collect();
    let selected = record
        .get("selected")
        .filter(|key| key.is_string())
        .cloned()
        .unwrap_or(Value::Null);
    let scroll = record
        .get("scroll")
        .and_then(Value::as_u64)
        .filter(|scroll| *scroll <= 9_007_199_254_740_991)
        .unwrap_or(0);
    Some(object([
        ("expanded", Value::Array(expanded)),
        ("selected", selected),
        ("scroll", Value::from(scroll)),
    ]))
}

/// The setting's value with `key`'s state replaced: every other tree's kept; past `MAX_TREES`
/// the first others by key go.
fn with_preference(all: &Value, key: &str, preference: &Value) -> Value {
    let mut out: Map<String, Value> = all
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, _)| name.as_str() != key)
        .filter_map(|(name, each)| Some((name.clone(), preference_of(each)?)))
        .collect();
    while out.len() >= MAX_TREES {
        // The smallest key, named: a map's order depends on the build's serde_json features.
        let Some(first) = out.keys().min().cloned() else {
            break;
        };
        out.remove(&first);
    }
    out.insert(key.to_owned(), preference.clone());
    Value::Object(out)
}

/// The state as stored: the expanded keys (at most `MAX_EXPANDED`), the selection, the scroll.
fn preference(state: &TreeState) -> Value {
    let skip = state.expanded.len().saturating_sub(MAX_EXPANDED);
    let expanded: Vec<Value> = state
        .expanded
        .iter()
        .skip(skip)
        .map(|key| Value::from(key.clone()))
        .collect();
    object([
        ("expanded", Value::Array(expanded)),
        (
            "selected",
            state.selected.clone().map_or(Value::Null, Value::from),
        ),
        ("scroll", Value::from(state.scroll.round().max(0.0) as u64)),
    ])
}

/// Starts the 800 ms wait before the state is stored, when it changed (R25). A search's state is
/// never stored.
fn persist_later(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    props: &Map<String, Value>,
    state: &mut TreeState,
) {
    if store_key(props).is_none()
        || state.search.is_some()
        || !matches!(state.hierarchy, Hierarchy::Ready { .. })
    {
        return;
    }
    let now = preference(state);
    if state.persisted.as_ref() == Some(&now) {
        return;
    }
    state.persisted = Some(now.clone());
    state.to_write = Some(now);
    controller.block_timer(io, node, PERSIST_STEP, PERSIST_DELAY_MS);
}

/// A held collection changed (R23): the loaded lists that can hold one of its records read again
/// (a frame carries no lookups); never the whole tree. A search shows what it found.
pub(crate) fn changed(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    collection: &str,
    record: Option<&str>,
) {
    let Some(mut state) = controller.take_tree(node) else {
        return;
    };
    let props = controller.block_props(node).cloned().unwrap_or_default();
    let levels = state.levels().to_vec();
    let lists = affected_lists(
        &levels,
        &state.data,
        collection,
        record.unwrap_or_default(),
        None,
    );
    for parent in lists {
        load(
            controller,
            io,
            env,
            node,
            &props,
            &mut state,
            &parent,
            Mode::Reload,
        );
    }
    controller.put_tree(io, node, state);
}

/// A tree's own timer: the wait before storing its state is over.
pub(crate) fn fired(
    controller: &mut Controller,
    io: &mut Io,
    _env: &Env<'_>,
    node: &str,
    step: &str,
) {
    if step != PERSIST_STEP {
        return;
    }
    let Some(mut state) = controller.take_tree(node) else {
        return;
    };
    if state.to_write.is_some() {
        read_preferences(controller, io, node, &mut state, false);
    }
    controller.put_tree(io, node, state);
}

fn read_preferences(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    state: &mut TreeState,
    retry: bool,
) {
    http(
        controller,
        io,
        node,
        state,
        Step::PrefsRead { retry },
        SETTING_VALUES.to_owned(),
        vec![("filter[key]".to_owned(), TREE_STATE.to_owned())],
    );
}

/// A write of the tree's (any method); false when egress refused it.
fn send(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    state: &mut TreeState,
    step: Step,
    request: Request,
) -> bool {
    let token = state.step(step);
    let sent = controller.block_http(io, node, &token, request);
    if !sent {
        state.steps.remove(&token);
    }
    sent
}

/// The setting's row answered: the state merged into it with a `PATCH`, else a new row; a failure
/// keeps nothing (the next change tries again).
fn preferences_answered(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    props: &Map<String, Value>,
    state: &mut TreeState,
    retry: bool,
    reply: &Reply,
) {
    let (Some(key), Some(preference), Some(document)) =
        (store_key(props), state.to_write.clone(), reply.ok_body())
    else {
        return;
    };
    let row = document["data"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["attributes"]["key"] == TREE_STATE);
    let (request, created) = match row {
        Some(row) => {
            let id = str_of(row, "id").unwrap_or_default().to_owned();
            let value = with_preference(&row["attributes"]["value"], &key, &preference);
            let body = object([(
                "data",
                object([
                    ("type", Value::from("setting-values")),
                    ("id", Value::from(id.clone())),
                    ("attributes", object([("value", value)])),
                ]),
            )]);
            let path = format!(
                "{SETTING_VALUES}/{}",
                crate::controller::encode_component(&id)
            );
            let mut request = Request::post(path, body, REQUEST_TIMEOUT_MS);
            request.method = "PATCH";
            (request, false)
        }
        None if retry => return,
        None => {
            let body = object([(
                "data",
                object([
                    ("type", Value::from("setting-values")),
                    (
                        "attributes",
                        object([
                            ("key", Value::from(TREE_STATE)),
                            ("value", with_preference(&Value::Null, &key, &preference)),
                        ]),
                    ),
                ]),
            )]);
            (
                Request::post(SETTING_VALUES, body, REQUEST_TIMEOUT_MS),
                true,
            )
        }
    };
    state.to_write = None;
    send(
        controller,
        io,
        node,
        state,
        Step::PrefsWrite { created },
        request,
    );
}

/// The tie a move writes (R22, `moveField`): the node's recursive lookup to a node of its own
/// level, or its parent lookup to a node of the parent level, clearing the recursive one (it
/// becomes one of that node's roots). `(level, field, target level, cleared)`.
fn move_field(
    levels: &[Level],
    key: &str,
    target: &str,
) -> Option<(usize, String, usize, Option<String>)> {
    let at = levels
        .iter()
        .position(|level| Some(level.key.as_str()) == level_of_key(key))?;
    let to = levels
        .iter()
        .position(|level| Some(level.key.as_str()) == level_of_key(target))?;
    if key == target {
        return None;
    }
    let level = &levels[at];
    if to == at
        && let Some(recursive) = &level.recursive
    {
        return Some((at, recursive.clone(), to, None));
    }
    match &level.parent {
        Some((of, field)) if *of == levels[to].key => {
            Some((at, field.clone(), to, level.recursive.clone()))
        }
        _ => None,
    }
}

/// Whether the caller may move a node of `level` (R22): `reparent`, the collection's edit
/// permission and the tie field shown. Never while searching.
fn movable(env: &Env<'_>, props: &Map<String, Value>, state: &TreeState, level: &Level) -> bool {
    if !props
        .get("reparent")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || state.search.is_some()
    {
        return false;
    }
    let Some(field) = level
        .recursive
        .as_ref()
        .or(level.parent.as_ref().map(|(_, field)| field))
    else {
        return false;
    };
    let can_edit = env
        .manifest
        .get("principal")
        .and_then(|principal| principal.get("permissions"))
        .and_then(|permissions| permissions.get("objectPermissions"))
        .and_then(|objects| objects.get(&level.collection))
        .and_then(|permission| permission.get("canEdit"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    can_edit && field_visibility(env, &level.collection, field) == "VISIBLE"
}

/// The loaded lists a record change touches (R23, `affectedLists`): those that hold the record,
/// plus its new parent's when the change carries the lookups; without them, every loaded list
/// that can hold a node of that collection. Never the whole tree.
pub(crate) fn affected_lists(
    levels: &[Level],
    data: &TreeData,
    collection: &str,
    id: &str,
    lookups: Option<&[(String, Option<String>)]>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let add = |parent: &str, out: &mut Vec<String>| {
        if data.children.contains_key(parent) && !out.iter().any(|each| each == parent) {
            out.push(parent.to_owned());
        }
    };
    let of_collection: Vec<&Level> = levels
        .iter()
        .filter(|level| level.collection == collection)
        .collect();
    if of_collection.is_empty() {
        return out;
    }
    let Some(lookups) = lookups else {
        for parent in data.children.keys() {
            if list_reads(levels, parent)
                .iter()
                .any(|read| levels[read.level].collection == collection)
            {
                add(parent, &mut out);
            }
        }
        return out;
    };
    let keys: BTreeSet<String> = of_collection
        .iter()
        .map(|level| node_key(&level.key, id))
        .collect();
    for (parent, list) in &data.children {
        if list.nodes.iter().any(|key| keys.contains(key)) {
            add(parent, &mut out);
        }
    }
    let lookup = |field: &str| {
        lookups
            .iter()
            .find(|(name, _)| name == field)
            .map(|(_, value)| value)
    };
    for level in of_collection {
        let mut candidates = Vec::new();
        if let Some((of, field)) = &level.parent
            && level.recursive.is_none()
            && let Some(Some(value)) = lookup(field)
        {
            candidates.push(node_key(of, value));
        }
        if let Some(recursive) = &level.recursive
            && let Some(value) = lookup(recursive)
        {
            match (value, &level.parent) {
                (Some(value), _) => candidates.push(node_key(&level.key, value)),
                (None, None) => candidates.push(ROOT.to_owned()),
                (None, Some((of, field))) => {
                    if let Some(Some(tie)) = lookup(field) {
                        candidates.push(node_key(of, tie));
                    }
                }
            }
        }
        if levels.first().is_some_and(|first| first.key == level.key) && level.recursive.is_none() {
            candidates.push(ROOT.to_owned());
        }
        for candidate in candidates {
            add(&candidate, &mut out);
        }
    }
    out
}

/// Moves `key` under `target` (R22): at once in the tree, then one `PATCH` of its lookup.
#[allow(clippy::too_many_arguments)]
fn start_move(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    state: &mut TreeState,
    key: &str,
    target: &str,
) {
    state.move_error = None;
    let levels = state.levels().to_vec();
    let Some((at, field, to, clear)) = move_field(&levels, key, target) else {
        return;
    };
    // Never under itself or a loaded descendant; the server refuses the rest (R15).
    if !movable(env, props, state, &levels[at])
        || state.data.path_of(target).iter().any(|each| each == key)
    {
        return;
    }
    let before = Box::new(state.data.clone());
    for list in state.data.children.values_mut() {
        list.nodes.retain(|each| each != key);
    }
    if let Some(into) = state.data.children.get_mut(target) {
        into.nodes.push(key.to_owned());
    }
    *state.data.counts.entry(target.to_owned()).or_insert(0) += 1;
    let id = id_of_key(key).to_owned();
    let target_id = id_of_key(target).to_owned();
    let mut relationships = Map::new();
    relationships.insert(
        field.clone(),
        object([(
            "data",
            object([
                ("type", Value::from(levels[to].collection.clone())),
                ("id", Value::from(target_id.clone())),
            ]),
        )]),
    );
    let mut lookups = vec![(field, Some(target_id))];
    if let Some(clear) = clear {
        relationships.insert(clear.clone(), object([("data", Value::Null)]));
        lookups.push((clear, None));
    }
    let collection = levels[at].collection.clone();
    let body = object([(
        "data",
        object([
            ("type", Value::from(collection.clone())),
            ("id", Value::from(id.clone())),
            ("attributes", Value::Object(Map::new())),
            ("relationships", Value::Object(relationships)),
        ]),
    )]);
    let path = format!(
        "/api/{collection}/{}",
        crate::controller::encode_component(&id)
    );
    let mut request = Request::post(path, body, REQUEST_TIMEOUT_MS);
    request.method = "PATCH";
    let step = Step::Move {
        target: target.to_owned(),
        before: before.clone(),
        collection,
        id,
        lookups,
    };
    if !send(controller, io, node, state, step, request) {
        state.data = *before;
    }
}

/// The first error object of a refused answer.
fn first_error(reply: &Reply) -> Option<Value> {
    match reply {
        Reply::Answer {
            body: Some(body), ..
        } => body["errors"].as_array()?.first().cloned(),
        _ => None,
    }
}

/// A move's answer: a refusal puts the tree back and says why; success reads again the lists it
/// touched and opens the target.
#[allow(clippy::too_many_arguments)]
fn move_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    state: &mut TreeState,
    step: Step,
    reply: &Reply,
) {
    let Step::Move {
        target,
        before,
        collection,
        id,
        lookups,
    } = step
    else {
        return;
    };
    if reply.ok_body().is_none() {
        state.data = *before;
        let error = first_error(reply);
        let code = error
            .as_ref()
            .and_then(|error| str_of(error, "code"))
            .map(str::to_owned);
        let (key, detail) = if code.as_deref() == Some("HIERARCHY_CYCLE") {
            ("blocks.tree.cycle", None)
        } else {
            (
                "blocks.tree.moveError",
                error
                    .as_ref()
                    .and_then(|error| str_of(error, "detail"))
                    .map(str::to_owned),
            )
        };
        let text = detail
            .or_else(|| env.message(key, &Map::new()))
            .unwrap_or_else(|| key.to_owned());
        state.move_error = Some(object([
            ("code", code.map_or(Value::Null, Value::from)),
            ("text", Value::from(text)),
        ]));
        return;
    }
    let levels = state.levels().to_vec();
    for parent in affected_lists(&levels, &before, &collection, &id, Some(&lookups)) {
        load(
            controller,
            io,
            env,
            node,
            props,
            state,
            &parent,
            Mode::Reload,
        );
    }
    if !before.children.contains_key(&target) {
        let count = state.data.counts.entry(target.clone()).or_insert(1);
        *count = (*count).max(1);
    }
    set_expanded(controller, io, env, node, props, state, &target, true);
}

pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    let mut state = TreeState::default();
    // R25: where the user left this tree, from the boot settings; later writes are its own.
    if let Some(stored) =
        store_key(props).and_then(|key| env.setting(TREE_STATE)?.get(&key).and_then(preference_of))
    {
        state.expanded = stored["expanded"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|key| key.as_str().map(str::to_owned))
            .collect();
        state.selected = str_of(&stored, "selected").map(str::to_owned);
        state.scroll = stored["scroll"].as_f64().unwrap_or(0.0);
        state.persisted = Some(preference(&state));
    }
    if let Some(name) = props_str(props, "hierarchy") {
        let query = vec![("filter[name][eq]".to_owned(), name.to_owned())];
        if !http(
            controller,
            io,
            node,
            &mut state,
            Step::Hierarchy,
            "/api/ui-hierarchies".to_owned(),
            query,
        ) {
            state.hierarchy = Hierarchy::Error;
        }
    } else {
        state.hierarchy = Hierarchy::Missing;
    }
    controller.put_tree(io, node, state);
}

pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    token: &str,
    reply: &Reply,
) {
    let Some(mut state) = controller.take_tree(node) else {
        return;
    };
    let props = controller.block_props(node).cloned().unwrap_or_default();
    if let Some(step) = state.steps.remove(token) {
        answer(controller, io, env, node, &props, &mut state, step, reply);
    }
    persist_later(controller, io, node, &props, &mut state);
    controller.put_tree(io, node, state);
}

#[allow(clippy::too_many_arguments)]
fn answer(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    state: &mut TreeState,
    step: Step,
    reply: &Reply,
) {
    match step {
        Step::Hierarchy => {
            let Some(body) = reply.ok_body() else {
                state.hierarchy = Hierarchy::Error;
                return;
            };
            let row = body
                .get("data")
                .and_then(Value::as_array)
                .and_then(|rows| rows.first());
            let mut levels: Vec<Level> = row
                .and_then(|row| field_value(row, "levels"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Level::from_json)
                .collect();
            if levels.is_empty() {
                state.hierarchy = Hierarchy::Missing;
                return;
            }
            let label = row
                .and_then(|row| field_value(row, "displayName"))
                .and_then(Value::as_str)
                .filter(|label| !label.is_empty())
                .or_else(|| props_str(props, "hierarchy"))
                .unwrap_or_default()
                .to_owned();
            // Kn-dev spec p8/18 R13: a `$today` filter waits on its collection's definition.
            if fill_kinds(controller, io, node, &mut levels) {
                ready(controller, io, env, node, props, state, levels, label);
            } else {
                state.awaiting_kinds = Some((levels, label));
            }
        }
        Step::List { parent, index } => {
            if !state.loads.contains_key(&parent) {
                return;
            }
            let part = match reply {
                // R6: a level the caller may not read is empty, and the tree still renders.
                _ if reply.error_status() == Some(403) => Part {
                    nodes: Vec::new(),
                    more: false,
                    total: 0,
                },
                _ => match reply.ok_body() {
                    Some(document) => {
                        let levels = state.levels().to_vec();
                        let reads = list_reads(&levels, &parent);
                        let level = &levels[reads[index].level];
                        let number = state.loads[&parent].wanted.get(index).copied().unwrap_or(1);
                        let rows = document.get("data").and_then(Value::as_array);
                        let page = document.get("meta").and_then(|meta| meta.get("page"));
                        let total_pages = page
                            .and_then(|page| page.get("totalPages"))
                            .and_then(Value::as_u64)
                            .unwrap_or(number);
                        let nodes: Vec<TreeNode> = rows
                            .into_iter()
                            .flatten()
                            .filter_map(|record| node_of(&levels, level, record))
                            .collect();
                        Part {
                            more: number > 0 && number < total_pages,
                            total: page
                                .and_then(|page| page.get("total"))
                                .and_then(Value::as_u64)
                                .unwrap_or(nodes.len() as u64),
                            nodes,
                        }
                    }
                    None => return list_failed(controller, io, node, state, &parent),
                },
            };
            if let Some(load) = state.loads.get_mut(&parent) {
                load.parts[index] = Some(part);
            }
            parts_done(controller, io, env, node, props, state, &parent);
        }
        Step::PrefsRead { retry } => {
            preferences_answered(controller, io, node, props, state, retry, reply);
        }
        Step::PrefsWrite { created } => {
            if created && reply.error_status() == Some(409) {
                // Another device stored the first value meanwhile: merge into it.
                state.to_write = state.persisted.clone();
                read_preferences(controller, io, node, state, true);
            }
        }
        step @ Step::Move { .. } => {
            move_answered(controller, io, env, node, props, state, step, reply);
        }
        step @ (Step::SearchHits { .. }
        | Step::SearchAncestors { .. }
        | Step::SearchParents { .. }) => {
            search_answered(controller, io, env, node, props, state, step, reply);
        }
        Step::Count { parent, level } => {
            let levels = state.levels().to_vec();
            let Some(group) = state
                .loads
                .get_mut(&parent)
                .and_then(|load| load.groups.get_mut(&level))
            else {
                return;
            };
            group.remaining = group.remaining.saturating_sub(1);
            if let Some(body) = reply.ok_body() {
                let reads = list_reads(&levels, &node_key(&level, "_"));
                let fields: Vec<&str> = reads
                    .iter()
                    .filter_map(|read| read.tie.as_ref().map(|(field, _)| field.as_str()))
                    .collect();
                for each in body["data"]["attributes"]["groups"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    let count = each.get("count").and_then(Value::as_u64).unwrap_or(0);
                    let id = fields
                        .iter()
                        .find_map(|field| each.get("key").and_then(|key| str_of(key, field)));
                    if let Some(found) = id.and_then(|id| group.found.get_mut(id)) {
                        *found += count;
                    }
                }
            } else if reply.error_status() != Some(403) {
                group.known = false;
            }
            counts_done(controller, io, env, node, props, state, &parent);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn set_expanded(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    state: &mut TreeState,
    key: &str,
    open: bool,
) {
    if let Some(Search {
        result: Some((_, expanded)),
        ..
    }) = state.search.as_mut()
    {
        // While searching only the hits' paths are known (R20): nothing is read.
        if open {
            expanded.insert(key.to_owned());
        } else {
            expanded.remove(key);
        }
        return;
    }
    if open {
        state.expanded.insert(key.to_owned());
        if !state.data.children.contains_key(key) {
            load(controller, io, env, node, props, state, key, Mode::First);
        }
    } else {
        state.expanded.remove(key);
    }
}

fn selectable(props: &Map<String, Value>) -> &str {
    props_str(props, "selection").unwrap_or("single")
}

/// Activating a row (R21): a "more" row reads the next page, an error row reads again, a node
/// row is chosen (single), toggled (multi) or checked with its loaded subtree (checkbox); with no
/// selection it expands or collapses.
#[allow(clippy::too_many_arguments)]
fn activate(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    state: &mut TreeState,
    row: &TreeRow,
) {
    if state.search.is_some() && !matches!(row.kind, RowKind::Node { .. }) {
        return;
    }
    match &row.kind {
        RowKind::More { .. } => {
            load(
                controller,
                io,
                env,
                node,
                props,
                state,
                &row.parent,
                Mode::Next,
            );
        }
        RowKind::Error => {
            if row.parent == ROOT {
                state.root_failed = false;
            }
            load(
                controller,
                io,
                env,
                node,
                props,
                state,
                &row.parent,
                Mode::First,
            );
        }
        RowKind::Loading => {}
        RowKind::Node {
            expanded,
            has_children,
            ..
        } => {
            let mode = selectable(props);
            if mode == "none" {
                if *has_children {
                    set_expanded(controller, io, env, node, props, state, &row.key, !expanded);
                }
                return;
            }
            let Some(chosen) = state.view().0.nodes.get(&row.key).cloned() else {
                return;
            };
            let collection = state
                .levels()
                .iter()
                .find(|level| level.key == chosen.level)
                .map(|level| level.collection.clone())
                .unwrap_or_default();
            let ids: Vec<String> = match mode {
                "checkbox" => {
                    let (checked, _) = state.view().0.toggle_check(&state.checked, &row.key);
                    state.checked = checked;
                    state
                        .checked
                        .iter()
                        .map(|key| id_of_key(key).to_owned())
                        .collect()
                }
                "multi" => {
                    if !state.checked.remove(&row.key) {
                        state.checked.insert(row.key.clone());
                    }
                    state
                        .checked
                        .iter()
                        .map(|key| id_of_key(key).to_owned())
                        .collect()
                }
                _ => vec![chosen.id.clone()],
            };
            state.selected = Some(row.key.clone());
            let data = state.view().0;
            let mut keys = data.path_of(&row.key);
            keys.push(row.key.clone());
            state.path = keys
                .into_iter()
                .map(|key| {
                    let label = data
                        .nodes
                        .get(&key)
                        .map_or_else(|| key.clone(), |each| each.label.clone());
                    (key, label)
                })
                .collect();
            let mut writes = Vec::new();
            if let Some(name) = props_str(props, "state") {
                let value = if mode == "single" {
                    chosen.id.clone()
                } else {
                    ids.join(",")
                };
                writes.push((name.to_owned(), Value::from(value)));
            }
            if let Some(name) = props_str(props, "levelState") {
                writes.push((name.to_owned(), Value::from(chosen.level.clone())));
            }
            if let Some(name) = props_str(props, "collectionState") {
                writes.push((name.to_owned(), Value::from(collection)));
            }
            if !writes.is_empty() {
                controller.write_all(io, &writes);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn focus_index(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    state: &mut TreeState,
    rows: &[TreeRow],
    index: usize,
) {
    let bounded = index.min(rows.len().saturating_sub(1));
    state.focus = bounded;
    let height = props
        .get("height")
        .and_then(Value::as_f64)
        .unwrap_or(DEFAULT_HEIGHT);
    let top = bounded as f64 * ROW_HEIGHT;
    if top < state.scroll {
        state.scroll = top;
    } else if top + ROW_HEIGHT > state.scroll + height {
        state.scroll = top + ROW_HEIGHT - height;
    }
    // R17: a focused node's children are read ahead.
    if state.search.is_none()
        && let Some(row) = rows.get(bounded)
        && matches!(
            row.kind,
            RowKind::Node {
                has_children: true,
                ..
            }
        )
        && !state.data.children.contains_key(&row.key)
    {
        load(
            controller,
            io,
            env,
            node,
            props,
            state,
            &row.key,
            Mode::First,
        );
    }
}

/// The tree's events: `key {key}` (R19, R51), `toggle {key}` (an expander), `activate {key}`
/// (a row's click), `scroll {top}`. `true` when taken.
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    if !matches!(
        name,
        "key"
            | "toggle"
            | "activate"
            | "scroll"
            | "search"
            | "preset"
            | "retrySearch"
            | "move"
            | "dismissMove"
    ) {
        return false;
    }
    let Some(mut state) = controller.take_tree(node) else {
        return true;
    };
    let rows = state.rows();
    let by_key = |key: Option<&str>| rows.iter().position(|row| Some(row.key.as_str()) == key);
    match name {
        "search" | "preset" | "retrySearch" => {
            let (mut term, mut preset) = state
                .search
                .as_ref()
                .map(|search| (search.term.clone(), search.preset.clone()))
                .unwrap_or_default();
            match name {
                "search" => term = str_of(payload, "term").unwrap_or_default().to_owned(),
                "preset" => {
                    preset = str_of(payload, "key")
                        .filter(|key| preset_of(props, key).is_some())
                        .map(str::to_owned);
                }
                _ if !state.search.as_ref().is_some_and(|search| search.failed) => {
                    controller.put_tree(io, node, state);
                    return true;
                }
                _ => {}
            }
            search(controller, io, env, node, props, &mut state, term, preset);
            state.focus = 0;
            state.scroll = 0.0;
        }
        "move" => {
            if let (Some(key), Some(target)) = (str_of(payload, "key"), str_of(payload, "target")) {
                let (key, target) = (key.to_owned(), target.to_owned());
                start_move(controller, io, env, node, props, &mut state, &key, &target);
            }
        }
        "dismissMove" => state.move_error = None,
        "scroll" => {
            if let Some(top) = payload
                .get("top")
                .and_then(Value::as_f64)
                .filter(|t| t.is_finite())
            {
                state.scroll = top.max(0.0);
            }
        }
        "toggle" => {
            if let Some(index) = by_key(str_of(payload, "key"))
                && let RowKind::Node {
                    expanded,
                    has_children: true,
                    ..
                } = rows[index].kind
            {
                let key = rows[index].key.clone();
                set_expanded(
                    controller, io, env, node, props, &mut state, &key, !expanded,
                );
            }
        }
        "activate" => {
            if let Some(index) = by_key(str_of(payload, "key")) {
                state.focus = index;
                activate(controller, io, env, node, props, &mut state, &rows[index]);
            }
        }
        _ => {
            let key = str_of(payload, "key").unwrap_or_default();
            match key_effect(&rows, state.focus, key) {
                KeyEffect::Focus(index) => {
                    focus_index(controller, io, env, node, props, &mut state, &rows, index);
                }
                KeyEffect::Expand(key) => {
                    set_expanded(controller, io, env, node, props, &mut state, &key, true);
                }
                KeyEffect::Collapse(key) => {
                    set_expanded(controller, io, env, node, props, &mut state, &key, false);
                }
                KeyEffect::ExpandSiblings(keys) => {
                    for key in keys {
                        set_expanded(controller, io, env, node, props, &mut state, &key, true);
                    }
                }
                KeyEffect::Activate(index) => {
                    activate(controller, io, env, node, props, &mut state, &rows[index]);
                }
                KeyEffect::None if key.chars().count() == 1 => {
                    let now = now_ms(env);
                    let fresh = matches!((now, state.typed_at), (Some(now), Some(at)) if now - at < TYPE_AHEAD_MS);
                    state.typed = if fresh {
                        format!("{}{key}", state.typed)
                    } else {
                        key.to_owned()
                    };
                    state.typed_at = now;
                    if let Some(found) = type_ahead(&rows, state.focus, &state.typed) {
                        focus_index(controller, io, env, node, props, &mut state, &rows, found);
                    }
                }
                KeyEffect::None => {}
            }
        }
    }
    persist_later(controller, io, node, props, &mut state);
    controller.put_tree(io, node, state);
    true
}

fn row_json(state: &TreeState, row: &TreeRow, index: usize, mode: &str) -> Value {
    let mut out = row.to_json();
    let Some(map) = out.as_object_mut() else {
        return out;
    };
    map.insert("index".into(), Value::from(index));
    map.insert("parent".into(), Value::from(row.parent.clone()));
    map.insert("focused".into(), Value::Bool(index == state.focus));
    if let RowKind::More { loading } = row.kind {
        map.insert("loading".into(), Value::Bool(loading));
    }
    if let RowKind::Node { loading, .. } = row.kind {
        let data = state.view().0;
        let each = data.nodes.get(&row.key);
        let text =
            |value: Option<&String>| value.map_or(Value::Null, |text| Value::from(text.clone()));
        map.insert("loading".into(), Value::Bool(loading));
        map.insert("label".into(), Value::from(row.label.clone()));
        map.insert("level".into(), text(each.map(|each| &each.level)));
        map.insert(
            "badge".into(),
            text(each.and_then(|each| each.badge.as_ref())),
        );
        map.insert(
            "status".into(),
            text(each.and_then(|each| each.status.as_ref())),
        );
        map.insert(
            "selected".into(),
            Value::Bool(match mode {
                "multi" | "checkbox" => state.checked.contains(&row.key),
                "none" => false,
                _ => state.selected.as_deref() == Some(row.key.as_str()),
            }),
        );
        let check = if mode == "checkbox" {
            Value::from(data.check_state(&state.checked, &row.key))
        } else {
            Value::Null
        };
        map.insert("check".into(), check);
        // R22: whether the row may be dragged, and the levels a "Move to…" target is of.
        let movable =
            state.search.is_none() && each.is_some_and(|each| state.movable.contains(&each.level));
        map.insert("movable".into(), Value::Bool(movable));
        if movable {
            let levels = state.levels();
            let targets: Vec<Value> = levels
                .iter()
                .filter(|level| move_field(levels, &row.key, &format!("{}/_", level.key)).is_some())
                .map(|level| Value::from(level.key.clone()))
                .collect();
            map.insert("moveLevels".into(), Value::Array(targets));
        }
    }
    out
}

/// The model (`render-models/kn.tree.v1`).
pub(crate) fn model(controller: &Controller, node: &str, props: &Map<String, Value>) -> Value {
    let Some(state) = controller.tree(node) else {
        return object([("data", Value::from("pending"))]);
    };
    let label = match &state.hierarchy {
        Hierarchy::Pending => return object([("data", Value::from("pending"))]),
        Hierarchy::Missing => return object([("data", Value::from("missing"))]),
        Hierarchy::Error => return object([("data", Value::from("error"))]),
        Hierarchy::Ready { label, .. } => label.clone(),
    };
    if state.root_failed {
        return object([
            ("data", Value::from("error")),
            ("label", Value::from(label)),
        ]);
    }
    let mode = selectable(props);
    let rows = state.rows();
    let height = props
        .get("height")
        .and_then(Value::as_f64)
        .unwrap_or(DEFAULT_HEIGHT);
    let (first, last) = row_window(rows.len(), state.scroll, height, ROW_HEIGHT, OVERSCAN);
    let shown: Vec<Value> = rows
        .iter()
        .enumerate()
        .skip(first)
        .take(last.saturating_sub(first))
        .map(|(index, row)| row_json(state, row, index, mode))
        .collect();
    // A selection restored from the stored state has no path yet: the loaded tree's.
    let restored: Vec<(String, String)> = match (&state.selected, state.path.is_empty()) {
        (Some(key), true) => {
            let mut keys = state.data.path_of(key);
            keys.push(key.clone());
            keys.into_iter()
                .filter_map(|key| {
                    let label = state.data.nodes.get(&key)?.label.clone();
                    Some((key, label))
                })
                .collect()
        }
        _ => Vec::new(),
    };
    let path: Vec<Value> = if state.path.is_empty() {
        &restored
    } else {
        &state.path
    }
    .iter()
    .map(|(key, label)| {
        object([
            ("key", Value::from(key.clone())),
            ("label", Value::from(label.clone())),
        ])
    })
    .collect();
    let partial = mode == "checkbox" && state.view().0.partial_of(&state.checked);
    let presets: Vec<Value> = props
        .get("presets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|preset| {
            let key = str_of(preset, "key")?;
            let chosen = state
                .search
                .as_ref()
                .is_some_and(|search| search.preset.as_deref() == Some(key));
            Some(object([
                ("key", Value::from(key)),
                ("label", Value::from(str_of(preset, "label").unwrap_or(key))),
                ("chosen", Value::Bool(chosen)),
            ]))
        })
        .collect();
    let search = state.search.as_ref().map_or(Value::Null, |search| {
        let status = if search.failed {
            "error"
        } else if search.result.is_some() {
            "ready"
        } else {
            "pending"
        };
        object([
            ("term", Value::from(search.term.clone())),
            (
                "preset",
                search.preset.clone().map_or(Value::Null, Value::from),
            ),
            ("status", Value::from(status)),
            ("truncated", Value::Bool(search.truncated)),
            ("hits", Value::from(search.hits.len())),
        ])
    });
    object([
        ("data", Value::from("ready")),
        ("label", Value::from(label)),
        ("selection", Value::from(mode)),
        ("count", Value::from(rows.len())),
        (
            "window",
            object([("start", Value::from(first)), ("end", Value::from(last))]),
        ),
        ("rowHeight", Value::from(ROW_HEIGHT as u64)),
        ("scrollTop", crate::json::js_value(state.scroll)),
        ("rows", Value::Array(shown)),
        (
            "activeKey",
            rows.get(state.focus)
                .map_or(Value::Null, |row| Value::from(row.key.clone())),
        ),
        ("path", Value::Array(path)),
        ("partial", Value::Bool(partial)),
        (
            "searchable",
            Value::Bool(props.get("search").and_then(Value::as_bool).unwrap_or(true)),
        ),
        ("presets", Value::Array(presets)),
        (
            "reparent",
            Value::Bool(state.search.is_none() && !state.movable.is_empty()),
        ),
        ("moveError", state.move_error.clone().unwrap_or(Value::Null)),
        ("search", search),
    ])
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn levels() -> Vec<Level> {
        [
            json!({"key": "template", "collection": "templates", "label": "name"}),
            json!({"key": "stage", "collection": "stages", "label": "name", "parent": {"level": "template", "field": "template"}, "recursive": "parentStage"}),
            json!({"key": "task", "collection": "tasks", "label": "title", "parent": {"level": "stage", "field": "stage"}}),
        ]
        .iter()
        .filter_map(Level::from_json)
        .collect()
    }

    #[test]
    fn list_reads_tie_each_level_to_its_parent() {
        let levels = levels();
        let root = list_reads(&levels, ROOT);
        assert_eq!((root[0].level, root[0].tie.clone()), (0, None));
        let under_template = list_reads(&levels, "template/t1");
        assert_eq!(under_template.len(), 1);
        assert_eq!(
            under_template[0].tie,
            Some(("template".to_owned(), "t1".to_owned()))
        );
        assert_eq!(under_template[0].roots_of.as_deref(), Some("parentStage"));
        let under_stage: Vec<(usize, Option<(String, String)>)> = list_reads(&levels, "stage/s1")
            .into_iter()
            .map(|read| (read.level, read.tie))
            .collect();
        assert_eq!(
            under_stage,
            [
                (1, Some(("parentStage".to_owned(), "s1".to_owned()))),
                (2, Some(("stage".to_owned(), "s1".to_owned())))
            ]
        );
        assert!(is_leaf_level(&levels, "task"));
        assert!(!is_leaf_level(&levels, "stage"));
        assert_eq!(level_of_key("stage/s1"), Some("stage"));
        assert_eq!(id_of_key("stage/a/b"), "a/b");
    }

    #[test]
    fn a_hit_under_an_unreadable_or_cyclic_parent_still_shows() {
        let levels = levels();
        let mut state = TreeState {
            hierarchy: Hierarchy::Ready {
                levels: levels.clone(),
                label: "Work".to_owned(),
            },
            ..TreeState::default()
        };
        let record = |id: &str, attributes: Value| json!({"id": id, "attributes": attributes});
        let mut search = Search::default();
        for (key, level, value) in [
            (
                "task/k1",
                2,
                record("k1", json!({"title": "Lost", "stage": "s9"})),
            ),
            (
                "stage/a",
                1,
                record("a", json!({"name": "A", "parentStage": "b"})),
            ),
            (
                "stage/b",
                1,
                record("b", json!({"name": "B", "parentStage": "a"})),
            ),
        ] {
            search.records.insert(key.to_owned(), (level, value));
        }
        search.hits = vec!["task/k1".to_owned(), "stage/a".to_owned()];
        // k1's stage could not be read; a and b are each other's parent.
        search
            .parent_of
            .insert("task/k1".to_owned(), "stage/s9".to_owned());
        search
            .parent_of
            .insert("stage/a".to_owned(), "stage/b".to_owned());
        search
            .parent_of
            .insert("stage/b".to_owned(), "stage/a".to_owned());
        state.search = Some(search);
        finish_search(&mut state, &levels);
        let keys: Vec<String> = state.rows().into_iter().map(|row| row.key).collect();
        assert_eq!(keys, ["stage/b", "stage/a", "task/k1"]);
        let props = json!({"presets": [{"key": "open", "label": "Open", "level": "task", "statuses": ["open"]}]});
        let props = props.as_object().unwrap();
        assert_eq!(
            preset_of(props, "open"),
            Some(("task".to_owned(), vec!["open".to_owned()]))
        );
        assert_eq!(preset_of(props, "gone"), None);
    }

    #[test]
    fn a_stored_state_keeps_the_other_trees_and_drops_bad_entries() {
        let all = json!({
            "a": {"expanded": ["x/1", 3], "selected": 7, "scroll": 1.5},
            "b": "not a tree",
            "work": {"expanded": [], "selected": null, "scroll": 0}
        });
        let mine = json!({"expanded": ["t/1"], "selected": "t/1", "scroll": 64});
        assert_eq!(
            with_preference(&all, "work", &mine),
            json!({
                "a": {"expanded": ["x/1"], "selected": null, "scroll": 0},
                "work": mine
            })
        );
        let many: Map<String, Value> = (0..MAX_TREES)
            .map(|n| {
                (
                    format!("t{n:03}"),
                    json!({"expanded": [], "selected": null, "scroll": 0}),
                )
            })
            .collect();
        let kept = with_preference(&Value::Object(many), "new", &mine);
        let kept = kept.as_object().unwrap();
        assert_eq!(kept.len(), MAX_TREES);
        assert!(kept.contains_key("new") && !kept.contains_key("t000"));
    }

    #[test]
    fn a_move_writes_one_lookup_and_touches_only_its_lists() {
        let levels = levels();
        assert_eq!(
            move_field(&levels, "stage/s1", "stage/s2"),
            Some((1, "parentStage".to_owned(), 1, None))
        );
        assert_eq!(
            move_field(&levels, "stage/s1", "template/t2"),
            Some((1, "template".to_owned(), 0, Some("parentStage".to_owned())))
        );
        assert_eq!(
            move_field(&levels, "task/k1", "stage/s1"),
            Some((2, "stage".to_owned(), 1, None))
        );
        assert_eq!(move_field(&levels, "task/k1", "template/t1"), None);
        assert_eq!(move_field(&levels, "stage/s1", "stage/s1"), None);
        let mut data = TreeData::default();
        for (parent, nodes) in [
            (ROOT, vec!["template/t1", "template/t2"]),
            ("template/t1", vec!["stage/s1", "stage/s2"]),
            ("stage/s1", vec!["task/k1"]),
        ] {
            data.children.insert(
                parent.to_owned(),
                crate::models::tree::ChildList {
                    nodes: nodes.into_iter().map(str::to_owned).collect(),
                    ..Default::default()
                },
            );
        }
        let moved = [
            ("template".to_owned(), Some("t2".to_owned())),
            ("parentStage".to_owned(), None),
        ];
        // t2's list was never read: only t1's, which held s2.
        assert_eq!(
            affected_lists(&levels, &data, "stages", "s2", Some(&moved)),
            ["template/t1"]
        );
        let under = [("parentStage".to_owned(), Some("s1".to_owned()))];
        assert_eq!(
            affected_lists(&levels, &data, "stages", "s2", Some(&under)),
            ["template/t1", "stage/s1"]
        );
        // A frame without lookups: every loaded list that can hold a stage.
        assert_eq!(
            affected_lists(&levels, &data, "stages", "s9", None),
            ["stage/s1", "template/t1"]
        );
        assert!(affected_lists(&levels, &data, "other", "x", None).is_empty());
    }
}
