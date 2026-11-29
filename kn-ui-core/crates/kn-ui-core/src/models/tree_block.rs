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

use crate::controller::{Controller, Env};
use crate::egress::Request;
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{js_number, object, str_of};
use crate::models::tree::{
    ChildList, KeyEffect, ROOT, RowKind, TreeData, TreeNode, TreeRow, key_effect, node_key,
    row_window, type_ahead,
};

const ROW_HEIGHT: f64 = 32.0;
const OVERSCAN: usize = 10;
const TYPE_AHEAD_MS: i64 = 500;
const DEFAULT_HEIGHT: f64 = 480.0;
const DEFAULT_PAGE: u64 = 50;
/// The walk up from search hits stops after this many level steps.
const MAX_SEARCH_STEPS: usize = 64;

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

/// The caller's user id, when the manifest names one.
pub(crate) fn user_id<'a>(env: &'a Env<'_>) -> Option<&'a str> {
    env.manifest
        .get("principal")
        .and_then(|principal| str_of(principal, "id"))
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

/// `$today`, `$now` and `$user` in a level's fixed filter; `None` for `$user` with no user (the
/// level reads nothing, spec p3/12's rule).
fn bound_value(value: &Value, env: &Env<'_>) -> Option<String> {
    match value {
        Value::String(text) if text == "$today" => Some(env.now.chars().take(10).collect()),
        Value::String(text) if text == "$now" => Some(env.now.to_owned()),
        Value::String(text) if text == "$user" => user_id(env).map(str::to_owned),
        Value::Null => Some("true".to_owned()),
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(js_number(number)),
        Value::Bool(flag) => Some(flag.to_string()),
        other => Some(other.to_string()),
    }
}

type Pairs = Vec<(String, String)>;

fn base_query(level: &Level, env: &Env<'_>) -> Option<Pairs> {
    let mut pairs = vec![(
        format!("fields[{}]", level.collection),
        level_fields(level, env).join(","),
    )];
    for (field, op, value) in &level.filter {
        pairs.push((format!("filter[{field}][{op}]"), bound_value(value, env)?));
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

/// The hits with their paths as tree data (`searchData`).
fn finish_search(state: &mut TreeState, levels: &[Level]) {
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
        hits.push((found, path));
    }
    search.result = Some(crate::models::tree::search_data(&hits));
    search.phase = SearchPhase::Done;
}

/// A search read's answer: a `403` level is empty; any other failure fails the search.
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

pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    props: &Map<String, Value>,
) {
    let mut state = TreeState::default();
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
            let levels: Vec<Level> = row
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
            state.hierarchy = Hierarchy::Ready { levels, label };
            load(controller, io, env, node, props, state, ROOT, Mode::First);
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
        "key" | "toggle" | "activate" | "scroll" | "search" | "preset" | "retrySearch"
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
    let path: Vec<Value> = state
        .path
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
}
