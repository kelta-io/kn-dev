//! The summary of a report's figures (kn-dev spec p11/03 R30, R33–R36, R43): a few sentences a
//! model writes about one run, whose every value is Kelta's. The figures never wait for it, and
//! nothing stands in its place when there is none. Kept on the page node as `summary`
//! (`{status: writing | ready | offer, id, wait, answer}`).

use serde_json::Value;

use crate::controller::{Controller, Env, encode_component};
use crate::display::message;
use crate::io::{Io, Reply};
use crate::json::{object, str_of};
use crate::models::report_page::get;
use crate::report::{datum_text, key_label};

const SUMMARIES: &str = "/api/report-summaries";
/// The first look again, and the longest wait between two.
const POLL_MS: u64 = 1_000;
const POLL_MAX_MS: u64 = 5_000;
/// How often it is looked for: past a job's longest time and its wait for the minute's budget.
const LOOKS: u64 = 200;

fn kept(controller: &Controller, node: &str) -> Option<Value> {
    controller
        .local(node, "summary")
        .filter(|summary| summary.is_object())
        .cloned()
}

/// Whether the report asks for a summary and the caller can have one.
pub(crate) fn wanted(controller: &Controller) -> bool {
    controller.report.as_ref().is_some_and(|report| {
        report.definition.is_none()
            && report.page()["summary"] == true
            && report.offers("summaries")
    })
}

/// Other figures are shown: what was said about the last ones goes.
pub(crate) fn clear(controller: &mut Controller, io: &mut Io, node: &str) {
    for step in ["summary", "summary-poll"] {
        controller.block_cancel(io, node, step);
    }
    controller.set_local(io, node, "summary", Value::Null);
}

fn read(controller: &mut Controller, io: &mut Io, node: &str, id: &str) {
    let path = format!("{SUMMARIES}/{}", encode_component(id));
    if !controller.block_http(io, node, "summary", get(&path, &[])) {
        clear(controller, io, node);
    }
}

/// A run answered: its summary is read, or offered when the run did not ask for one.
pub(crate) fn ran(controller: &mut Controller, io: &mut Io, node: &str, run: &Value) {
    let asked = controller
        .report
        .as_ref()
        .is_some_and(|report| report.summarized);
    let id = run
        .pointer("/relationships/summary/data/id")
        .and_then(Value::as_str);
    if let Some(id) = id {
        let summary = object([
            ("status", Value::from("writing")),
            ("id", Value::from(id)),
            ("wait", Value::from(POLL_MS)),
        ]);
        controller.set_local(io, node, "summary", summary);
        read(controller, io, node, id);
    } else if !asked {
        offer(controller, io, node);
    }
}

/// Offers a summary of the figures shown, when there is none and there can be one.
pub(crate) fn offer(controller: &mut Controller, io: &mut Io, node: &str) {
    if wanted(controller) && kept(controller, node).is_none() {
        let summary = object([("status", Value::from("offer"))]);
        controller.set_local(io, node, "summary", summary);
    }
}

pub(crate) fn answered(controller: &mut Controller, io: &mut Io, node: &str, reply: &Reply) {
    let Some(mut summary) = kept(controller, node) else {
        return;
    };
    let attributes = reply
        .ok_body()
        .map_or(Value::Null, |body| body["data"]["attributes"].clone());
    // Also when the network blinked: the next look tells.
    let blinked =
        !attributes.is_object() && reply.error_status().is_none_or(|status| status >= 500);
    let looks = summary["looks"].as_u64().unwrap_or(0);
    let waits = matches!(str_of(&attributes, "status"), Some("queued" | "running"));
    if (waits || blinked) && looks < LOOKS {
        let wait = summary["wait"].as_u64().unwrap_or(POLL_MS);
        summary["looks"] = Value::from(looks + 1);
        summary["wait"] = Value::from((wait * 3 / 2).min(POLL_MAX_MS));
        controller.set_local(io, node, "summary", summary);
        controller.block_timer(io, node, "summary-poll", wait);
        return;
    }
    if str_of(&attributes, "status") == Some("completed") && attributes["parts"].is_array() {
        summary["status"] = Value::from("ready");
        summary["answer"] = attributes;
        controller.set_local(io, node, "summary", summary);
    } else {
        // Failed, refused or nothing to say: nothing in its place (R35).
        clear(controller, io, node);
    }
}

/// `summary-poll` fired.
pub(crate) fn again(controller: &mut Controller, io: &mut Io, node: &str) {
    if let Some(id) = kept(controller, node)
        .as_ref()
        .and_then(|summary| str_of(summary, "id"))
        .map(str::to_owned)
    {
        read(controller, io, node, &id);
    }
}

/// The sentences, every value as the page formats the same value.
fn words(answer: &Value, env: &Env<'_>) -> String {
    answer["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|part| {
            if let Some(text) = str_of(part, "text") {
                text.to_owned()
            } else if let Some(keys) = part["keys"].as_array() {
                keys.iter()
                    .map(|one| key_label(&one["column"], &one["key"], env))
                    .collect::<Vec<_>>()
                    .join(", ")
            } else {
                datum_text(&part["column"], &part["value"], env)
            }
        })
        .collect()
}

pub(crate) fn model(controller: &Controller, node: &str, env: &Env<'_>) -> Value {
    let Some(summary) = kept(controller, node) else {
        return Value::Null;
    };
    let say = |key: &str| Value::from(message(env, &format!("blocks.report.summary.{key}"), &[]));
    let status = str_of(&summary, "status").unwrap_or("writing");
    let answer = &summary["answer"];
    let ready = status == "ready";
    let only = |when: bool, value: Value| if when { value } else { Value::Null };
    object([
        ("title", say("title")),
        ("status", Value::from(status)),
        ("writing", only(status == "writing", say("writing"))),
        (
            "text",
            if ready {
                Value::from(words(answer, env))
            } else {
                Value::Null
            },
        ),
        ("language", only(ready, answer["language"].clone())),
        ("label", only(ready, say("label"))),
        (
            "partial",
            only(ready && answer["partial"] == true, say("partial")),
        ),
        ("offer", only(status == "offer", say("offer"))),
    ])
}
