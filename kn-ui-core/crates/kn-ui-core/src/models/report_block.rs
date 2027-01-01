//! A report on another page (kn-dev spec p11/07 R1, R3 to R5): `kn.report`, and what every such
//! report's own session does differently from the report's page (`report_page.rs`), which draws it.
//!
//! - **The page** reads the ids of all its `kn.report` names with one request, and its model names
//!   the target each block's session opens. A reader who may not open a report, a portal user and
//!   a page without the value a parameter asks for get `hidden`: never an unfiltered report.
//! - **The session** (`ReportState.embed`) sends one run and nothing else. [`AT_ONCE`] of these
//!   run at a time over every session of the core; who waits has a `turn` and no request, so a
//!   closed session gives its place back by being gone.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use crate::check::walk_nodes;
use crate::controller::{Catalog, Controller, Env, Resolved};
use crate::display::message;
use crate::format::format_value;
use crate::io::Io;
use crate::json::{is_binding, object, str_of};
use crate::models::record_list::link_with_query;
use crate::models::report_page::{self, REPORT_ROUTE};
use crate::report::{Embed, ReportState};

pub(crate) const KEY: &str = "kn.report";
/// The runs of reports on other pages a core sends at a time (R4): a person has two places.
pub(crate) const AT_ONCE: usize = 2;
/// How often a busy server is asked again, and the longest wait between two (R4): 2, 4, 8, 16 and
/// 16 seconds, a minute with the requests themselves.
pub(crate) const RETRY: (u64, u64) = (5, 16_000);
/// A kept result this young will do (R5); the server lowers it to what it allows.
const MAX_AGE: u64 = 900;
/// The shared read of the names on a page.
const NAMES: &str = "reports:names";

// ---- the session of one report ----

pub(crate) fn is_embedded(controller: &Controller) -> bool {
    controller
        .report
        .as_ref()
        .is_some_and(|report| report.embed.is_some())
}

/// The first run. A value the report does not take any more is a run that failed: without it the
/// report would answer for everything.
pub(crate) fn opened(controller: &mut Controller, io: &mut Io, env: &Env<'_>) {
    let params = report_page::params(controller);
    let fits = controller.report.as_ref().is_some_and(|report| {
        report.first.iter().all(|(key, value)| {
            value.is_null()
                || params.iter().any(|param| {
                    param.key == *key
                        && param
                            .value(controller)
                            .is_ok_and(|now| !now.is_null() && now == param.read(value))
                })
        })
    });
    if fits {
        report_page::ask(controller, io, env);
        return;
    }
    if let Some(embed) = embed_of(controller) {
        embed.misfit = true;
    }
    let text = message(env, "blocks.report.notice.invalid", &[]);
    if let Some(report) = controller.report.as_mut() {
        report.failed = Some(text.clone());
    }
    report_page::notice(controller, io, "run", Some(("danger", text, None)), None);
}

fn embed_of(controller: &mut Controller) -> Option<&mut Embed> {
    controller.report.as_mut()?.embed.as_mut()
}

/// Whether the page gives it a value it does not take: nothing may run.
pub(crate) fn misfit(controller: &Controller) -> bool {
    let embed = controller.report.as_ref().and_then(|it| it.embed.as_ref());
    embed.is_some_and(|embed| embed.misfit)
}

/// Puts the run in the queue; false for a report's own page, which sends its own.
pub(crate) fn queued(controller: &mut Controller, io: &mut Io, node: &str) -> bool {
    // A run still out is of values nobody waits for, and holds a place.
    if is_embedded(controller) {
        controller.block_cancel(io, node, "run");
    }
    let Some(embed) = embed_of(controller) else {
        return false;
    };
    embed.turn = Some(io.next_effect());
    true
}

/// When its run began to wait.
pub(crate) fn turn(controller: &Controller) -> Option<u64> {
    controller.report.as_ref()?.embed.as_ref()?.turn
}

/// Whether it holds one of the places.
pub(crate) fn running(controller: &Controller) -> bool {
    is_embedded(controller)
        && report_page::node_of(controller).is_some_and(|node| controller.block_busy(&node, "run"))
}

/// Its turn came.
pub(crate) fn send(controller: &mut Controller, io: &mut Io, env: &Env<'_>) {
    let Some(report) = controller.report.as_mut() else {
        return;
    };
    if let Some(embed) = report.embed.as_mut() {
        embed.turn = None;
    }
    let values = report.sent.clone().unwrap_or_default();
    let node = report.node.clone();
    report_page::send(controller, io, env, &node, &values);
    controller.touched(io);
}

/// Refresh asks for figures of now (R5).
pub(crate) fn refreshed(controller: &mut Controller) {
    if let Some(embed) = embed_of(controller) {
        embed.max_age = None;
    }
}

/// "Updated 9:42 AM", with the day when it is another one.
fn updated(report: &ReportState, env: &Env<'_>) -> Value {
    let Some(at) = report.received else {
        return Value::Null;
    };
    let zone = jiff::tz::TimeZone::get(env.time_zone).unwrap_or(jiff::tz::TimeZone::UTC);
    let day = |at: jiff::Timestamp| at.to_zoned(zone.clone()).date();
    let mut format = object([("kind", Value::from("datetime"))]);
    if env.now.parse().is_ok_and(|now| day(now) == day(at)) {
        format["dateForm"] = Value::from("time");
    }
    let time = format_value(
        &Value::from(at.to_string()),
        Some(&format),
        env.time_zone,
        env.locale,
    );
    Value::from(message(
        env,
        "blocks.report.embed.updated",
        &[("time", Value::from(time))],
    ))
}

/// The line under a report on another page (R1).
pub(crate) fn embed_model(
    controller: &Controller,
    node: &str,
    report: &ReportState,
    env: &Env<'_>,
) -> Value {
    let wanted = report_page::wanted(controller, env);
    let failed = report.result.is_none() && (report.failed.is_some() || wanted.is_err());
    let status = match (&report.result, failed) {
        (_, true) => "failed",
        (None, _) => "loading",
        _ => "ready",
    };
    let values = wanted.unwrap_or_default();
    let link = link_with_query(
        env,
        Some(REPORT_ROUTE),
        Map::from_iter([("id".to_owned(), Value::from(report.id.as_str()))]),
        report_page::query_of(controller, &values),
    );
    let name = report.text("displayName").unwrap_or_default();
    let open = if link.is_object() {
        object([
            (
                "label",
                Value::from(message(env, "blocks.report.open", &[])),
            ),
            (
                "name",
                Value::from(message(
                    env,
                    "blocks.report.embed.open",
                    &[("name", Value::from(name))],
                )),
            ),
            ("link", link),
        ])
    } else {
        Value::Null
    };
    debug_assert_eq!(report.node, node);
    object([
        ("status", Value::from(status)),
        ("updated", updated(report, env)),
        (
            "lines",
            Value::Array(
                crate::report::said_once(controller, env)
                    .into_iter()
                    .map(Value::from)
                    .collect(),
            ),
        ),
        ("open", open),
    ])
}

// ---- the block on the page ----

/// The target a block or a card opens for the report `id` (R1, R5).
pub(crate) fn target(id: &str, parameters: Map<String, Value>) -> Value {
    object([(
        "reportPage",
        object([(
            "embed",
            object([
                ("id", Value::from(id)),
                ("parameters", Value::Object(parameters)),
                ("maxAgeSeconds", Value::from(MAX_AGE)),
            ]),
        )]),
    )])
}

/// The names of every `kn.report` of the page, in one read whichever asks first.
fn named(controller: &mut Controller, io: &mut Io, node: &str) -> Catalog {
    let names: BTreeSet<String> = walk_nodes(controller.definition.get("nodes"))
        .into_iter()
        .filter(|node| str_of(node, "type") == Some(KEY))
        .filter_map(|node| str_of(&node["props"], "report"))
        .map(str::to_owned)
        .collect();
    let size = names.len().to_string();
    let names: Vec<String> = names.into_iter().collect();
    let query = [
        ("filter[name][in]", names.join(",")),
        // A page names workspace reports (R2): a person's own may have the same name.
        ("filter[ownerId][isnull]", "true".to_owned()),
        ("fields[reports]", "name,displayName".to_owned()),
        ("page[size]", size),
    ];
    controller.reports_list(io, node, NAMES, &query)
}

pub(crate) fn start(controller: &mut Controller, io: &mut Io, node: &str) {
    // `$retry` after the read failed.
    if matches!(controller.catalog_status(NAMES), Some(Catalog::Error(_))) {
        controller.forget_failed_catalogs();
    }
    if controller.area != "portal" {
        named(controller, io, node);
    }
}

/// The values the page gives the report; `None` when it lacks one (R1).
fn given(controller: &Controller, node: &str, env: &Env<'_>) -> Option<Map<String, Value>> {
    let declared = controller.node(node)?["props"]["parameters"].as_object();
    declared
        .into_iter()
        .flatten()
        .map(|(key, value)| {
            if !is_binding(value) {
                return Some((key.clone(), value.clone()));
            }
            match controller.resolve(value, env) {
                Resolved::Value(value) if !value.is_null() && value != "" => {
                    Some((key.clone(), value))
                }
                _ => None,
            }
        })
        .collect()
}

pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let status = |status: &str| object([("status", Value::from(status))]);
    let Some(parameters) = given(controller, node, env).filter(|_| controller.area != "portal")
    else {
        return status("hidden");
    };
    let rows = match controller.catalog_status(NAMES) {
        None | Some(Catalog::Pending) => return status("loading"),
        Some(Catalog::Error(Some(403 | 404))) => return status("hidden"),
        Some(Catalog::Error(_)) => {
            let mut model = status("error");
            model["errorText"] = Value::from(message(env, "blocks.report.embed.failed", &[]));
            model["retryLabel"] = Value::from(message(env, "blocks.report.again", &[]));
            return model;
        }
        Some(Catalog::Ready(rows)) => rows,
    };
    let Some(row) = rows
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| Some(&row["attributes"]["name"]) == props.get("report"))
    else {
        return status("hidden");
    };
    let mut target = target(str_of(row, "id").unwrap_or_default(), parameters);
    for name in ["blocks", "compact"] {
        if let Some(value) = props.get(name) {
            target["reportPage"]["embed"][name] = value.clone();
        }
    }
    let mut model = status("ready");
    model["title"] = row["attributes"]["displayName"].clone();
    model["target"] = target;
    model
}

#[cfg(test)]
#[path = "report_block_tests.rs"]
mod tests;
