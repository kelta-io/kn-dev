//! The split list (kn-dev spec p8/36 R21–R30): a `kn.record-list` in `split` mode is the primary
//! pane of a composed `kn.split-view` (`$split`) whose detail is the collection's generated record
//! page ([`crate::record_view::default_record_view`], without its side column) under a pager. No
//! view is stored: the nodes, the state entry `$split` and the record page's sources join the
//! controller while the mode lasts, and every name is outside the view id grammar.
//!
//! - **Composition.** [`Controller::sync_split`] runs in every reconcile: a list whose effective
//!   mode is `split` opens it, one that left the mode closes it. The projection draws `$split`
//!   where the list's node stands (`project::node_of`), with the list, which now has a
//!   `selectState`, in its primary slot; the list keeps its id, so its reads and state stay.
//! - **Address** (R26). The chosen record is `row`, one of the list's own query parameters
//!   (`query::LIST_PARAMS`), written with the others by one `routeQuery` effect per reconcile.
//! - **Unsaved work** (R29). A row choice, Back and the pager ask through `drawer.rs`; a change of
//!   the list's state that leaves the split, and an address that names another record, through
//!   `record_list_views::leave`.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};

use super::{Blocked, Controller, Env, Io, SourceEntry};
use crate::fields::collection_label;
use crate::json::str_of;
use crate::models::{record_detail, record_list, record_list_views, record_pager, split_view};
use crate::query::LIST_PARAMS;
use crate::record_view::{Body, default_record_view};

/// The composed split view's node, and the state entry holding the chosen record's id.
pub(crate) const SPLIT: &str = "$split";
/// The bar over the record: Previous, Next, the position and Open full page.
pub(crate) const PAGER: &str = "$split-pager";
/// The record page's node.
pub(crate) const RECORD: &str = "$split-record";
/// The address parameter of the chosen record.
pub(crate) const ROW: &str = "row";

/// The split layer of one controller: at most one list of a view is split at a time.
#[derive(Debug, Clone, Default)]
pub(crate) struct Split {
    open: Option<Open>,
    /// Lists the split cannot be composed for (a key missing from the catalog): they draw Table.
    refused: BTreeSet<String>,
}

#[derive(Debug, Clone)]
struct Open {
    /// The list's node, and its definition as the view wrote it.
    list: String,
    original: Value,
    nodes: Vec<String>,
    sources: Vec<String>,
    /// The list's query waiting for the next reconcile to write it with the row.
    due: Option<Map<String, Value>>,
}

/// The record page's node and source names moved out of the view's grammar, and its record bound
/// to the chosen row.
fn renamed(value: &Value) -> Value {
    match value {
        Value::Object(map) if map.len() == 1 && value["$route"] == "id" => {
            json!({"$state": SPLIT})
        }
        Value::Object(map) => {
            let node = map.contains_key("kind") && map.contains_key("id");
            Value::Object(
                map.iter()
                    .map(|(name, member)| {
                        let member = match member.as_str() {
                            Some(id) if node && name == "id" => {
                                Value::from(format!("{SPLIT}-{id}"))
                            }
                            Some(source) if name == "$source" => {
                                Value::from(format!("{SPLIT}-{source}"))
                            }
                            _ => renamed(member),
                        };
                        (name.clone(), member)
                    })
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(renamed).collect()),
        other => other.clone(),
    }
}

/// The composed nodes and the record page's sources.
struct Composed {
    split: Value,
    sources: Map<String, Value>,
}

fn compose(env: &Env<'_>, list: &Value, schema: &Value) -> Result<Composed, String> {
    let definition = default_record_view(schema, Body::Generated, env.catalog)?;
    let mut record = definition["nodes"][0].clone();
    if let Some(slots) = record["slots"].as_object_mut() {
        slots.remove("rail");
    }
    let record = renamed(&record);
    let component = |id: &str, key: &str, props: Value, slots: Value| {
        let version = env
            .catalog
            .get(key)
            .and_then(|entry| str_of(entry, "version"))
            .ok_or_else(|| format!("{key} is not in the catalog"))?;
        Ok::<Value, String>(json!({
            "id": id, "kind": "component", "type": key, "componentVersion": version,
            "props": props, "slots": slots, "events": {},
        }))
    };
    let label = collection_label(schema);
    let mut inner = list.clone();
    inner["props"]["selectState"] = Value::from(SPLIT);
    let pager = component(
        PAGER,
        record_pager::KEY,
        json!({"selectionState": SPLIT}),
        json!({}),
    )?;
    let mut split = component(
        SPLIT,
        split_view::KEY,
        json!({"selectionState": SPLIT, "primaryLabel": label, "detailLabel": label}),
        json!({"primary": [inner], "detail": [pager, record]}),
    )?;
    // The list's own conditions decide whether any of it shows.
    for name in ["visible", "visibleWhen"] {
        if let Some(condition) = list.get(name) {
            split[name] = condition.clone();
        }
    }
    let sources = definition["sources"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, source)| (format!("{SPLIT}-{name}"), renamed(source)))
        .collect();
    Ok(Composed { split, sources })
}

impl Controller {
    /// The `$split` node when `node` is the split list as the view wrote it: the projection draws
    /// it in the list's place. The list inside it (it has our `selectState`) is itself.
    pub(crate) fn split_for(&self, node: &Value) -> Option<Value> {
        let open = self.split.open.as_ref()?;
        (str_of(node, "id") == Some(&open.list) && node["props"]["selectState"] != SPLIT)
            .then(|| self.nodes.get(SPLIT).cloned())
            .flatten()
    }

    /// Whether `node` is the list drawn split now.
    pub(crate) fn is_split_list(&self, node: &str) -> bool {
        self.split
            .open
            .as_ref()
            .is_some_and(|open| open.list == node)
    }

    /// R27: whether the list may be split. Not one inside a split view, a drawer or a dialog, one
    /// that writes another entry's selection, nor a second one of the view.
    pub(crate) fn split_allowed(&self, node: &str, props: &Map<String, Value>) -> bool {
        if let Some(open) = &self.split.open {
            return open.list == node;
        }
        if self.split.refused.contains(node)
            || props
                .get("selectState")
                .is_some_and(|state| !state.is_null())
            || self.is_dialog_target(node)
        {
            return false;
        }
        let mut current = node;
        for _ in 0..crate::check::MAX_WALK_DEPTH {
            let Some((parent, _)) = self.parent_of(current) else {
                return true;
            };
            if self.is_dialog_target(parent) || self.type_of(parent) == Some(split_view::KEY) {
                return false;
            }
            current = parent;
        }
        false
    }

    /// The chosen record's id.
    fn split_row(&self) -> Option<&str> {
        self.state
            .get(SPLIT)
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
    }

    /// The record the session's address names.
    fn address_row(&self) -> Option<String> {
        self.query
            .get(ROW)
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
    }

    /// Runs in every reconcile, before the sources: the composition follows the list's mode, and
    /// the address follows the chosen record.
    pub(crate) fn sync_split(&mut self, io: &mut Io, env: &Env<'_>) {
        let lists = self.list_nodes();
        // `None` while the list's views are read: what stands stays.
        let wants = |controller: &Self, node: &str, props: &Map<String, Value>| {
            if record_list::views_on(env, props) {
                record_list_views::is_split(controller, env, node, props)
            } else {
                Some(false)
            }
        };
        if let Some(list) = self.split.open.as_ref().map(|open| open.list.clone()) {
            let props = lists.iter().find(|(node, _)| *node == list);
            if props.is_none_or(|(node, props)| wants(self, node, props) == Some(false)) {
                self.close_split(io);
            }
        }
        if self.split.open.is_none() {
            let list = lists
                .iter()
                .find(|(node, props)| wants(self, node, props) == Some(true));
            if let Some((node, props)) = list {
                self.open_split(io, env, node, props);
            }
        }
        self.announce_row(io);
    }

    fn open_split(&mut self, io: &mut Io, env: &Env<'_>, node: &str, props: &Map<String, Value>) {
        let Some(list) = self.node(node).cloned() else {
            return;
        };
        let Some(schema) =
            record_list::collection_of(props).and_then(|collection| self.schema_of(collection))
        else {
            return;
        };
        let Ok(composed) = compose(env, &list, schema) else {
            self.split.refused.insert(node.to_owned());
            self.changed(io);
            return;
        };
        let entry =
            json!({"schema": {"type": ["string", "null"], "maxLength": 200}, "default": null});
        self.state_schemas
            .insert(SPLIT.to_owned(), entry["schema"].clone());
        self.state.insert(
            SPLIT.to_owned(),
            self.address_row().map_or(Value::Null, Value::from),
        );
        self.member("state").insert(SPLIT.to_owned(), entry);
        let mut names = Vec::new();
        for (name, source) in composed.sources {
            self.entries.insert(
                name.clone(),
                SourceEntry {
                    key: None,
                    blocked: Blocked::Idle,
                },
            );
            self.order.push(name.clone());
            self.member("sources").insert(name.clone(), source);
            names.push(name);
        }
        let mut nodes = Vec::new();
        for each in super::walk_nodes(Some(&json!([composed.split]))) {
            let Some(id) = str_of(each, "id").map(str::to_owned) else {
                continue;
            };
            // The list's own parent stays, so R27 reads the view as its author wrote it.
            for (slot, children) in super::members(each.get("slots")) {
                for child in children.as_array().into_iter().flatten() {
                    if let Some(child) = str_of(child, "id").filter(|child| *child != node) {
                        self.parents
                            .insert(child.to_owned(), (id.clone(), slot.clone()));
                    }
                }
            }
            self.nodes.insert(id.clone(), each.clone());
            if id != node {
                nodes.push(id);
            }
        }
        self.split.open = Some(Open {
            list: node.to_owned(),
            original: list,
            nodes,
            sources: names,
            due: None,
        });
        self.changed(io);
    }

    fn close_split(&mut self, io: &mut Io) {
        let Some(open) = self.split.open.take() else {
            return;
        };
        for id in &open.nodes {
            self.nodes.remove(id);
            self.parents.remove(id);
        }
        self.nodes.insert(open.list, open.original);
        for name in &open.sources {
            if let Some(key) = self.entries.remove(name).and_then(|entry| entry.key) {
                self.release_read(io, &key);
            }
            self.member("sources").remove(name);
            self.holds.remove(name);
        }
        self.order.retain(|name| !open.sources.contains(name));
        self.state.remove(SPLIT);
        self.state_schemas.remove(SPLIT);
        self.member("state").remove(SPLIT);
        if open.due.is_some() || self.query.contains_key(ROW) {
            let mut query = open.due.unwrap_or_else(|| self.list_query());
            query.remove(ROW);
            self.write_route_query(io, query);
        }
        self.changed(io);
    }

    fn member(&mut self, name: &str) -> &mut Map<String, Value> {
        static KEYS: [&str; 2] = ["state", "sources"];
        debug_assert!(KEYS.contains(&name));
        if !self.definition[name].is_object() {
            self.definition[name] = Value::Object(Map::new());
        }
        match &mut self.definition[name] {
            Value::Object(map) => map,
            _ => unreachable!("made an object above"),
        }
    }

    /// The list's parameters of the session's query.
    pub(crate) fn list_query(&self) -> Map<String, Value> {
        LIST_PARAMS
            .iter()
            .filter_map(|name| Some(((*name).to_owned(), self.query.get(*name)?.clone())))
            .collect()
    }

    fn announce_row(&mut self, io: &mut Io) {
        let Some(open) = &mut self.split.open else {
            return;
        };
        let due = open.due.take();
        let row = self.split_row().map(str::to_owned);
        if due.is_none() && row == self.address_row() {
            return;
        }
        let mut query = due.unwrap_or_else(|| self.list_query());
        query.remove(ROW);
        if let Some(row) = row {
            query.insert(ROW.to_owned(), Value::from(row));
        }
        self.write_route_query(io, query);
    }

    /// The list's state changed: its query goes to the address, with the row once the reconcile
    /// knows whether the list is still split.
    pub(crate) fn write_list_query(&mut self, io: &mut Io, node: &str, query: Map<String, Value>) {
        match &mut self.split.open {
            Some(open) if open.list == node => {
                open.due = Some(query);
                self.changed(io);
            }
            _ => self.write_route_query(io, query),
        }
    }

    /// The address changed outside the list: whether it names another record than the one shown.
    pub(crate) fn row_moved(&self, node: &str) -> bool {
        self.is_split_list(node) && self.address_row().as_deref() != self.split_row()
    }

    /// An address change the list takes: its record is shown (or none), and the address holds it
    /// again when the unsaved question had put the old one back.
    pub(crate) fn take_address(&mut self, io: &mut Io, node: &str, address: Map<String, Value>) {
        if self.list_query() != address {
            self.write_route_query(io, address);
        }
        if self.is_split_list(node) {
            let row = self.address_row().map_or(Value::Null, Value::from);
            self.write_state(io, SPLIT, row);
        }
    }

    /// Whether the record pane of the split list `node` holds input that leaving it would drop.
    pub(crate) fn split_unsaved(&self, node: &str) -> bool {
        self.is_split_list(node)
            && self
                .block_props(SPLIT)
                .is_some_and(|props| self.detail_unsaved(SPLIT, props))
    }

    /// R25: the record's own page, which the bar over the pane links to.
    pub(crate) fn split_full_page(&self, env: &Env<'_>) -> Value {
        let row = self.split_row().unwrap_or_default();
        let props = self
            .split
            .open
            .as_ref()
            .and_then(|open| self.block_props(&open.list));
        let Some(props) = props.filter(|_| !row.is_empty()) else {
            return Value::Null;
        };
        let collection = record_list::collection_of(props).unwrap_or_default();
        let listed =
            self.split.open.as_ref().and_then(|open| {
                record_list::record_by_key(self, &open.list, &json!({"key": row}))
            });
        let record = listed.unwrap_or_else(|| json!({"id": row}));
        // The list's own route, else the record page's.
        let own = record_list::route_name(props, "detail").map(str::to_owned);
        let page = record_detail::with_page_fallbacks(
            env,
            self.area,
            record_detail::KEY,
            &Map::from_iter([("collection".to_owned(), Value::from(collection))]),
        );
        let route = own.or_else(|| record_list::route_name(&page, "detail").map(str::to_owned));
        record_list::link(
            env,
            route.as_deref(),
            record_list::link_params(collection, &record, props.get("rowParams")),
        )
    }

    /// A record deleted in the pane: nothing is chosen any more. `false` when `node` is no split
    /// pane's record.
    pub(crate) fn split_deleted(&mut self, io: &mut Io, node: &str) -> bool {
        if node != RECORD || self.split.open.is_none() {
            return false;
        }
        self.write_state(io, SPLIT, Value::Null);
        true
    }
}
