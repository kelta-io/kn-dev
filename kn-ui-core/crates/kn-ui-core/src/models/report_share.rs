//! The Share dialog of a report (kn-dev spec p11/02 R40): "Only me", "People I choose" or
//! "Everyone in this workspace". Every change saves at once; one that takes something from others
//! is asked first. Kept on the page node as `share` (`{status, mode, people, busy, text, found,
//! error, confirm}`); the figures of the page do not change.

use serde_json::Value;

use crate::controller::{Controller, Env, encode_component};
use crate::display::message;
use crate::io::{Io, Reply};
use crate::json::{empty_object, object, str_of};
use crate::models::report_page::{
    code_of, delete, get, linkage, patch, reread, suggestion, transfer, transfer_warnings, write,
};
use crate::report::ReportState;

const SHARES: &str = "/api/report-shares";
const GRANTEES: &str = "/api/report-grantees";
/// The pause between a keystroke and the search.
const PAUSE_MS: u64 = 250;
/// The search's shortest text (R18).
const SEARCH_MIN: usize = 2;
const SEARCH_MAX: usize = 100;

fn kept(controller: &Controller, node: &str) -> Option<Value> {
    controller
        .local(node, "share")
        .filter(|share| share.is_object())
        .cloned()
}

fn keep(controller: &mut Controller, io: &mut Io, node: &str, share: Value) {
    controller.set_local(io, node, "share", share);
}

pub(crate) fn is_open(controller: &Controller, node: &str) -> bool {
    controller
        .local(node, "share")
        .is_some_and(Value::is_object)
}

fn list_of<'a>(share: &'a Value, name: &str) -> &'a [Value] {
    share[name].as_array().map_or(&[], Vec::as_slice)
}

pub(crate) fn open(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    let share = object([
        ("status", Value::from("loading")),
        ("mode", Value::from("private")),
        ("people", Value::Array(Vec::new())),
        ("busy", Value::Array(Vec::new())),
        ("text", Value::from("")),
    ]);
    keep(controller, io, node, share);
    read(controller, io, env, node);
}

fn read(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    let id = controller
        .report
        .as_ref()
        .map(|report| report.id.clone())
        .unwrap_or_default();
    let request = get(
        SHARES,
        &[("filter[report][eq]", id.as_str()), ("page[size]", "200")],
    );
    if !controller.block_http(io, node, "share-list", request) {
        fail(
            controller,
            io,
            env,
            node,
            "blocks.report.share.failed",
            true,
        );
    }
}

fn fail(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    whole: bool,
) {
    if let Some(mut share) = kept(controller, node) {
        share["error"] = Value::from(message(env, key, &[]));
        if whole {
            share["status"] = Value::from("error");
        }
        if share["confirm"].is_object() {
            share["confirm"]["status"] = Value::from("ready");
        }
        keep(controller, io, node, share);
    }
}

fn close(controller: &mut Controller, io: &mut Io, node: &str) {
    for step in ["share-list", "share-pause", "share-find", "share-plan"] {
        controller.block_cancel(io, node, step);
    }
    // Saves already sent go on: each was the reader's own choice.
    controller.set_local(io, node, "share", Value::Null);
    reread(controller, io);
}

// ---- the search (R18) ----

pub(crate) fn find(controller: &mut Controller, io: &mut Io, node: &str) {
    let Some(mut share) = kept(controller, node) else {
        return;
    };
    let text = str_of(&share, "text").unwrap_or_default().trim().to_owned();
    share["found"] = object([("status", Value::from("loading"))]);
    keep(controller, io, node, share);
    let request = get(GRANTEES, &[("filter[q]", text.as_str())]);
    controller.block_http(io, node, "share-find", request);
}

fn search(controller: &mut Controller, io: &mut Io, node: &str, mut share: Value, text: &str) {
    let text: String = text.chars().take(SEARCH_MAX).collect();
    let long = text.trim().chars().count() >= SEARCH_MIN;
    share["text"] = Value::from(text);
    share["found"] = Value::Null;
    keep(controller, io, node, share);
    controller.block_cancel(io, node, "share-find");
    if long {
        controller.block_timer(io, node, "share-pause", PAUSE_MS);
    } else {
        controller.block_cancel(io, node, "share-pause");
    }
}

// ---- events ----

fn person_path(id: &str) -> String {
    format!("{SHARES}/{}", encode_component(id))
}

fn busy(share: &mut Value, id: &str, on: bool) {
    let mut all: Vec<Value> = list_of(share, "busy")
        .iter()
        .filter(|each| *each != id)
        .cloned()
        .collect();
    if on {
        all.push(Value::from(id));
    }
    share["busy"] = Value::Array(all);
}

pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    name: &str,
    payload: &Value,
) {
    let Some(mut share) = kept(controller, node) else {
        return;
    };
    let id = str_of(payload, "id").unwrap_or_default().to_owned();
    match name {
        "close" => {
            close(controller, io, node);
            return;
        }
        _ if str_of(&share, "status") != Some("ready") => return,
        _ => {}
    }
    share["error"] = Value::Null;
    match name {
        "mode" => choose(
            controller,
            io,
            env,
            node,
            share,
            str_of(payload, "key").unwrap_or_default(),
        ),
        "cancel" => {
            controller.block_cancel(io, node, "share-plan");
            share["confirm"] = Value::Null;
            keep(controller, io, node, share);
        }
        "submit" => confirm(controller, io, env, node, share),
        "search" => {
            let text = str_of(payload, "text").unwrap_or_default();
            search(controller, io, node, share, text);
        }
        "add" => add(controller, io, env, node, share, &id),
        "access" => {
            let access = str_of(payload, "access").unwrap_or_default();
            let known = list_of(&share, "people")
                .iter()
                .any(|person| str_of(person, "id") == Some(&id));
            if !known || !matches!(access, "open" | "edit") {
                return;
            }
            let request = write(
                "PATCH",
                &person_path(&id),
                "report-shares",
                Some(&id),
                object([("access", Value::from(access))]),
                empty_object(),
            );
            busy(&mut share, &id, true);
            keep(controller, io, node, share);
            controller.block_http(io, node, &format!("share-access-{id}"), request);
        }
        "remove" => {
            let known = list_of(&share, "people")
                .iter()
                .any(|person| str_of(person, "id") == Some(&id));
            if known {
                busy(&mut share, &id, true);
                keep(controller, io, node, share);
                remove(controller, io, node, &id);
            }
        }
        _ => {}
    }
}

fn remove(controller: &mut Controller, io: &mut Io, node: &str, id: &str) {
    let request = delete(&person_path(id));
    controller.block_http(io, node, &format!("share-remove-{id}"), request);
}

fn choose(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    mut share: Value,
    key: &str,
) {
    controller.block_cancel(io, node, "share-plan");
    share["confirm"] = Value::Null;
    match key {
        "people" => share["mode"] = Value::from("people"),
        "private" if list_of(&share, "people").is_empty() => {
            share["mode"] = Value::from("private");
        }
        "private" => {
            let text = message(
                env,
                "blocks.report.share.removeAll",
                &[("count", Value::from(list_of(&share, "people").len()))],
            );
            share["confirm"] = object([
                ("kind", Value::from("private")),
                ("status", Value::from("ready")),
                ("text", Value::Array(vec![Value::from(text)])),
                ("warnings", Value::Array(Vec::new())),
            ]);
        }
        "everyone"
            if controller
                .report
                .as_ref()
                .is_some_and(|report| report.may("publish")) =>
        {
            let text = message(env, "blocks.report.share.publishText", &[]);
            share["confirm"] = object([
                ("kind", Value::from("everyone")),
                ("status", Value::from("loading")),
                ("text", Value::Array(vec![Value::from(text)])),
                ("warnings", Value::Array(Vec::new())),
            ]);
            keep(controller, io, node, share);
            let plan = transfer(controller, "workspace", true);
            controller.block_http(io, node, "share-plan", plan);
            return;
        }
        _ => return,
    }
    keep(controller, io, node, share);
}

fn confirm(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, mut share: Value) {
    if str_of(&share["confirm"], "status") != Some("ready") {
        return;
    }
    if str_of(&share["confirm"], "kind") == Some("private") {
        let people: Vec<String> = list_of(&share, "people")
            .iter()
            .filter_map(|person| str_of(person, "id").map(str::to_owned))
            .collect();
        share["confirm"] = Value::Null;
        share["mode"] = Value::from("private");
        share["busy"] = Value::from(people.clone());
        keep(controller, io, node, share);
        for id in people {
            remove(controller, io, node, &id);
        }
        return;
    }
    share["confirm"]["status"] = Value::from("saving");
    let request = match share["confirm"]["name"].as_str() {
        Some(name) => patch(
            controller,
            object([("name", Value::from(name))]),
            empty_object(),
        ),
        None => transfer(controller, "workspace", false),
    };
    let step = if share["confirm"]["name"].is_string() {
        "share-name"
    } else {
        "share-publish"
    };
    keep(controller, io, node, share);
    if !controller.block_http(io, node, step, request) {
        fail(
            controller,
            io,
            env,
            node,
            "blocks.report.dialog.failed",
            false,
        );
    }
}

/// The relationship and the type of a grantee's kind.
fn grantee(kind: &str) -> Option<(&'static str, &'static str)> {
    match kind {
        "user" => Some(("user", "users")),
        "profile" => Some(("profile", "profiles")),
        "orgNode" => Some(("orgNode", "org-nodes")),
        _ => None,
    }
}

fn add(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    mut share: Value,
    id: &str,
) {
    let found = list_of(&share["found"], "results")
        .iter()
        .find(|found| str_of(found, "id") == Some(id))
        .cloned();
    let Some(found) = found.filter(|_| !has(&share, id)) else {
        return;
    };
    let Some((name, kind)) = str_of(&found, "kind").and_then(grantee) else {
        return;
    };
    let mut attributes = object([("access", Value::from("open"))]);
    if name == "orgNode" {
        // A place stands for the people below it too, and the row says so.
        attributes["includeBelow"] = Value::Bool(true);
    }
    let report = controller
        .report
        .as_ref()
        .map(|report| report.id.clone())
        .unwrap_or_default();
    let mut relationships = object([("report", linkage("reports", &report))]);
    relationships[name] = linkage(kind, id);
    let request = write(
        "POST",
        SHARES,
        "report-shares",
        None,
        attributes,
        relationships,
    );
    share["mode"] = Value::from("people");
    busy(&mut share, id, true);
    keep(controller, io, node, share);
    if !controller.block_http(io, node, &format!("share-add-{id}"), request) {
        fail(
            controller,
            io,
            env,
            node,
            "blocks.report.share.saveFailed",
            false,
        );
    }
}

/// Whether the one with grantee id `id` is in the list or on its way there.
fn has(share: &Value, id: &str) -> bool {
    list_of(share, "busy").iter().any(|each| each == id)
        || list_of(share, "people")
            .iter()
            .any(|person| str_of(person, "grantee") == Some(id))
}

// ---- answers ----

/// A row of `report-shares` as the dialog keeps it. `found` fills the name of one just added.
fn person(row: &Value, found: Option<&Value>) -> Option<Value> {
    let (kind, grantee) = ["user", "profile", "orgNode"]
        .into_iter()
        .find_map(|name| {
            let id = str_of(&row["relationships"][name]["data"], "id")?;
            Some((name, id))
        })?;
    let attributes = &row["attributes"];
    let from = |own: &str, other: &str| {
        str_of(attributes, own)
            .or_else(|| found.and_then(|found| str_of(found, other)))
            .map_or(Value::Null, Value::from)
    };
    Some(object([
        ("id", Value::from(str_of(row, "id")?)),
        ("grantee", Value::from(grantee)),
        ("kind", Value::from(kind)),
        ("name", from("granteeName", "name")),
        ("email", from("granteeEmail", "email")),
        (
            "access",
            Value::from(str_of(attributes, "access").unwrap_or("open")),
        ),
        ("below", Value::Bool(attributes["includeBelow"] == true)),
    ]))
}

pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    let Some(mut share) = kept(controller, node) else {
        return;
    };
    let ok = reply.ok_body();
    match step {
        "share-list" => {
            let Some(rows) = ok.and_then(|body| body["data"].as_array()) else {
                fail(
                    controller,
                    io,
                    env,
                    node,
                    "blocks.report.share.failed",
                    true,
                );
                return;
            };
            let people: Vec<Value> = rows.iter().filter_map(|row| person(row, None)).collect();
            if !people.is_empty() {
                share["mode"] = Value::from("people");
            }
            share["people"] = Value::Array(people);
            share["status"] = Value::from("ready");
        }
        "share-find" => {
            share["found"] = match ok.and_then(|body| body["data"].as_array()) {
                Some(rows) => object([
                    ("status", Value::from("ready")),
                    (
                        "results",
                        Value::Array(
                            rows.iter()
                                .map(|row| {
                                    let mut found = row["attributes"].clone();
                                    found["id"] = row["id"].clone();
                                    found
                                })
                                .collect(),
                        ),
                    ),
                ]),
                None => object([("status", Value::from("error"))]),
            };
        }
        "share-plan" | "share-publish" | "share-name" => {
            if !share["confirm"].is_object() {
                return;
            }
            if let Some(name) = suggestion(reply) {
                share["confirm"]["status"] = Value::from("ready");
                share["confirm"]["warnings"] = Value::Array(vec![Value::from(message(
                    env,
                    "blocks.report.dialog.nameTaken",
                    &[("name", Value::from(name.as_str()))],
                ))]);
                share["confirm"]["name"] = Value::from(name);
            } else if let Some(body) = ok {
                match step {
                    "share-plan" => {
                        share["confirm"]["status"] = Value::from("ready");
                        share["confirm"]["warnings"] = Value::Array(transfer_warnings(body, env));
                    }
                    "share-name" => {
                        // The key is free now: what the transfer would do, asked again.
                        choose(controller, io, env, node, share, "everyone");
                        return;
                    }
                    _ => {
                        close(controller, io, node);
                        return;
                    }
                }
            } else {
                if step == "share-plan" {
                    share["confirm"] = Value::Null;
                    keep(controller, io, node, share);
                }
                fail(
                    controller,
                    io,
                    env,
                    node,
                    "blocks.report.dialog.failed",
                    false,
                );
                return;
            }
        }
        _ => {
            let Some((what, id)) = step
                .strip_prefix("share-")
                .and_then(|rest| rest.split_once('-'))
            else {
                return;
            };
            busy(&mut share, id, false);
            let mut people = list_of(&share, "people").to_vec();
            let at = people.iter().position(|one| str_of(one, "id") == Some(id));
            match (what, ok, at) {
                ("add", Some(body), _) => {
                    let found = list_of(&share["found"], "results")
                        .iter()
                        .find(|found| str_of(found, "id") == Some(id))
                        .cloned();
                    people.extend(person(&body["data"], found.as_ref()));
                }
                ("access", Some(body), Some(at)) => {
                    people[at]["access"] = body["data"]["attributes"]["access"].clone();
                }
                ("remove", Some(_), Some(at)) => {
                    people.remove(at);
                }
                // Someone else removed it already: gone is what was asked for.
                ("remove", None, Some(at)) if reply.error_status() == Some(404) => {
                    people.remove(at);
                }
                _ => {
                    let key = match (code_of(reply), what) {
                        (Some("QUOTA_EXCEEDED"), _) => "blocks.report.share.tooMany",
                        (Some("UNIQUE_VIOLATION"), _) => "blocks.report.share.already",
                        (_, "add") if reply.error_status() == Some(400) => {
                            "blocks.report.share.notHere"
                        }
                        _ => "blocks.report.share.saveFailed",
                    };
                    keep(controller, io, node, share);
                    fail(controller, io, env, node, key, false);
                    return;
                }
            }
            share["people"] = Value::Array(people);
        }
    }
    keep(controller, io, node, share);
}

// ---- the model ----

fn detail(one: &Value, below: bool, env: &Env<'_>) -> String {
    let key = match str_of(one, "kind") {
        Some("user") => {
            if let Some(email) = str_of(one, "email") {
                return email.to_owned();
            }
            "blocks.report.share.kind.user"
        }
        Some("profile") => "blocks.report.share.kind.profile",
        _ if below => "blocks.report.share.kind.orgNodeBelow",
        _ => "blocks.report.share.kind.orgNode",
    };
    message(env, key, &[])
}

fn name_of(one: &Value, env: &Env<'_>) -> String {
    str_of(one, "name").map_or_else(
        || message(env, "blocks.reference.unavailable", &[]),
        str::to_owned,
    )
}

pub(crate) fn model(
    controller: &Controller,
    node: &str,
    report: &ReportState,
    env: &Env<'_>,
) -> Value {
    let Some(share) = kept(controller, node) else {
        return Value::Null;
    };
    let say = |key: &str| Value::from(message(env, &format!("blocks.report.share.{key}"), &[]));
    let mode = str_of(&share, "mode").unwrap_or("private");
    let access = |key: &str| message(env, &format!("blocks.report.share.access.{key}"), &[]);
    let modes = [
        ("private", true),
        ("people", true),
        ("everyone", report.may("publish")),
    ]
    .into_iter()
    .filter(|(_, may)| *may)
    .map(|(key, _)| {
        object([
            ("key", Value::from(key)),
            ("label", say(&format!("mode.{key}"))),
            ("hint", say(&format!("hint.{key}"))),
        ])
    })
    .collect();
    let people: Vec<Value> = list_of(&share, "people")
        .iter()
        .map(|person| {
            let own = str_of(person, "access").unwrap_or("open");
            object([
                ("id", person["id"].clone()),
                ("name", Value::from(name_of(person, env))),
                (
                    "detail",
                    Value::from(detail(person, person["below"] == true, env)),
                ),
                ("access", Value::from(own)),
                ("accessText", Value::from(access(own))),
                (
                    "busy",
                    Value::Bool(list_of(&share, "busy").iter().any(|id| *id == person["id"])),
                ),
            ])
        })
        .collect();
    let confirm = &share["confirm"];
    let confirm = if confirm.is_object() {
        let kind = str_of(confirm, "kind").unwrap_or_default();
        object([
            ("text", confirm["text"].clone()),
            ("warnings", confirm["warnings"].clone()),
            (
                "submit",
                object([
                    ("label", say(&format!("confirm.{kind}"))),
                    ("danger", Value::Bool(kind == "private")),
                ]),
            ),
            (
                "cancel",
                Value::from(message(env, "blocks.report.dialog.cancel", &[])),
            ),
            ("status", confirm["status"].clone()),
        ])
    } else {
        Value::Null
    };
    let asked = if confirm.is_object() {
        str_of(&share["confirm"], "kind").unwrap_or(mode)
    } else {
        mode
    };
    let search = if mode == "people" && !confirm.is_object() {
        let found = share.get("found").unwrap_or(&Value::Null);
        let status = str_of(found, "status").unwrap_or("idle");
        let results: Vec<Value> = list_of(found, "results")
            .iter()
            .map(|one| {
                let id = str_of(one, "id").unwrap_or_default();
                object([
                    ("id", Value::from(id)),
                    ("name", Value::from(name_of(one, env))),
                    ("detail", Value::from(detail(one, true, env))),
                    ("added", Value::Bool(has(&share, id))),
                ])
            })
            .collect();
        let said = match status {
            "ready" if results.is_empty() => say("noneFound"),
            "error" => say("searchFailed"),
            _ => Value::Null,
        };
        object([
            ("label", say("search")),
            ("text", share["text"].clone()),
            ("status", Value::from(status)),
            ("message", said),
            ("results", Value::Array(results)),
        ])
    } else {
        Value::Null
    };
    object([
        (
            "title",
            Value::from(message(
                env,
                "blocks.report.share.title",
                &[(
                    "name",
                    Value::from(report.text("displayName").unwrap_or_default()),
                )],
            )),
        ),
        ("status", share["status"].clone()),
        ("error", share.get("error").cloned().unwrap_or(Value::Null)),
        ("mode", Value::from(asked)),
        ("modes", Value::Array(modes)),
        ("confirm", confirm),
        ("search", search),
        (
            "peopleEmpty",
            if mode == "people" && people.is_empty() {
                say("nobody")
            } else {
                Value::Null
            },
        ),
        ("people", Value::Array(people)),
        (
            "accessOptions",
            Value::Array(
                ["open", "edit"]
                    .into_iter()
                    .map(|key| {
                        object([
                            ("value", Value::from(key)),
                            ("label", Value::from(access(key))),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("removeLabel", say("remove")),
        ("note", say("note")),
        ("copyLabel", say("copy")),
        (
            "closeLabel",
            Value::from(message(env, "blocks.report.done", &[])),
        ),
    ])
}
