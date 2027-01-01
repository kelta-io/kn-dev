//! `kn.record-reports` (kn-dev spec p11/07 R6 to R8): the reports about the page's record.
//!
//! One list read per collection, which the record detail starts once its record is in
//! ([`record_read`]) and the core keeps for [`KEPT_SECONDS`] over every session (`Io.kept_reports`).
//! Until it names a report the block is `hidden`, and a tab or section that holds only the block is
//! not there ([`present`], [`only_reports`]): the tab arrives with the answer, after all others.
//! Whether asking works is read when the renderer draws the block (`open`), not before.

use serde_json::{Map, Value};

use crate::check::walk_nodes;
use crate::controller::{Catalog, Controller, Env, REPORT_LISTS};
use crate::display::message;
use crate::fields::collection_label;
use crate::io::{Io, Reply};
use crate::json::{object, str_of};
use crate::models::record_list::link_with_query;
use crate::models::report_ask::{self, OPTIONS, Sent};
use crate::models::report_page::{REPORT_ROUTE, get};
use crate::models::{record_detail, report_block};

pub(crate) const KEY: &str = "kn.record-reports";
/// How long the core keeps a collection's list.
const KEPT_SECONDS: i64 = 300;
/// The most reports listed.
const MOST: &str = "200";

fn list_key(collection: &str) -> String {
    format!("{REPORT_LISTS}for:{collection}")
}

/// The record of the detail `node` is in: reads which reports take one of `schema`'s collection,
/// when the page places the block.
pub(crate) fn record_read(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    schema: &Value,
) {
    let places = controller.node(node).is_some_and(|detail| {
        walk_nodes(Some(&Value::Array(vec![detail.clone()])))
            .iter()
            .any(|node| str_of(node, "type") == Some(KEY))
    });
    if !places
        || env.read_only
        || controller.preview()
        || controller.area == "portal"
        || schema["systemCollection"] == true
    {
        return;
    }
    let collection = str_of(schema, "name").unwrap_or_default();
    let key = list_key(collection);
    let now = env.now.parse::<jiff::Timestamp>().ok();
    let kept = io.kept_reports.get(collection).filter(|(at, _)| {
        now.is_some_and(|now| (0..KEPT_SECONDS).contains(&now.duration_since(*at).as_secs()))
    });
    if let Some((_, rows)) = kept {
        controller.give_list(&key, rows.clone());
        return;
    }
    let query = [
        ("filter[forCollection]", collection.to_owned()),
        ("sort", "displayName".to_owned()),
        ("page[size]", MOST.to_owned()),
    ];
    controller.reports_list(io, node, &key, &query);
}

/// Keeps a list that was read for the sessions to come.
pub(crate) fn keep(io: &mut Io, env: &Env<'_>, key: &str, rows: &Value) {
    let collection = key
        .strip_prefix(REPORT_LISTS)
        .and_then(|rest| rest.strip_prefix("for:"));
    if let (Some(collection), Ok(now)) = (collection, env.now.parse()) {
        io.kept_reports
            .insert(collection.to_owned(), (now, rows.clone()));
    }
}

/// The reports that take a record of the detail's collection, by title.
fn rows<'a>(controller: &'a Controller, detail: &str) -> Vec<&'a Value> {
    let collection = controller
        .block_props(detail)
        .and_then(record_detail::collection_of);
    match collection.and_then(|name| controller.catalog_status(&list_key(name))) {
        Some(Catalog::Ready(rows)) => rows
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| str_of(&row["attributes"], "forParameter").is_some())
            .collect(),
        _ => Vec::new(),
    }
}

fn detail_of(controller: &Controller, node: &str) -> Option<String> {
    controller.ancestor(node, &[record_detail::KEY])
}

/// Whether the block `node` has something to show.
pub(crate) fn present(controller: &Controller, node: &str) -> bool {
    detail_of(controller, node).is_some_and(|detail| !rows(controller, &detail).is_empty())
}

/// Whether a section holds this block and nothing else: its tab is the last (R6).
pub(crate) fn only_reports(section: &Value) -> bool {
    section["slots"]["children"]
        .as_array()
        .is_some_and(|children| {
            !children.is_empty()
                && children
                    .iter()
                    .all(|child| str_of(child, "type") == Some(KEY))
        })
}

/// The report the tab draws (R8): the one this person ran last, else the first workspace report,
/// else the first.
fn chosen<'a>(rows: &[&'a Value]) -> Option<&'a Value> {
    let ran = |row: &Value| {
        str_of(&row["attributes"], "lastRunAt")?
            .parse::<jiff::Timestamp>()
            .ok()
    };
    rows.iter()
        .filter(|row| ran(row).is_some())
        .max_by_key(|row| ran(row))
        .or_else(|| {
            rows.iter()
                .find(|row| row["attributes"]["visibility"] == "workspace")
        })
        .or_else(|| rows.first())
        .copied()
}

/// Who a listed report is of, in words; a workspace report is everyone's.
pub(crate) fn owner(row: &Value, env: &Env<'_>) -> Value {
    match str_of(&row["attributes"], "ownerName").filter(|name| !name.is_empty()) {
        Some(name) => Value::from(name),
        None if row["attributes"]["visibility"] == "workspace" => {
            Value::from(message(env, "blocks.report.audience.everyone", &[]))
        }
        None => Value::Null,
    }
}

pub(crate) fn model(controller: &Controller, node: &str, env: &Env<'_>) -> Value {
    let hidden = || object([("status", Value::from("hidden"))]);
    let Some(detail) = detail_of(controller, node) else {
        return hidden();
    };
    let rows = rows(controller, &detail);
    let (Some(report), Some(record)) = (
        chosen(&rows),
        record_detail::record_ref(controller, &detail).and_then(|record| str_of(record, "id")),
    ) else {
        return hidden();
    };
    let id_of = |row: &Value| str_of(row, "id").unwrap_or_default().to_owned();
    let parameter = |row: &Value| {
        str_of(&row["attributes"], "forParameter")
            .unwrap_or_default()
            .to_owned()
    };
    let mut target = report_block::target(
        &id_of(report),
        Map::from_iter([(parameter(report), Value::from(record))]),
    );
    target["reportPage"]["embed"]["inputs"] = Value::Bool(true);
    let name = controller
        .block_props(&detail)
        .and_then(record_detail::collection_of)
        .and_then(|name| controller.schema_of(name))
        .map(collection_label)
        .unwrap_or_default();
    let say = |key: &str| Value::from(message(env, key, &[("name", Value::from(name.as_str()))]));
    let more: Vec<Value> = rows
        .iter()
        .filter(|row| row["id"] != report["id"])
        .map(|row| {
            object([
                ("key", row["id"].clone()),
                ("label", row["attributes"]["displayName"].clone()),
                ("owner", owner(row, env)),
                (
                    "link",
                    link_with_query(
                        env,
                        Some(REPORT_ROUTE),
                        Map::from_iter([("id".to_owned(), row["id"].clone())]),
                        Map::from_iter([(format!("p.{}", parameter(row)), Value::from(record))]),
                    ),
                ),
            ])
        })
        .collect();
    let mut ask = Value::Null;
    if controller
        .local(node, "options")
        .is_some_and(|options| options["ask"] == true)
    {
        ask = report_ask::input(
            controller,
            node,
            "reportLabel",
            "reportSubmit",
            Sent::Fields,
            env,
        );
        ask["label"] = say("blocks.report.ask.recordLabel");
    }
    object([
        ("status", Value::from("ready")),
        ("title", report["attributes"]["displayName"].clone()),
        ("target", target),
        ("moreTitle", say("blocks.recordReports.more")),
        ("more", Value::Array(more)),
        ("ask", ask),
    ])
}

pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    if step == "ask" {
        report_ask::answered(controller, io, env, node, reply);
        return;
    }
    let options = reply
        .ok_body()
        .map_or(Value::Null, |body| body["data"]["attributes"].clone());
    controller.set_local(io, node, "options", options);
}

pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    name: &str,
    payload: &Value,
) -> bool {
    match name {
        // The renderer draws it: its tab was opened (K2).
        "open" => {
            if present(controller, node)
                && controller.local(node, "options").is_none()
                && !controller.block_busy(node, "options")
            {
                controller.block_http(io, node, "options", get(OPTIONS, &[]));
            }
        }
        "ask" => {
            // The model learns the collection, never which record (R8).
            let collection = detail_of(controller, node)
                .and_then(|detail| controller.block_props(&detail))
                .and_then(record_detail::collection_of)
                .map(|name| object([("collection", Value::from(name))]));
            let question = report_ask::text(controller, node);
            report_ask::send(
                controller,
                io,
                env,
                node,
                &question,
                Value::Null,
                collection,
            );
        }
        _ => return report_ask::event(controller, io, env, node, name, payload),
    }
    true
}

#[cfg(test)]
#[path = "record_reports_tests.rs"]
mod tests;
