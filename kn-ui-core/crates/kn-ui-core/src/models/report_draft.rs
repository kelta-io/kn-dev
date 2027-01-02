//! A draft report's page (kn-dev spec p11/03 R41): the conversation with the model on one side, what
//! it made on the other, run as any page (`report_page.rs`). The draft is a job: while it works the
//! page says what it is doing and looks again; when it ends with a page, the session opens that page
//! in place (`ReportState::next`, `core.rs`). Every question is a new draft with an address of its
//! own, so Back returns to the one before. Kept on the page node: `answers` (the texts chosen for
//! the model's questions, by their place) and `draftWait`.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::controller::{Controller, Env, encode_component};
use crate::display::message;
use crate::io::{Io, Reply};
use crate::json::{empty_object, object, str_of};
use crate::models::report_ask::{self, DRAFTS, Sent};
use crate::models::report_page::{REPORT_ROUTE, code_of, failed, get, linkage, report_path, write};
use crate::report::{Origin, ReportState};

/// The first look again, and the longest wait between two.
const POLL_MS: u64 = 1_000;
const POLL_MAX_MS: u64 = 4_000;
/// What the caller could open changed since the draft was made (R27).
const OUTDATED: &str = "OUTDATED";
/// The draft was deleted while its page was open.
const GONE: &str = "GONE";

pub(crate) fn draft_path(id: &str) -> String {
    format!("{DRAFTS}/{}", encode_component(id))
}

fn list_of<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    value[name].as_array().map_or(&[], Vec::as_slice)
}

fn waits(attributes: &Value) -> bool {
    matches!(str_of(attributes, "status"), Some("queued" | "running"))
}

/// A draft whose content is no longer served, as its page shows it.
pub(crate) fn outdated(id: &str) -> Value {
    unserved(id, OUTDATED)
}

fn unserved(id: &str, reason: &str) -> Value {
    object([
        ("type", Value::from("report-drafts")),
        ("id", Value::from(id)),
        (
            "attributes",
            object([
                ("status", Value::from("failed")),
                ("reason", Value::from(reason)),
            ]),
        ),
    ])
}

/// Whether what the model had is still there to go on from.
fn served(report: &ReportState) -> bool {
    !matches!(
        str_of(&report.resource["attributes"], "reason"),
        Some(OUTDATED | GONE)
    )
}

/// The draft as `report.rs` reads a report: its title is the name, and a draft with no page yet has
/// an empty one. An answer that is no resource is a draft with nothing in it.
fn dressed(resource: &Value, env: &Env<'_>) -> Value {
    let members = |value: &Value| value.as_object().cloned().unwrap_or_default();
    let mut out = members(resource);
    let mut attributes = members(&resource["attributes"]);
    let title = str_of(&resource["attributes"], "title")
        .filter(|title| !title.is_empty())
        .map_or_else(
            || message(env, "blocks.report.draft.title", &[]),
            str::to_owned,
        );
    attributes.insert("displayName".to_owned(), Value::from(title));
    if !resource["attributes"]["page"].is_object() {
        attributes.insert(
            "page".to_owned(),
            object([
                ("parameters", Value::Array(Vec::new())),
                ("datasets", Value::Array(Vec::new())),
                ("actions", Value::Array(Vec::new())),
                ("layout", object([("nodes", Value::Array(Vec::new()))])),
            ]),
        );
    }
    out.insert("attributes".to_owned(), Value::Object(attributes));
    Value::Object(out)
}

/// [`crate::report::open`] for a draft.
pub(crate) fn open(
    resource: &Value,
    catalog: &BTreeMap<String, Value>,
    env: &Env<'_>,
) -> Option<(Value, ReportState)> {
    let (definition, mut report) = crate::report::open(&dressed(resource, env), catalog, env)?;
    report.origin = Origin::Draft;
    report.definition = Some(resource["attributes"]["definition"].clone())
        .filter(Value::is_object)
        .filter(|_| resource["attributes"]["page"].is_object())
        // Nothing to run yet: a page with no definition runs nothing (`start`).
        .or(Some(Value::Null));
    Some((definition, report))
}

pub(crate) fn runs(report: &ReportState) -> bool {
    report.definition.as_ref().is_some_and(Value::is_object)
}

fn draft_of(controller: &Controller) -> Option<&ReportState> {
    controller
        .report
        .as_ref()
        .filter(|report| report.origin == Origin::Draft)
}

/// The saved report the draft changes.
fn base_id(report: &ReportState) -> Option<String> {
    report
        .resource
        .pointer("/relationships/report/data/id")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

pub(crate) fn start(controller: &mut Controller, io: &mut Io, node: &str) {
    let Some(report) = draft_of(controller) else {
        return;
    };
    if waits(&report.resource["attributes"]) {
        controller.block_timer(io, node, "draft-poll", POLL_MS);
        return;
    }
    if !runs(report) {
        return;
    }
    match base_id(report) {
        Some(base) => {
            controller.block_http(io, node, "base", get(&report_path(&base), &[]));
        }
        None => base_answered(controller, io, None),
    }
}

/// Whether the report the draft changes is the caller's to change.
fn base_answered(controller: &mut Controller, io: &mut Io, reply: Option<&Reply>) {
    let base = reply
        .and_then(Reply::ok_body)
        .map(|body| body["data"].clone())
        .filter(|base| {
            list_of(&base["attributes"]["page"], "actions")
                .iter()
                .any(|action| action == "edit")
        });
    if let Some(report) = controller.report.as_mut() {
        report.base = Some(base.unwrap_or(Value::Null));
    }
    controller.touched(io);
}

fn look(controller: &mut Controller, io: &mut Io, node: &str) {
    if let Some(id) = draft_of(controller).map(|report| report.id.clone()) {
        controller.block_http(io, node, "draft", get(&draft_path(&id), &[]));
    }
}

/// The draft was read again, or stopped.
fn follow(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, reply: &Reply) {
    let Some(id) = draft_of(controller).map(|report| report.id.clone()) else {
        return;
    };
    let resource = match (reply.ok_body(), reply.error_status()) {
        (Some(body), _) => body["data"].clone(),
        (None, Some(404)) => unserved(&id, GONE),
        (None, Some(409)) if code_of(reply) == Some("REPORT_RESULT_OUTDATED") => outdated(&id),
        // The network blinked: the next look tells.
        _ => {
            controller.block_timer(io, node, "draft-poll", POLL_MAX_MS);
            return;
        }
    };
    let attributes = &resource["attributes"];
    if waits(attributes) {
        let wait = controller
            .local(node, "draftWait")
            .and_then(Value::as_u64)
            .unwrap_or(POLL_MS);
        let next = (wait * 3 / 2).min(POLL_MAX_MS);
        controller.set_local(io, node, "draftWait", Value::from(next));
        controller.block_timer(io, node, "draft-poll", next);
    }
    let opens = !waits(attributes) && attributes["page"].is_object();
    if let Some(report) = controller.report.as_mut() {
        if opens {
            report.next = Some(resource);
        } else {
            report.resource = dressed(&resource, env);
        }
    }
    controller.touched(io);
}

/// `Stop`.
fn stop(controller: &mut Controller, io: &mut Io, node: &str) {
    let Some(id) = draft_of(controller)
        .filter(|report| waits(&report.resource["attributes"]))
        .map(|report| report.id.clone())
    else {
        return;
    };
    for step in ["draft", "draft-poll"] {
        controller.block_cancel(io, node, step);
    }
    let request = write(
        "PATCH",
        &draft_path(&id),
        "report-drafts",
        Some(&id),
        object([("status", Value::from("cancelled"))]),
        empty_object(),
    );
    if !controller.block_http(io, node, "draft-stop", request) {
        look(controller, io, node);
    }
}

pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    match step {
        "draft" => follow(controller, io, env, node, reply),
        // It ended first: what it became is read.
        "draft-stop" if reply.ok_body().is_none() => look(controller, io, node),
        "draft-stop" => follow(controller, io, env, node, reply),
        "base" => base_answered(controller, io, Some(reply)),
        "save-changes" => {
            let base = draft_of(controller).and_then(base_id);
            match (reply.ok_body(), base) {
                (Some(_), Some(base)) => {
                    let params = Map::from_iter([("id".to_owned(), Value::from(base))]);
                    io.navigate(env.manifest, REPORT_ROUTE, params, false);
                }
                _ => failed(controller, io, env, "blocks.report.notice.saveFailed"),
            }
        }
        _ => {}
    }
}

pub(crate) fn fired(controller: &mut Controller, io: &mut Io, node: &str) {
    look(controller, io, node);
}

/// `saveChanges`: the draft's definition becomes the saved report's.
pub(crate) fn save_changes(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    let Some((base, definition)) = draft_of(controller)
        .and_then(|report| Some((base_id(report)?, report.definition.clone()?)))
    else {
        return;
    };
    if controller.block_busy(node, "save-changes") {
        return;
    }
    let request = write(
        "PATCH",
        &report_path(&base),
        "reports",
        Some(&base),
        object([("definition", definition)]),
        empty_object(),
    );
    if !controller.block_http(io, node, "save-changes", request) {
        failed(controller, io, env, "blocks.report.notice.saveFailed");
    }
}

/// The header's actions of a draft (R41): none until it has a report, and until it is known whose
/// report it changes.
pub(crate) fn actions(report: &ReportState) -> &'static [&'static str] {
    match &report.base {
        _ if !runs(report) => &[],
        None => &["refresh"],
        Some(Value::Null) => &["refresh", "save"],
        Some(_) => &["refresh", "saveChanges", "saveAsNew"],
    }
}

// ---- the conversation ----

/// The draft the next question goes on from; none when the last one is no longer served.
fn about(report: &ReportState) -> Value {
    if served(report) {
        object([("previous", linkage("report-drafts", &report.id))])
    } else {
        Value::Null
    }
}

fn chosen(controller: &Controller, node: &str) -> Vec<Value> {
    controller
        .local(node, "answers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// `answer {question, answer}`: with an answer to each of its questions the model is asked again.
fn answer(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, payload: &Value) {
    let Some(report) = draft_of(controller) else {
        return;
    };
    let questions = list_of(&report.resource["attributes"], "questions").to_vec();
    let place = |name: &str| {
        payload[name]
            .as_u64()
            .and_then(|place| usize::try_from(place).ok())
    };
    let (Some(at), Some(which)) = (place("question"), place("answer")) else {
        return;
    };
    let Some(text) = questions
        .get(at)
        .and_then(|one| list_of(one, "answers").get(which))
    else {
        return;
    };
    let mut answers = chosen(controller, node);
    answers.resize(questions.len(), Value::Null);
    answers[at] = text.clone();
    let all: Option<Vec<String>> = questions
        .iter()
        .zip(&answers)
        // A question with no answers to choose from is answered in the input.
        .filter(|(question, _)| !list_of(question, "answers").is_empty())
        .map(|(question, answer)| {
            Some(format!(
                "{} {}",
                str_of(question, "question").unwrap_or_default(),
                answer.as_str()?
            ))
        })
        .collect();
    controller.set_local(io, node, "answers", Value::Array(answers));
    if let Some(all) = all {
        ask(controller, io, env, node, &all.join("\n"));
    }
}

fn ask(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, question: &str) {
    let Some(about) = draft_of(controller).map(about) else {
        return;
    };
    report_ask::send(controller, io, env, node, question, about, None);
}

/// The conversation's events; false for another's.
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    name: &str,
    payload: &Value,
) -> bool {
    let Some(report) = draft_of(controller) else {
        return false;
    };
    let attributes = &report.resource["attributes"];
    let at = |name: &str| {
        payload[name]
            .as_u64()
            .and_then(|place| usize::try_from(place).ok())
            .unwrap_or(usize::MAX)
    };
    match name {
        "ask" => {
            let question = report_ask::text(controller, node);
            ask(controller, io, env, node, &question);
        }
        "stop" => stop(controller, io, node),
        "change" => {
            let row = list_of(attributes, "reading")
                .get(at("dataset"))
                .and_then(|dataset| list_of(dataset, "rows").get(at("row")))
                .and_then(|row| str_of(row, "text"))
                .map(str::to_owned);
            if let Some(row) = row {
                let phrase = message(
                    env,
                    "blocks.report.draft.changePhrase",
                    &[("text", Value::from(row))],
                );
                report_ask::typed(controller, io, node, &format!("{phrase} "));
            }
        }
        "answer" => answer(controller, io, env, node, payload),
        "suggest" => {
            let text = list_of(attributes, "suggestions")
                .get(at("index"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            if let Some(text) = text {
                ask(controller, io, env, node, &text);
            }
        }
        _ => return false,
    }
    true
}

/// The conversation's input.
pub(crate) fn input(
    controller: &Controller,
    node: &str,
    report: &ReportState,
    env: &Env<'_>,
) -> Value {
    let mut input = report_ask::input(
        controller,
        node,
        "draftLabel",
        "draftSubmit",
        Sent::Report,
        env,
    );
    if waits(&report.resource["attributes"]) {
        input["status"] = Value::from("waiting");
    }
    input
}

pub(crate) fn model(
    controller: &Controller,
    node: &str,
    report: &ReportState,
    env: &Env<'_>,
) -> Value {
    if report.origin != Origin::Draft {
        return Value::Null;
    }
    let attributes = &report.resource["attributes"];
    let say = |key: &str| Value::from(message(env, &format!("blocks.report.draft.{key}"), &[]));
    let status = str_of(attributes, "status").unwrap_or("queued");
    let working = waits(attributes);
    let progress = match (status, str_of(attributes, "step")) {
        ("queued", _) => say("step.queued"),
        ("running", Some("choosing")) => say("step.choosing"),
        ("running", Some("repairing")) => say("step.repairing"),
        ("running", _) => say("step.drafting"),
        _ => Value::Null,
    };
    let said = |tone: &str, key: &str| object([("tone", Value::from(tone)), ("text", say(key))]);
    let ended = match status {
        "completed" => said("info", "ready"),
        "needsAnswer" => said("info", "asks"),
        "cancelled" => said("info", "stopped"),
        "failed" => said(
            "danger",
            match str_of(attributes, "reason") {
                Some("AI_OFF") => "reason.off",
                Some("LIMIT_REACHED") => "reason.limit",
                Some("NOT_UNDERSTOOD") => "reason.notUnderstood",
                Some("TIMED_OUT") => "reason.timedOut",
                Some(OUTDATED) => "reason.outdated",
                Some(GONE) => "reason.gone",
                _ => "reason.unavailable",
            },
        ),
        _ => Value::Null,
    };
    let reading: Vec<Value> = list_of(attributes, "reading")
        .iter()
        .map(|dataset| {
            let rows = list_of(dataset, "rows")
                .iter()
                .map(|row| {
                    let kind = str_of(row, "kind").unwrap_or("measure");
                    object([
                        ("label", say(&format!("kind.{kind}"))),
                        ("text", row["text"].clone()),
                    ])
                })
                .collect();
            object([
                ("title", dataset["title"].clone()),
                ("rows", Value::Array(rows)),
            ])
        })
        .collect();
    let answers = chosen(controller, node);
    let questions: Vec<Value> = list_of(attributes, "questions")
        .iter()
        .enumerate()
        .map(|(index, question)| {
            let own = answers.get(index).unwrap_or(&Value::Null);
            let options = list_of(question, "answers")
                .iter()
                .map(|text| {
                    object([
                        ("text", text.clone()),
                        ("chosen", Value::Bool(own.is_string() && own == text)),
                    ])
                })
                .collect();
            object([
                ("question", question["question"].clone()),
                ("answers", Value::Array(options)),
            ])
        })
        .collect();
    let titled = |key: &str, items: &[Value]| {
        if items.is_empty() {
            Value::Null
        } else {
            object([("title", say(key)), ("items", Value::Array(items.to_vec()))])
        }
    };
    let personal = report.resource["meta"]["personalFieldsLeftOut"] == true;
    object([
        ("label", say("label")),
        ("status", Value::from(status)),
        (
            "earlier",
            Value::Array(list_of(attributes, "earlier").to_vec()),
        ),
        (
            "question",
            attributes.get("question").cloned().unwrap_or(Value::Null),
        ),
        ("progress", progress),
        ("stop", if working { say("stop") } else { Value::Null }),
        ("message", ended),
        (
            "reading",
            if reading.is_empty() {
                Value::Null
            } else {
                object([
                    ("title", say("reading")),
                    ("change", say("change")),
                    ("datasets", Value::Array(reading)),
                ])
            },
        ),
        (
            "assumptions",
            titled("assumptions", list_of(attributes, "assumptions")),
        ),
        (
            "personal",
            if personal {
                say("personal")
            } else {
                Value::Null
            },
        ),
        ("questions", Value::Array(questions)),
        (
            "suggestions",
            titled("suggestions", list_of(attributes, "suggestions")),
        ),
        (
            "empty",
            if runs(report) {
                Value::Null
            } else if working {
                say("comes")
            } else {
                say("none")
            },
        ),
    ])
}
