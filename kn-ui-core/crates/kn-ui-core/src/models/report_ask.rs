//! The Ask input (kn-dev spec p11/03 R40–R43): a question in the reader's own words becomes a draft
//! report. The library draws it as `kn.report-ask`, a report's page and a draft's page as part of
//! theirs (`report_page.rs`, `report_draft.rs`). Kept on the node as `ask`
//! (`{text, status, error}`); the library's block keeps `options` as well.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::display::message;
use crate::io::{Io, Reply};
use crate::json::{object, str_of};
use crate::models::record_list::link;
use crate::models::report_page::{NEW_ROUTE, builds, code_of, get, write};

/// The library's block.
pub(crate) const KEY: &str = "kn.report-ask";
pub(crate) const OPTIONS: &str = "/api/report-options";
pub(crate) const DRAFTS: &str = "/api/report-drafts";
/// The route a draft opens on.
const DRAFT_ROUTE: &str = "core.app.report-draft";
/// `report-draft.v1`'s longest question.
const QUESTION_MAX: usize = 2000;

/// What the words under the input say is sent beside the question (R42).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sent {
    /// The fields the caller can open.
    Fields,
    /// And what the report asks for.
    Report,
    /// And its totals, for its summary.
    Totals,
}

fn kept(controller: &Controller, node: &str) -> Value {
    controller
        .local(node, "ask")
        .filter(|ask| ask.is_object())
        .cloned()
        .unwrap_or_else(|| {
            object([
                ("text", Value::from("")),
                ("status", Value::from("ready")),
                ("error", Value::Null),
            ])
        })
}

/// What is typed now.
pub(crate) fn text(controller: &Controller, node: &str) -> String {
    str_of(&kept(controller, node), "text")
        .unwrap_or_default()
        .to_owned()
}

/// Puts `text` into the input.
pub(crate) fn typed(controller: &mut Controller, io: &mut Io, node: &str, text: &str) {
    let mut ask = kept(controller, node);
    ask["text"] = Value::from(text.chars().take(QUESTION_MAX).collect::<String>());
    ask["error"] = Value::Null;
    controller.set_local(io, node, "ask", ask);
}

fn refused(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, key: &str) {
    let mut ask = kept(controller, node);
    ask["status"] = Value::from("ready");
    ask["error"] = Value::from(message(env, &format!("blocks.report.ask.{key}"), &[]));
    controller.set_local(io, node, "ask", ask);
}

/// Sends a question; `on` is the report or the draft it is on, as relationships, `about` the kind
/// of record it is about (kn-dev spec p11/07 R8).
pub(crate) fn send(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    question: &str,
    on: Value,
    about: Option<Value>,
) {
    if controller.block_busy(node, "ask") {
        return;
    }
    let question: String = question.trim().chars().take(QUESTION_MAX).collect();
    if question.is_empty() {
        refused(controller, io, env, node, "needed");
        return;
    }
    let mut attributes = object([
        ("question", Value::from(question)),
        ("timeZone", Value::from(env.time_zone)),
    ]);
    if let Some(about) = about {
        attributes["about"] = about;
    }
    let request = write("POST", DRAFTS, "report-drafts", None, attributes, on);
    let mut ask = kept(controller, node);
    ask["status"] = Value::from("sending");
    ask["error"] = Value::Null;
    controller.set_local(io, node, "ask", ask);
    if !controller.block_http(io, node, "ask", request) {
        refused(controller, io, env, node, "failed");
    }
}

/// The draft is queued: its own page shows it.
pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    reply: &Reply,
) {
    let id = reply
        .ok_body()
        .and_then(|body| str_of(&body["data"], "id"))
        .map(str::to_owned);
    if let Some(id) = id {
        typed(controller, io, node, "");
        let mut ask = kept(controller, node);
        ask["status"] = Value::from("ready");
        controller.set_local(io, node, "ask", ask);
        let params = Map::from_iter([("id".to_owned(), Value::from(id))]);
        if io.navigate(env.manifest, DRAFT_ROUTE, params, false) {
            return;
        }
    }
    let key = match (code_of(reply), reply.error_status()) {
        (Some("REPORT_AI_OFF"), _) => "off",
        (Some("REPORT_AI_LIMIT"), _) | (_, Some(429)) => "limit",
        (Some("REPORT_USES_HIDDEN_FIELDS"), _) => "hidden",
        (Some("REPORT_RESULT_OUTDATED"), _) => "outdated",
        (_, Some(404)) => "gone",
        _ => "failed",
    };
    refused(controller, io, env, node, key);
}

/// The input as every place draws it.
pub(crate) fn input(
    controller: &Controller,
    node: &str,
    label: &str,
    submit: &str,
    sent: Sent,
    env: &Env<'_>,
) -> Value {
    let say = |key: &str| Value::from(message(env, &format!("blocks.report.ask.{key}"), &[]));
    let ask = kept(controller, node);
    let mut note = vec![say("sent")];
    match sent {
        Sent::Fields => {}
        Sent::Report => note.push(say("sentReport")),
        Sent::Totals => note.push(say("sentTotals")),
    }
    object([
        ("label", say(label)),
        ("value", ask["text"].clone()),
        ("maxLength", Value::from(QUESTION_MAX)),
        ("submit", say(submit)),
        ("note", Value::Array(note)),
        ("status", ask["status"].clone()),
        ("error", ask["error"].clone()),
    ])
}

// ---- the library's block (R40) ----

pub(crate) fn start(controller: &mut Controller, io: &mut Io, node: &str) {
    controller.block_http(io, node, "options", get(OPTIONS, &[]));
}

/// The words for an empty list beside the input, by whether asking works.
fn hint(controller: &mut Controller, io: &mut Io, props: &Map<String, Value>, asks: bool) {
    if let Some(state) = props.get("hintState").and_then(Value::as_str) {
        let words = props
            .get(if asks { "hint" } else { "hintOff" })
            .filter(|words| words.is_string())
            .cloned()
            .unwrap_or_else(|| Value::from(""));
        controller.write_all(io, &[(state.to_owned(), words)]);
    }
}

pub(crate) fn block_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    if step == "ask" {
        answered(controller, io, env, node, reply);
        return;
    }
    let options = reply
        .ok_body()
        .map(|body| body["data"]["attributes"].clone())
        .filter(Value::is_object)
        .unwrap_or_else(|| object([("ask", Value::Bool(false))]));
    let props = controller.block_props(node).cloned().unwrap_or_default();
    hint(controller, io, &props, options["ask"] == true);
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
        "question" => typed(
            controller,
            io,
            node,
            str_of(payload, "value").unwrap_or_default(),
        ),
        "ask" => {
            let question = text(controller, node);
            send(controller, io, env, node, &question, Value::Null, None);
        }
        _ => return false,
    }
    true
}

/// What is still to set, as one line (R40): the first thing the server names.
pub(crate) fn missing(options: &Value, env: &Env<'_>) -> Value {
    let Some(first) = options["missing"].get(0) else {
        return Value::Null;
    };
    let key = match str_of(first, "code") {
        Some("PLATFORM_OFF") => "platformOff",
        Some("WORKSPACE_OFF") => "workspaceOff",
        Some("MODEL_MISSING") => "modelMissing",
        Some("MODEL_OUTPUT_SMALL") => "modelOutputSmall",
        Some("DRAFTS_OFF") => "draftsOff",
        // Summaries alone do not stop a question.
        _ => return Value::Null,
    };
    let by = match str_of(first, "by") {
        Some("platform") => "platform",
        _ => "workspace",
    };
    let setting = first["setting"].clone();
    Value::from(format!(
        "{} {}",
        message(
            env,
            &format!("blocks.report.ask.missing.{key}"),
            &[("setting", setting.clone())]
        ),
        message(
            env,
            &format!("blocks.report.ask.missing.by.{by}"),
            &[("setting", setting)]
        ),
    ))
}

pub(crate) fn model(controller: &Controller, node: &str, env: &Env<'_>) -> Value {
    let options = controller
        .local(node, "options")
        .cloned()
        .unwrap_or(Value::Null);
    let asks = options["ask"] == true && !env.read_only;
    // The builder's first page (kn-dev spec p11/04 R1), beside the question or in its place.
    let new = if builds(controller, env) {
        link(env, Some(NEW_ROUTE), Map::new())
    } else {
        Value::Null
    };
    object([
        (
            "ask",
            if asks {
                input(controller, node, "label", "submit", Sent::Fields, env)
            } else {
                Value::Null
            },
        ),
        (
            "setup",
            if asks || env.read_only {
                Value::Null
            } else {
                missing(&options, env)
            },
        ),
        (
            "create",
            if new.is_object() {
                object([
                    (
                        "label",
                        Value::from(message(env, "blocks.report.ask.create", &[])),
                    ),
                    ("link", new),
                ])
            } else {
                Value::Null
            },
        ),
    ])
}
