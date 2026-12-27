//! `kn.record-pager` 1.0.0 (kn-dev spec p8/30): Previous, "N of M" and Next over the list of the
//! view whose `selectState` is the pager's `selectionState`. The order is the list's own (its view,
//! filters, sort and page size): the pager reads the list node's page and builds no query.
//!
//! - **Position** is `(number − 1) × size + row` and the total `total`, from the list's
//!   `meta.page`. A step inside the page writes the neighbouring row's id; at the page's edge the
//!   pager turns the list's page (the list's own `page` event, so the address follows) and selects
//!   once the rows arrive; a failed read puts the page back (R7).
//! - **A record that left the list** (R9): the pager remembers the selection's index from the last
//!   rows that held it (node local `at`); Next takes the row now at that index, Previous the one
//!   before.
//! - **Unordered modes** (R10): a `kanban` or `calendar` list, or one with `hierarchy`, has no
//!   single line: both buttons are off with the reason.
//! - **Keys** (R11, R12) are named here; the renderers map them.
//!
//! - **Open full page** (kn-dev spec p8/36 R25): the split list's bar has `fullPage {link, label}`,
//!   which a renderer draws as a link; a plain click sends `open`.
//!
//! Events: `next`, `previous` (a key press is the same event). A step that would drop unsaved work
//! asks first, or waits for the inline edit being saved (p8/28's guard, R8a; R14).

use serde_json::{Map, Value};

use crate::controller::{Controller, Env, split};
use crate::display::message;
use crate::fields::display_value;
use crate::io::Io;
use crate::json::{object, str_of};
use crate::models::record_list;

pub(crate) const KEY: &str = "kn.record-pager";

/// The list a pager steps over.
struct List {
    node: String,
    props: Map<String, Value>,
    /// The page's row ids, in order.
    rows: Vec<String>,
    /// The page's records, for their names.
    records: Vec<Value>,
    number: u64,
    size: u64,
    total: u64,
}

impl List {
    /// The position (from 0) of row `index` of this page.
    fn global(&self, index: usize) -> u64 {
        (self.number.max(1) - 1) * self.size + index as u64
    }

    fn find(&self, id: &str) -> Option<usize> {
        self.rows.iter().position(|row| row == id)
    }
}

/// The pager's `selectionState`.
fn entry_of(props: &Map<String, Value>) -> Option<&str> {
    props
        .get("selectionState")
        .and_then(Value::as_str)
        .filter(|state| !state.is_empty())
}

/// The selection as an id, `None` when nothing is chosen.
fn chosen(controller: &Controller, state: &str) -> Option<String> {
    controller
        .state_value(state)
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

/// The mounted list that writes `state`, with its page.
fn list_of(controller: &Controller, state: &str) -> Option<List> {
    let (node, props) = controller
        .list_nodes()
        .into_iter()
        .find(|(_, props)| props.get("selectState").and_then(Value::as_str) == Some(state))?;
    let records = record_list::records_of(controller, &node);
    let rows: Vec<String> = records
        .iter()
        .filter_map(|record| str_of(record, "id").map(str::to_owned))
        .collect();
    let page = controller
        .local(&node, "list")
        .map(|list| list["meta"]["page"].clone())
        .unwrap_or(Value::Null);
    let limited = record_list::limit_of(&props).is_some();
    let shown = rows.len() as u64;
    let number = page["number"].as_u64().unwrap_or(1).max(1);
    let size = page["size"].as_u64().unwrap_or(shown).max(1);
    // A list with `limit` has no pager of its own: its rows are all of its order.
    let total = if limited {
        shown
    } else {
        page["total"].as_u64().unwrap_or(shown)
    };
    Some(List {
        node,
        props,
        rows,
        records,
        number,
        size,
        total,
    })
}

/// Whether the list draws one line of records (R10).
fn ordered(controller: &Controller, env: &Env<'_>, list: &List) -> bool {
    if list
        .props
        .get("hierarchy")
        .is_some_and(|value| !value.is_null())
    {
        return false;
    }
    record_list::is_line(controller, env, &list.node, &list.props)
}

/// Where Previous and Next go, as positions from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Targets {
    previous: Option<u64>,
    next: Option<u64>,
    /// The selection's own position, when the page holds it.
    at: Option<u64>,
}

/// R5, R8, R9: from the chosen row (`found`), else from where it was last (`remembered`).
fn targets(total: u64, chosen: bool, found: Option<u64>, remembered: Option<u64>) -> Targets {
    let none = Targets {
        previous: None,
        next: None,
        at: found,
    };
    if total == 0 {
        return none;
    }
    match (found, remembered) {
        (Some(at), _) => Targets {
            previous: at.checked_sub(1),
            next: Some(at + 1).filter(|next| *next < total),
            at: Some(at),
        },
        // The record left the list: the one now at its index is next.
        (None, Some(at)) if chosen => Targets {
            previous: at.checked_sub(1).map(|before| before.min(total - 1)),
            next: Some(at).filter(|next| *next < total),
            at: None,
        },
        _ => Targets {
            next: Some(0),
            ..none
        },
    }
}

/// The pager's view of the list and the selection.
struct Facts {
    list: List,
    ordered: bool,
    chosen: Option<String>,
    targets: Targets,
}

fn facts(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Option<Facts> {
    let state = entry_of(props)?;
    let list = list_of(controller, state)?;
    let chosen = chosen(controller, state);
    let found = chosen
        .as_deref()
        .and_then(|id| list.find(id))
        .map(|index| list.global(index));
    let remembered = controller
        .local(node, "at")
        .filter(|at| str_of(at, "id") == chosen.as_deref())
        .and_then(|at| at["position"].as_u64());
    let ordered = ordered(controller, env, &list);
    let targets = if ordered {
        targets(list.total, chosen.is_some(), found, remembered)
    } else {
        Targets {
            previous: None,
            next: None,
            at: None,
        }
    };
    Some(Facts {
        list,
        ordered,
        chosen,
        targets,
    })
}

/// The name a record is announced and asked about by.
fn name_of_record(controller: &Controller, list: &List, id: &str) -> String {
    let record = list
        .records
        .iter()
        .find(|record| str_of(record, "id") == Some(id));
    let schema =
        record_list::collection_of(&list.props).and_then(|name| controller.schema_of(name));
    record.map_or_else(String::new, |record| display_value(record, schema))
}

/// `kn.record-pager`'s model (`render-models/kn.record-pager.v1`).
pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let facts = facts(controller, node, props, env);
    let busy = controller.local(node, "turn").is_some_and(Value::is_object);
    let button = |key: &str, target: Option<u64>| {
        object([
            ("label", Value::from(message(env, key, &[]))),
            ("disabled", Value::Bool(busy || target.is_none())),
        ])
    };
    let targets = facts.as_ref().map(|facts| facts.targets);
    let mut model = object([
        (
            "previous",
            button(
                "blocks.recordPager.previous",
                targets.and_then(|targets| targets.previous),
            ),
        ),
        (
            "next",
            button(
                "blocks.recordPager.next",
                targets.and_then(|targets| targets.next),
            ),
        ),
        ("busy", Value::Bool(busy)),
        (
            "keys",
            object([("next", Value::from("j")), ("previous", Value::from("k"))]),
        ),
    ]);
    // Kn-dev spec p8/36 R25: the split list's bar also opens the record's own page.
    if node == split::PAGER {
        let page = controller.split_full_page(env);
        if !page.is_null() {
            model["fullPage"] = object([
                ("link", page),
                (
                    "label",
                    Value::from(message(env, "blocks.recordPager.fullPage", &[])),
                ),
            ]);
        }
    }
    let Some(facts) = facts else {
        return model;
    };
    if !facts.ordered {
        model["reason"] = Value::from(message(env, "blocks.recordPager.unordered", &[]));
        return model;
    }
    let total = ("total", Value::from(facts.list.total));
    let position = match facts.targets.at {
        Some(at) => message(
            env,
            "blocks.recordPager.position",
            &[("number", Value::from(at + 1)), total.clone()],
        ),
        None => message(
            env,
            "blocks.recordPager.positionGone",
            std::slice::from_ref(&total),
        ),
    };
    model["position"] = Value::from(position);
    // R13: said after a step, for the record it reached.
    if let (Some(at), Some(id)) = (facts.targets.at, facts.chosen.as_deref())
        && controller.local(node, "stepped").and_then(Value::as_str) == Some(id)
    {
        model["announce"] = Value::from(message(
            env,
            "blocks.recordPager.announce",
            &[
                ("number", Value::from(at + 1)),
                total,
                (
                    "name",
                    Value::from(name_of_record(controller, &facts.list, id)),
                ),
            ],
        ));
    }
    model
}

/// Writes the row at `index` of the list's page as the selection.
fn select_row(controller: &mut Controller, io: &mut Io, node: &str, state: &str, index: usize) {
    let Some(list) = list_of(controller, state) else {
        return;
    };
    let Some(id) = list.rows.get(index).cloned() else {
        return;
    };
    controller.set_local(io, node, "stepped", Value::from(id.as_str()));
    controller.set_local(
        io,
        node,
        "at",
        object([
            ("id", Value::from(id.as_str())),
            ("position", Value::from(list.global(index))),
        ]),
    );
    controller.write_state(io, state, Value::from(id));
}

/// Goes to `row` when the page holds it (the list may have been read again since the user stepped,
/// R14), else to `position` in the list's order: a write within the page, else a page turn (R6, R7).
pub(crate) fn go(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    position: u64,
    row: Option<&str>,
) {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    let Some(state) = entry_of(&props).map(str::to_owned) else {
        return;
    };
    let Some(list) = list_of(controller, &state) else {
        return;
    };
    if let Some(index) = row.and_then(|row| list.find(row)) {
        select_row(controller, io, node, &state, index);
        return;
    }
    let page = position / list.size + 1;
    #[allow(clippy::cast_possible_truncation)]
    let index = (position % list.size) as usize;
    if page == list.number {
        select_row(controller, io, node, &state, index);
        return;
    }
    controller.set_local(
        io,
        node,
        "turn",
        object([
            ("page", Value::from(page)),
            ("index", Value::from(index)),
            (
                "back",
                record_list::page_mark(controller, env, &list.node, &list.props),
            ),
        ]),
    );
    record_list::event(
        controller,
        io,
        env,
        &list.node,
        &list.props,
        "page",
        &object([("number", Value::from(page))]),
    );
}

/// Runs in every reconcile: a page turn selects its row once it arrived (R7), and the selection's
/// place is remembered while the page holds it (R9).
pub(crate) fn sync(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    let Some(state) = entry_of(&props).map(str::to_owned) else {
        return;
    };
    let turn = controller
        .local(node, "turn")
        .filter(|turn| turn.is_object())
        .cloned();
    let Some(list) = list_of(controller, &state) else {
        if turn.is_some() {
            controller.set_local(io, node, "turn", Value::Null);
        }
        return;
    };
    if let Some(turn) = turn {
        if controller.local(&list.node, "fetching") == Some(&Value::Bool(true)) {
            return;
        }
        controller.set_local(io, node, "turn", Value::Null);
        if controller
            .local(&list.node, "listStatus")
            .and_then(Value::as_str)
            != Some("ready")
        {
            record_list::page_restore(controller, io, env, &list.node, &list.props, &turn["back"]);
            return;
        }
        if list.rows.is_empty() {
            return;
        }
        let last = list.rows.len() - 1;
        // A page past the end moved to the last page: its last row.
        #[allow(clippy::cast_possible_truncation)]
        let index = if turn["page"].as_u64() == Some(list.number) {
            (turn["index"].as_u64().unwrap_or(0) as usize).min(last)
        } else {
            last
        };
        select_row(controller, io, node, &state, index);
        return;
    }
    if let Some(id) = chosen(controller, &state)
        && let Some(index) = list.find(&id)
    {
        controller.set_local(
            io,
            node,
            "at",
            object([
                ("id", Value::from(id)),
                ("position", Value::from(list.global(index))),
            ]),
        );
    }
}

/// `next` and `previous`; `true` when the pager took the event.
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
) -> bool {
    if name == "open" && node == split::PAGER {
        let page = controller.split_full_page(env);
        if let Some(route) = str_of(&page, "route") {
            let params = page["params"].as_object().cloned().unwrap_or_default();
            io.navigate(env.manifest, route, params, false);
        }
        return true;
    }
    if !matches!(name, "next" | "previous") {
        return false;
    }
    if controller.local(node, "turn").is_some_and(Value::is_object) {
        return true;
    }
    let Some(facts) = facts(controller, node, props, env) else {
        return true;
    };
    let target = if name == "next" {
        facts.targets.next
    } else {
        facts.targets.previous
    };
    let (Some(position), Some(state)) = (target, entry_of(props)) else {
        return true;
    };
    let asked = facts
        .chosen
        .as_deref()
        .map(|id| name_of_record(controller, &facts.list, id))
        .unwrap_or_default();
    if controller.selection_unsaved(state) {
        let row = (0..facts.list.rows.len())
            .find(|index| facts.list.global(*index) == position)
            .map(|index| facts.list.rows[index].clone());
        controller.ask_step(io, asked, state, node, (position, row));
    } else {
        go(controller, io, env, node, position, None);
    }
    true
}

/// Whether the view draws a pager: its writes read its list again (R16).
pub(crate) fn lists_of(controller: &Controller) -> Vec<(String, Map<String, Value>)> {
    let states: Vec<String> = controller
        .block_nodes()
        .iter()
        .filter(|node| controller.type_of(node) == Some(KEY))
        .filter_map(|node| {
            controller
                .block_props(node)
                .and_then(entry_of)
                .map(str::to_owned)
        })
        .collect();
    if states.is_empty() {
        return Vec::new();
    }
    controller
        .list_nodes()
        .into_iter()
        .filter(|(_, props)| {
            props
                .get("selectState")
                .and_then(Value::as_str)
                .is_some_and(|state| states.iter().any(|each| each == state))
        })
        .collect()
}

#[cfg(test)]
mod tests;
