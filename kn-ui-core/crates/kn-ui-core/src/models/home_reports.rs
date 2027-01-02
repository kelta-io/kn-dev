//! `kn.home-reports` (kn-dev spec p11/07 R9, R10): a person's own reports on Home, each a card with
//! a report session of its own (`report_block.rs`).
//!
//! The own setting `ui.home.reports` holds `{report: <id>, parameters}` entries, read when the block
//! starts; the titles are one read, and a report it does not name is one the person can no longer
//! open. A change is drawn at once and then applied to the value as it is stored ([`apply`]), so
//! what another tab stored meanwhile stays; one that fails reads the setting again. The report's own
//! page adds itself here with the values chosen there ([`add_page`]).

use std::cell::Cell;

use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::display::message;
use crate::io::{Io, Reply};
use crate::json::{canonical, empty_object, object, str_of};
use crate::models::own_setting::{self, Outcome};
use crate::models::record_list::link_with_query;
use crate::models::report_page::{self, REPORT_ROUTE, get};
use crate::models::{record_reports, report_block};
use crate::report::address_text;

pub(crate) const KEY: &str = "kn.home-reports";
const SETTING: &str = "ui.home.reports";
const MAX_SETTING: &str = "ui.home.max-reports";
const DEFAULT_MAX: u64 = 6;
/// The most the setting's schema stores.
const STORED_MAX: usize = 20;
const PREFIX: &str = "home";
const SOURCE: &str = "source";
const TITLES: &str = "titles";
const SEARCH: &str = "search";
const REPORTS: &str = "/api/reports";
/// What the picker lists at a time.
const LISTED: &str = "50";
const PAUSE_MS: u64 = 300;

fn say(env: &Env<'_>, key: &str, values: &[(&str, Value)]) -> String {
    message(env, &format!("blocks.homeReports.{key}"), values)
}

/// How many Home draws and adds.
fn max_of(env: &Env<'_>) -> usize {
    env.setting(MAX_SETTING)
        .and_then(Value::as_u64)
        .and_then(|max| usize::try_from(max).ok())
        .filter(|max| (1..=STORED_MAX).contains(max))
        .unwrap_or(usize::try_from(DEFAULT_MAX).unwrap_or(STORED_MAX))
}

/// The stored entries: anything malformed and every second of the same are left out.
fn entries_of(value: &Value) -> Vec<Value> {
    let mut entries: Vec<Value> = Vec::new();
    for item in value.as_array().into_iter().flatten() {
        let Some(report) = str_of(item, "report").filter(|id| !id.is_empty()) else {
            continue;
        };
        let entry = entry_of(report, &item["parameters"]);
        if !entries.contains(&entry) {
            entries.push(entry);
        }
    }
    entries
}

fn entry_of(report: &str, parameters: &Value) -> Value {
    let parameters = if parameters.is_object() {
        parameters.clone()
    } else {
        empty_object()
    };
    object([("report", Value::from(report)), ("parameters", parameters)])
}

// ---- changes ----

/// `value` after one change: `{add: entry}`, `{remove: key}` or `{move: key, by}`.
fn apply(entries: &mut Vec<Value>, change: &Value, max: usize) {
    let at = |entries: &[Value], key: &Value| {
        entries
            .iter()
            .position(|entry| key == canonical(entry).as_str())
    };
    if let Some(entry) = change.get("add") {
        if entries.len() < max && !entries.contains(entry) {
            entries.push(entry.clone());
        }
    } else if let Some(key) = change.get("remove") {
        entries.retain(|entry| key != canonical(entry).as_str());
    } else if let Some(from) = at(entries, &change["move"]) {
        let to = if change["by"] == 1 {
            from + 1
        } else {
            from.wrapping_sub(1)
        };
        if to < entries.len() {
            entries.swap(from, to);
        }
    }
}

fn changes(controller: &Controller, node: &str) -> Vec<Value> {
    controller
        .local(node, "changes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn shown(controller: &Controller, node: &str) -> Vec<Value> {
    controller
        .local(node, "entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Draws the change and writes it.
fn change(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, change: Value) {
    let mut entries = shown(controller, node);
    apply(&mut entries, &change, max_of(env));
    controller.set_local(io, node, "entries", Value::Array(entries));
    controller.set_local(io, node, "problem", Value::Null);
    let mut queue = changes(controller, node);
    queue.push(change);
    controller.set_local(io, node, "changes", Value::Array(queue));
    if controller.local(node, "writing") != Some(&Value::Bool(true)) {
        write(controller, io, env, node);
    }
}

fn write(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    controller.set_local(io, node, "writing", Value::Bool(true));
    if !own_setting::start(controller, io, node, PREFIX, SETTING) {
        settled(controller, io, env, node, &Outcome::Failed);
    }
}

fn settled(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, outcome: &Outcome) {
    match outcome {
        Outcome::Running => {}
        Outcome::Stored(stored) => {
            let sent = controller
                .local(node, "sent")
                .and_then(Value::as_u64)
                .and_then(|sent| usize::try_from(sent).ok())
                .unwrap_or(0);
            let mut done = changes(controller, node);
            let rest = done.split_off(sent);
            let more = !rest.is_empty();
            // Another window filled Home in the meantime: what was drawn here is not stored.
            let lost = !more && lost_one(&done, stored);
            controller.set_local(io, node, "changes", Value::Array(rest));
            controller.set_local(io, node, "writing", Value::Bool(more));
            if more {
                write(controller, io, env, node);
            } else if lost {
                announce(controller, io, node, String::new());
                let max = [("max", Value::from(max_of(env)))];
                let text = Value::from(say(env, "full", &max));
                controller.set_local(io, node, "problem", text);
                read(controller, io, node);
            }
        }
        Outcome::Failed => {
            controller.set_local(io, node, "changes", Value::Null);
            controller.set_local(io, node, "writing", Value::Bool(false));
            announce(controller, io, node, String::new());
            let text = Value::from(say(env, "saveFailed", &[]));
            controller.set_local(io, node, "problem", text);
            read(controller, io, node);
        }
    }
}

/// Whether the last of `changes` adds a report that `stored` does not hold.
fn lost_one(changes: &[Value], stored: &Value) -> bool {
    let added = changes.last().and_then(|change| change.get("add"));
    added.is_some_and(|entry| !entries_of(stored).contains(entry))
}

fn announce(controller: &mut Controller, io: &mut Io, node: &str, text: String) {
    controller.set_local(io, node, "said", Value::from(text));
}

// ---- reads ----

fn read(controller: &mut Controller, io: &mut Io, node: &str) -> bool {
    let request = get("/api/me/setting-values", &[("filter[key]", SETTING)]);
    controller.block_http(io, node, SOURCE, request)
}

pub(crate) fn start(controller: &mut Controller, io: &mut Io, node: &str) {
    // A portal user opens no workspace report (R3).
    let status = if controller.area == "portal" {
        "hidden"
    } else if read(controller, io, node) {
        "loading"
    } else {
        "error"
    };
    controller.set_local(io, node, "status", Value::from(status));
}

/// The titles of every stored entry, so one that moves up when another goes has its own.
fn read_titles(controller: &mut Controller, io: &mut Io, node: &str) {
    let mut ids: Vec<String> = Vec::new();
    for entry in shown(controller, node) {
        let id = str_of(&entry, "report").unwrap_or_default().to_owned();
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let status = if ids.is_empty() {
        "ready"
    } else {
        let size = ids.len().to_string();
        let ids = ids.join(",");
        let request = get(
            REPORTS,
            &[
                ("filter[id][in]", ids.as_str()),
                ("fields[reports]", "displayName"),
                ("page[size]", size.as_str()),
            ],
        );
        if controller.block_http(io, node, TITLES, request) {
            "loading"
        } else {
            "error"
        }
    };
    controller.set_local(io, node, "status", Value::from(status));
}

pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    let rows = reply
        .ok_body()
        .and_then(|body| body["data"].as_array())
        .cloned();
    if own_setting::owns(PREFIX, step) {
        let queue = changes(controller, node);
        let max = max_of(env);
        // A read turns into the write of all that waits now.
        if step.ends_with("read") {
            controller.set_local(io, node, "sent", Value::from(queue.len()));
        }
        let outcome = own_setting::answered(
            controller,
            io,
            node,
            PREFIX,
            SETTING,
            step,
            reply,
            &|stored| {
                let mut entries = entries_of(stored);
                for change in &queue {
                    apply(&mut entries, change, max);
                }
                Value::Array(entries)
            },
        );
        settled(controller, io, env, node, &outcome);
        return;
    }
    match step {
        SOURCE => match rows {
            Some(rows) => {
                let stored = rows
                    .iter()
                    .find(|row| row["attributes"]["key"] == SETTING)
                    .map_or(Value::Null, |row| row["attributes"]["value"].clone());
                controller.set_local(io, node, "entries", Value::Array(entries_of(&stored)));
                read_titles(controller, io, node);
            }
            None => {
                let hidden = matches!(reply.error_status(), Some(403 | 404));
                let status = Value::from(if hidden { "hidden" } else { "error" });
                controller.set_local(io, node, "status", status);
            }
        },
        TITLES => {
            let Some(rows) = rows else {
                controller.set_local(io, node, "status", Value::from("error"));
                return;
            };
            let titles = rows
                .iter()
                .filter_map(|row| {
                    let title = row["attributes"]["displayName"].clone();
                    Some((str_of(row, "id")?.to_owned(), title))
                })
                .collect();
            controller.set_local(io, node, "titles", Value::Object(titles));
            controller.set_local(io, node, "status", Value::from("ready"));
        }
        SEARCH => {
            let Some(mut picker) = picker(controller, node) else {
                return;
            };
            picker["status"] = Value::from(if rows.is_some() { "ready" } else { "error" });
            picker["rows"] = Value::Array(rows.unwrap_or_default());
            controller.set_local(io, node, "picker", picker);
        }
        _ => {}
    }
}

// ---- the list to add from ----

fn picker(controller: &Controller, node: &str) -> Option<Value> {
    controller
        .local(node, "picker")
        .filter(|picker| picker.is_object())
        .cloned()
}

fn search(controller: &mut Controller, io: &mut Io, node: &str) {
    let Some(picker) = picker(controller, node) else {
        return;
    };
    let text = str_of(&picker, "text")
        .unwrap_or_default()
        .trim()
        .to_owned();
    let mut query = vec![("sort", "displayName"), ("page[size]", LISTED)];
    if !text.is_empty() {
        query.push(("filter[displayName][icontains]", text.as_str()));
    }
    if !controller.block_http(io, node, SEARCH, get(REPORTS, &query)) {
        let mut picker = picker;
        picker["status"] = Value::from("error");
        controller.set_local(io, node, "picker", picker);
    }
}

pub(crate) fn fired(controller: &mut Controller, io: &mut Io, node: &str) {
    search(controller, io, node);
}

// ---- events ----

fn title_of(controller: &Controller, node: &str, entry: &Value) -> Option<Value> {
    controller
        .local(node, "titles")?
        .get(str_of(entry, "report")?)
        .cloned()
}

fn menu(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    action: &str,
) {
    let entries = shown(controller, node);
    let Some(at) = entries.iter().position(|entry| canonical(entry) == key) else {
        return;
    };
    let name = title_of(controller, node, &entries[at])
        .unwrap_or_else(|| Value::from(say(env, "gone", &[])));
    let key_value = || Value::from(key);
    match action {
        "refresh" => {
            let mut fresh = controller
                .local(node, "fresh")
                .cloned()
                .unwrap_or_else(empty_object);
            fresh[key] = Value::from(fresh[key].as_u64().unwrap_or(0) + 1);
            controller.set_local(io, node, "fresh", fresh);
        }
        "remove" if !env.read_only => {
            change(controller, io, env, node, object([("remove", key_value())]));
            announce(controller, io, node, say(env, "removed", &[("name", name)]));
        }
        "moveUp" | "moveDown" if !env.read_only => {
            let down = action == "moveDown";
            let count = entries.len().min(max_of(env));
            let place = if down { at + 2 } else { at };
            if !(1..=count).contains(&place) {
                return;
            }
            let by = Value::from(if down { 1 } else { -1 });
            change(
                controller,
                io,
                env,
                node,
                object([("move", key_value()), ("by", by)]),
            );
            let words = [
                ("name", name),
                ("place", Value::from(place)),
                ("count", Value::from(count)),
            ];
            announce(controller, io, node, say(env, "moved", &words));
        }
        _ => {}
    }
}

pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    name: &str,
    payload: &Value,
) -> bool {
    let key = str_of(payload, "key").unwrap_or_default();
    match name {
        "menu" => {
            let action = str_of(payload, "action").unwrap_or_default();
            menu(controller, io, env, node, key, action);
        }
        "add" if !env.read_only && shown(controller, node).len() < max_of(env) => {
            let picker = object([
                ("text", Value::from("")),
                ("status", Value::from("loading")),
                ("rows", Value::Array(Vec::new())),
            ]);
            controller.set_local(io, node, "picker", picker);
            search(controller, io, node);
        }
        "close" => {
            controller.block_cancel(io, node, SEARCH);
            controller.set_local(io, node, "picker", Value::Null);
        }
        "search" => {
            if let Some(mut picker) = picker(controller, node) {
                picker["text"] = payload["text"].clone();
                picker["status"] = Value::from("loading");
                controller.set_local(io, node, "picker", picker);
                controller.block_timer(io, node, SEARCH, PAUSE_MS);
            }
        }
        "choose" => {
            let Some(row) = picker(controller, node).and_then(|picker| {
                let rows = picker["rows"].as_array()?;
                rows.iter().find(|row| row["id"] == key).cloned()
            }) else {
                return true;
            };
            let title = row["attributes"]["displayName"].clone();
            let mut titles = controller
                .local(node, "titles")
                .cloned()
                .unwrap_or_else(empty_object);
            titles[key] = title.clone();
            controller.set_local(io, node, "titles", titles);
            controller.set_local(io, node, "picker", Value::Null);
            let entry = entry_of(key, &Value::Null);
            change(controller, io, env, node, object([("add", entry)]));
            announce(controller, io, node, say(env, "added", &[("name", title)]));
        }
        _ => return false,
    }
    true
}

// ---- the model ----

fn card(
    controller: &Controller,
    node: &str,
    entry: &Value,
    (at, count): (usize, usize),
    env: &Env<'_>,
) -> Value {
    let key = canonical(entry);
    let report = str_of(entry, "report").unwrap_or_default();
    let title = title_of(controller, node, entry);
    let gone = title.is_none();
    let item = |action: &str| {
        object([
            ("key", Value::from(action)),
            ("label", Value::from(say(env, action, &[]))),
        ])
    };
    let mut menu = Vec::new();
    if !gone {
        let query = entry["parameters"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, value)| {
                let text = address_text(value);
                (format!("p.{name}"), Value::from(text))
            })
            .collect();
        let link = link_with_query(
            env,
            Some(REPORT_ROUTE),
            Map::from_iter([("id".to_owned(), Value::from(report))]),
            query,
        );
        if link.is_object() {
            let mut open = item("open");
            open["link"] = link;
            menu.push(open);
        }
        menu.push(item("refresh"));
    }
    if !env.read_only {
        if !gone && at > 0 {
            menu.push(item("moveUp"));
        }
        if !gone && at + 1 < count {
            menu.push(item("moveDown"));
        }
        menu.push(item("remove"));
    }
    let fresh = controller
        .local(node, "fresh")
        .and_then(|fresh| fresh[key.as_str()].as_u64())
        .unwrap_or(0);
    let target = if gone {
        Value::Null
    } else {
        let parameters = entry["parameters"].as_object().cloned().unwrap_or_default();
        let mut target = report_block::target(report, parameters);
        target["reportPage"]["embed"]["compact"] = Value::Bool(true);
        if fresh > 0
            && let Some(embed) = target["reportPage"]["embed"].as_object_mut()
        {
            // Refresh takes no kept result (R5).
            embed.remove("maxAgeSeconds");
        }
        target
    };
    let title = title.unwrap_or_else(|| Value::from(say(env, "gone", &[])));
    object([
        ("key", Value::from(key)),
        ("gone", Value::Bool(gone)),
        (
            "menuLabel",
            Value::from(say(env, "menu", &[("name", title.clone())])),
        ),
        ("title", title),
        ("target", target),
        ("generation", Value::from(fresh)),
        ("menu", Value::Array(menu)),
    ])
}

fn picker_model(controller: &Controller, node: &str, env: &Env<'_>) -> Value {
    let Some(picker) = picker(controller, node) else {
        return Value::Null;
    };
    let entries = shown(controller, node);
    let items: Vec<Value> = picker["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| {
            let id = str_of(row, "id").unwrap_or_default();
            !entries.contains(&entry_of(id, &Value::Null))
        })
        .map(|row| {
            object([
                ("key", row["id"].clone()),
                ("label", row["attributes"]["displayName"].clone()),
                ("owner", record_reports::owner(row, env)),
            ])
        })
        .collect();
    let blank = str_of(&picker, "text").is_none_or(|text| text.trim().is_empty());
    let said = match str_of(&picker, "status") {
        Some("error") => Value::from(say(env, "searchFailed", &[])),
        Some("ready") if items.is_empty() => {
            Value::from(say(env, if blank { "none" } else { "noMatch" }, &[]))
        }
        _ => Value::Null,
    };
    object([
        ("title", Value::from(say(env, "add", &[]))),
        ("label", Value::from(say(env, "search", &[]))),
        ("text", picker["text"].clone()),
        ("status", picker["status"].clone()),
        ("message", said),
        ("items", Value::Array(items)),
    ])
}

pub(crate) fn model(controller: &Controller, node: &str, env: &Env<'_>) -> Value {
    let status = controller
        .local(node, "status")
        .cloned()
        .unwrap_or_else(|| Value::from("loading"));
    let mut model = object([("status", status.clone())]);
    if status == "hidden" {
        return model;
    }
    model["title"] = Value::from(say(env, "title", &[]));
    if status == "error" {
        model["errorText"] = Value::from(say(env, "failed", &[]));
        model["retryLabel"] = Value::from(message(env, "blocks.report.again", &[]));
        return model;
    }
    if status != "ready" {
        return model;
    }
    let max = max_of(env);
    let entries = shown(controller, node);
    let count = entries.len().min(max);
    model["cards"] = entries
        .iter()
        .take(max)
        .enumerate()
        .map(|(at, entry)| card(controller, node, entry, (at, count), env))
        .collect();
    let full = entries.len() >= max;
    model["add"] = if env.read_only {
        Value::Null
    } else {
        object([
            ("label", Value::from(say(env, "add", &[]))),
            (
                "disabled",
                if full {
                    Value::from(say(env, "full", &[("max", Value::from(max))]))
                } else {
                    Value::Null
                },
            ),
        ])
    };
    model["picker"] = picker_model(controller, node, env);
    let local = |name: &str| {
        controller
            .local(node, name)
            .and_then(Value::as_str)
            .map(Value::from)
    };
    model["problem"] = local("problem").unwrap_or(Value::Null);
    model["said"] = local("said").unwrap_or_else(|| Value::from(""));
    model
}

// ---- "Add to Home" on the report's own page ----

/// Whether the page offers it: a saved report's own page, of a person whose Home draws them (R10).
pub(crate) fn adds(controller: &Controller, env: &Env<'_>) -> bool {
    let options = controller
        .report
        .as_ref()
        .and_then(|it| it.options.as_ref());
    !env.read_only
        && controller.area != "portal"
        && options.is_some_and(|options| options["home"] == true)
}

/// Adds the report with the values now chosen.
pub(crate) fn add_page(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    // The one before is still being written: a second would cancel it, or write over it.
    if controller.block_busy_prefix(node, PREFIX) {
        return;
    }
    let values = report_page::wanted(controller, env).unwrap_or_else(|_| {
        controller
            .report
            .as_ref()
            .map(|report| report.shown.clone())
            .unwrap_or_default()
    });
    let entry = entry_of(&report_page::report_id(controller), &Value::Object(values));
    controller.set_local(io, node, "homeEntry", entry);
    controller.set_local(io, node, "homeSaid", Value::Null);
    if !own_setting::start(controller, io, node, PREFIX, SETTING) {
        report_page::failed(controller, io, env, "blocks.report.notice.homeFailed");
    }
}

pub(crate) fn page_owns(step: &str) -> bool {
    own_setting::owns(PREFIX, step)
}

pub(crate) fn page_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    let entry = controller
        .local(node, "homeEntry")
        .cloned()
        .unwrap_or(Value::Null);
    let max = max_of(env);
    let why = Cell::new("homeAdded");
    let outcome = own_setting::answered_if(
        controller,
        io,
        node,
        PREFIX,
        SETTING,
        step,
        reply,
        &|stored| {
            let mut entries = entries_of(stored);
            if entries.contains(&entry) {
                why.set("homeThere");
                return None;
            }
            if entries.len() >= max {
                why.set("homeFull");
                return None;
            }
            entries.push(entry.clone());
            Some(Value::Array(entries))
        },
    );
    let key = match outcome {
        Outcome::Running => return,
        Outcome::Failed => {
            report_page::failed(controller, io, env, "blocks.report.notice.homeFailed");
            return;
        }
        Outcome::Stored(_) => why.get(),
    };
    let tone = if key == "homeAdded" {
        "success"
    } else {
        "info"
    };
    let text = message(
        env,
        &format!("blocks.report.notice.{key}"),
        &[("max", Value::from(max))],
    );
    report_page::notice(
        controller,
        io,
        "action",
        Some((tone, text, None)),
        report_page::dismiss(env),
    );
}

#[cfg(test)]
#[path = "home_reports_tests.rs"]
mod tests;
