//! A saved report as a file (kn-dev spec p11/05 R14, R26, R27): the Download menu, a file being
//! made, and the file a mail's link names. Core makes the file as the caller; the page looks until
//! it is there and has the host save it. After ten seconds it is mailed instead, unless the reader
//! would rather wait. Kept on the page node as `file` (`{id, format, phase, wait}`), with its
//! notice `file`.

use serde_json::Value;

use crate::controller::{Controller, Env, encode_component};
use crate::display::{holds_permission, message};
use crate::egress::SaveRequest;
use crate::io::{Io, Reply};
use crate::json::{empty_object, object, str_of};
use crate::models::report_page::{code_of, delete, dismiss, get, linkage, notice, wanted, write};
use crate::report::{Origin, ReportState, list_of};

const FILES: &str = "/api/report-files";
/// What a host's context offers when it can save a file on the device.
const SAVES: &str = "save-files";
/// The address member a mail's link names its file by.
const QUERY: &str = "file";
/// How long the reader is kept waiting before the file is mailed instead (R27).
const SLOW_MS: u64 = 10_000;
/// The first look, and the longest wait between two.
const POLL_MS: u64 = 1_000;
const POLL_MAX_MS: u64 = 5_000;

/// Where the file stands for its reader.
mod phase {
    /// Being made while the reader waits.
    pub(super) const MAKING: &str = "making";
    /// Being made, and the reader said they wait.
    pub(super) const WAITING: &str = "waiting";
    /// Being made, and named by a link: a press saves it once it is there.
    pub(super) const LINKED: &str = "linked";
    /// Being made, and mailed then.
    pub(super) const MAILING: &str = "mailing";
    /// There, for a press to save.
    pub(super) const READY: &str = "ready";
    /// The host is saving it.
    pub(super) const SAVING: &str = "saving";
}

fn media_type(format: &str) -> &'static str {
    match format {
        "pdf" => "application/pdf",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        _ => "text/csv",
    }
}

fn path(id: &str) -> String {
    format!("{FILES}/{}", encode_component(id))
}

fn kept(controller: &Controller, node: &str) -> Option<Value> {
    controller
        .local(node, "file")
        .filter(|file| file.is_object())
        .cloned()
}

fn is_phase(file: &Value, phase: &str) -> bool {
    str_of(file, "phase") == Some(phase)
}

/// Whether this reader may take the page's report away as a file.
fn may(report: &ReportState, env: &Env<'_>) -> bool {
    report.origin == Origin::Saved && !env.read_only && holds_permission(env, "EXPORT_REPORTS")
}

/// Whether the page offers "Email it to me" in its menu: where the host cannot save a file, it is
/// the only way to one.
pub(crate) fn mails(report: &ReportState, env: &Env<'_>) -> bool {
    may(report, env) && !env.offers(SAVES)
}

/// The Download menu, where the host can save a file.
pub(crate) fn model(report: &ReportState, env: &Env<'_>) -> Option<Value> {
    if !may(report, env) || !env.offers(SAVES) {
        return None;
    }
    let item = |key: String, label: String| {
        object([("key", Value::from(key)), ("label", Value::from(label))])
    };
    let say = |key: &str| message(env, &format!("blocks.report.file.{key}"), &[]);
    let mut items = vec![
        item("pdf".to_owned(), say("pdf")),
        item("xlsx".to_owned(), say("xlsx")),
    ];
    let listed = list_of(report.page(), "datasets");
    for dataset in listed {
        let Some(key) = str_of(dataset, "key").filter(|_| str_of(dataset, "status") == Some("ok"))
        else {
            continue;
        };
        let records = str_of(dataset, "kind") == Some("records");
        let mut one = if listed.len() == 1 {
            item("csv".to_owned(), say("csv"))
        } else {
            let name = dataset["title"].clone();
            item(
                format!("csv:{key}"),
                message(env, "blocks.report.file.csvOf", &[("name", name)]),
            )
        };
        if records && !holds_permission(env, "EXPORT_RECORDS") {
            one["disabled"] = object([("reason", Value::from(say("records")))]);
        }
        items.push(one);
    }
    items.push(item("email".to_owned(), say("email")));
    Some(object([
        ("label", Value::from(say("download"))),
        ("items", Value::Array(items)),
    ]))
}

fn set(controller: &mut Controller, io: &mut Io, node: &str, file: Value) {
    controller.set_local(io, node, "file", file);
}

fn stop(controller: &mut Controller, io: &mut Io, node: &str) {
    for step in ["file", "file-look", "file-save", "file-poll", "file-slow"] {
        controller.block_cancel(io, node, step);
    }
}

fn say(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    (tone, text): (&str, String),
    action: Option<&str>,
) {
    let action = action.map(|key| message(env, &format!("blocks.report.file.{key}"), &[]));
    let end = if tone == "info" && action.is_some() {
        None
    } else {
        dismiss(env)
    };
    notice(controller, io, "file", Some((tone, text, action)), end);
}

fn tell(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    tone: &str,
    key: &str,
    action: Option<&str>,
) {
    let text = message(env, &format!("blocks.report.file.{key}"), &[]);
    say(controller, io, env, (tone, text), action);
}

/// It did not work: nothing of it goes on.
fn fail(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, text: String) {
    stop(controller, io, node);
    set(controller, io, node, Value::Null);
    say(controller, io, env, ("danger", text), None);
}

/// Why core would not make or hand out a file, in words.
fn refusal(env: &Env<'_>, reply: &Reply) -> String {
    let key = match (reply.error_status(), code_of(reply)) {
        (_, Some("REPORT_FILE_LIMIT")) => "file.limit",
        (_, Some("REPORT_BUSY")) => "file.busy",
        (_, Some("REPORT_FILE_STORAGE_FULL")) => "file.full",
        (_, Some("REPORT_RECORDS_NOT_EXPORTABLE")) => "file.records",
        (_, Some("REPORT_INVALID")) => "notice.invalid",
        (_, Some("REPORT_RESULT_OUTDATED")) => "file.outdated",
        (Some(404), _) => "file.gone",
        _ => "file.failed",
    };
    message(env, &format!("blocks.report.{key}"), &[])
}

/// Why a file could not be made, in words.
fn problem(env: &Env<'_>, format: &str, problem: &Value) -> String {
    let key = match (str_of(problem, "code"), str_of(problem, "of")) {
        (Some("REPORT_FILE_TOO_LARGE"), Some("pages")) => "file.tooManyPages",
        (Some("REPORT_FILE_TOO_LARGE"), Some("records")) => "file.tooManyRecords",
        (Some("REPORT_FILE_TOO_LARGE"), Some("content")) if format == "pdf" => "file.tooWide",
        (Some("REPORT_FILE_TOO_LARGE"), _) => "file.tooLarge",
        (Some("REPORT_FILE_NOT_ALLOWED"), _) => "file.notAllowed",
        (Some("REPORT_INVALID"), _) => "notice.invalid",
        (Some("QUERY_TIMEOUT"), _) => "file.timedOut",
        _ => "file.failed",
    };
    let limit = [("limit", problem["limit"].clone())];
    message(env, &format!("blocks.report.{key}"), &limit)
}

/// Asks for the file `choice` names (`pdf`, `xlsx`, `csv`, `csv:<data set>`, `email`) with the
/// values now chosen on the page.
pub(crate) fn choose(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    choice: &str,
) {
    let Some(report) = controller.report.as_ref().filter(|report| may(report, env)) else {
        return;
    };
    let (format, dataset) = match choice.split_once(':') {
        Some((format, dataset)) => (format, Some(dataset)),
        None => (choice, None),
    };
    let mail = format == "email";
    // What is mailed is the page as it reads: the PDF.
    let format = if mail { "pdf" } else { format };
    if !matches!(format, "pdf" | "xlsx" | "csv") || (!mail && !env.offers(SAVES)) {
        return;
    }
    let report = linkage("reports", &report.id);
    // A value that must be put right first is already said above the report.
    let Ok(values) = wanted(controller, env) else {
        return;
    };
    let mut attributes = object([
        ("format", Value::from(format)),
        ("timeZone", Value::from(env.time_zone)),
    ]);
    if let Some(dataset) = dataset {
        attributes["dataset"] = Value::from(dataset);
    }
    if !values.is_empty() {
        attributes["parameters"] = Value::Object(values);
    }
    if mail {
        attributes["emailMe"] = Value::Bool(true);
    }
    // One at a time: a new choice takes the place of a file still being made.
    forget(controller, io, node);
    let request = write(
        "POST",
        FILES,
        "report-files",
        None,
        attributes,
        object([("report", report)]),
    );
    let file = object([
        ("format", Value::from(format)),
        (
            "phase",
            Value::from(if mail { phase::MAILING } else { phase::MAKING }),
        ),
        ("wait", Value::from(POLL_MS)),
    ]);
    set(controller, io, node, file);
    if mail {
        tell(controller, io, env, "info", "mailing", None);
    } else {
        tell(controller, io, env, "info", "making", Some("stop"));
        controller.block_timer(io, node, "file-slow", SLOW_MS);
    }
    if !controller.block_http(io, node, "file", request) {
        let text = message(env, "blocks.report.file.failed", &[]);
        fail(controller, io, env, node, text);
    }
}

/// Leaves a file still being made for this reader alone: core stops making it.
fn forget(controller: &mut Controller, io: &mut Io, node: &str) {
    stop(controller, io, node);
    let Some(file) = kept(controller, node) else {
        return;
    };
    set(controller, io, node, Value::Null);
    if let Some(id) = str_of(&file, "id")
        && (is_phase(&file, phase::MAKING) || is_phase(&file, phase::WAITING))
    {
        controller.block_http(io, node, "file-delete", delete(&path(id)));
    }
}

/// Opens the file a mail's link names: a press saves it, since no page may by itself.
pub(crate) fn start(controller: &mut Controller, io: &mut Io, node: &str) {
    if let Some(id) = controller
        .query
        .get(QUERY)
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
    {
        controller.block_http(io, node, "file-open", get(&path(&id), &[]));
    }
}

fn mail(controller: &mut Controller, io: &mut Io, node: &str, id: &str, on: bool) {
    let request = write(
        "PATCH",
        &path(id),
        "report-files",
        Some(id),
        object([("emailMe", Value::Bool(on))]),
        empty_object(),
    );
    controller.block_http(io, node, "file-mail", request);
}

/// The notice's button, which is what the file's phase offers.
pub(crate) fn pressed(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    let Some(mut file) = kept(controller, node) else {
        return;
    };
    let id = str_of(&file, "id").map(str::to_owned);
    match str_of(&file, "phase") {
        Some(phase::MAKING | phase::WAITING) => {
            forget(controller, io, node);
            notice(controller, io, "file", None, None);
        }
        Some(phase::MAILING) if env.offers(SAVES) => {
            file["phase"] = Value::from(phase::WAITING);
            set(controller, io, node, file);
            tell(controller, io, env, "info", "making", Some("stop"));
            if let Some(id) = id {
                mail(controller, io, node, &id, false);
            }
        }
        Some(phase::READY) => save(controller, io, env, node, file),
        _ => {}
    }
}

/// Ten seconds are over (R27).
fn slow(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    let Some(mut file) = kept(controller, node).filter(|file| is_phase(file, phase::MAKING)) else {
        return;
    };
    // Core has not even taken it yet: there is nothing to mail.
    let Some(id) = str_of(&file, "id").map(str::to_owned) else {
        controller.block_timer(io, node, "file-slow", POLL_MS);
        return;
    };
    file["phase"] = Value::from(phase::MAILING);
    set(controller, io, node, file);
    tell(controller, io, env, "info", "slow", Some("wait"));
    mail(controller, io, node, &id, true);
}

fn save(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, mut file: Value) {
    let format = str_of(&file, "format").unwrap_or("pdf").to_owned();
    let content = format!("{}/content", path(str_of(&file, "id").unwrap_or_default()));
    let name = format!("report.{format}");
    let request = SaveRequest {
        path: &content,
        query: &[],
        accept: media_type(&format),
        name: &name,
    };
    file["phase"] = Value::from(phase::SAVING);
    set(controller, io, node, file);
    tell(controller, io, env, "info", "saving", None);
    if !controller.block_save(io, node, "file-save", &request) {
        let text = message(env, "blocks.report.file.failed", &[]);
        fail(controller, io, env, node, text);
    }
}

/// What core says of the file: looked at again while it is being made.
fn follow(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, resource: &Value) {
    let Some(mut file) = kept(controller, node) else {
        return;
    };
    let attributes = &resource["attributes"];
    file["id"] = resource["id"].clone();
    match str_of(attributes, "status") {
        Some("completed") if is_phase(&file, phase::MAILING) => {
            stop(controller, io, node);
            file["phase"] = Value::from(phase::READY);
            set(controller, io, node, file);
            let action = env.offers(SAVES).then_some("save");
            tell(controller, io, env, "success", "mailed", action);
        }
        Some("completed") if is_phase(&file, phase::LINKED) => {
            stop(controller, io, node);
            there(controller, io, env, node, file, attributes);
        }
        Some("completed") => {
            stop(controller, io, node);
            save(controller, io, env, node, file);
        }
        Some("failed") => {
            let format = str_of(&file, "format").unwrap_or_default();
            let text = problem(env, format, &attributes["problem"]);
            fail(controller, io, env, node, text);
        }
        _ => {
            let wait = file["wait"].as_u64().unwrap_or(POLL_MS);
            file["wait"] = Value::from((wait * 3 / 2).min(POLL_MAX_MS));
            set(controller, io, node, file);
            controller.block_timer(io, node, "file-poll", wait);
        }
    }
}

/// The file a link named is there: a press saves it, where the app can.
fn there(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    mut file: Value,
    attributes: &Value,
) {
    if !env.offers(SAVES) {
        set(controller, io, node, Value::Null);
        tell(controller, io, env, "info", "elsewhere", None);
        return;
    }
    file["phase"] = Value::from(phase::READY);
    set(controller, io, node, file);
    let name = [("name", attributes["name"].clone())];
    let text = message(env, "blocks.report.file.ready", &name);
    say(controller, io, env, ("success", text), Some("save"));
}

/// The file an answer is about; `None` for an answer that names none.
fn named(reply: &Reply) -> Option<Value> {
    let resource = &reply.ok_body()?["data"];
    str_of(resource, "id").map(|_| resource.clone())
}

/// A file a link named: there, or why not.
fn opened(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, reply: &Reply) {
    // The reader asked for another one meanwhile.
    if kept(controller, node).is_some() {
        return;
    }
    let Some(resource) = named(reply) else {
        let text = refusal(env, reply);
        say(controller, io, env, ("warning", text), None);
        return;
    };
    let file = object([
        ("id", resource["id"].clone()),
        ("format", resource["attributes"]["format"].clone()),
        ("phase", Value::from(phase::LINKED)),
        ("wait", Value::from(POLL_MS)),
    ]);
    set(controller, io, node, file);
    if matches!(
        str_of(&resource["attributes"], "status"),
        Some("queued" | "running")
    ) {
        tell(controller, io, env, "info", "making", None);
    }
    follow(controller, io, env, node, &resource);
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
        "file-open" => opened(controller, io, env, node, reply),
        "file-save" => match reply.error_status() {
            _ if reply.ok_body().is_some() => {
                set(controller, io, node, Value::Null);
                tell(controller, io, env, "success", "saved", None);
            }
            Some(_) => {
                let text = refusal(env, reply);
                fail(controller, io, env, node, text);
            }
            // The network blinked: the file is still there.
            None => {
                if let Some(mut file) = kept(controller, node) {
                    file["phase"] = Value::from(phase::READY);
                    set(controller, io, node, file);
                }
                tell(controller, io, env, "danger", "notSaved", Some("save"));
            }
        },
        "file" => match named(reply) {
            Some(resource) => follow(controller, io, env, node, &resource),
            None => {
                let text = refusal(env, reply);
                fail(controller, io, env, node, text);
            }
        },
        "file-look" => match (named(reply), reply.error_status()) {
            (Some(resource), _) => follow(controller, io, env, node, &resource),
            (None, Some(404 | 409 | 403)) => {
                let text = refusal(env, reply);
                fail(controller, io, env, node, text);
            }
            _ => controller.block_timer(io, node, "file-poll", POLL_MAX_MS),
        },
        // Nothing was mailed after all: say so only while that is what the reader was told.
        "file-mail" if reply.ok_body().is_none() => {
            if let Some(mut file) =
                kept(controller, node).filter(|file| is_phase(file, phase::MAILING))
            {
                file["phase"] = Value::from(phase::WAITING);
                set(controller, io, node, file);
                tell(controller, io, env, "info", "making", Some("stop"));
            }
        }
        _ => {}
    }
}

pub(crate) fn fired(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
) {
    match step {
        "file-slow" => slow(controller, io, env, node),
        "file-poll" => {
            if let Some(id) = kept(controller, node)
                .as_ref()
                .and_then(|file| str_of(file, "id"))
            {
                controller.block_http(io, node, "file-look", get(&path(id), &[]));
            }
        }
        _ => {}
    }
}

#[cfg(test)]
#[path = "report_files_tests.rs"]
mod tests;
