//! `kn.report-page` (kn-dev spec p11/02 R29, R34–R36): the page of a saved report. It sends one
//! run for the whole page, again 300 ms after a parameter changed, and only the last answer
//! counts; it writes the chosen values into the address and takes them back from it; it runs a
//! report in the background and offers the result; and it carries out the header's actions. The
//! definition, the parameters and the block form are `report.rs`; the share dialog is
//! `report_share.rs`, the drawer `report_drill.rs` with `report_changed.rs`. Kn-dev spec p11/03
//! adds the page of a draft (`report_draft.rs`) and of a definition the host was given, which run
//! through a preview; the question input (`report_ask.rs`); and the summary (`report_summary.rs`).
//!
//! Kept on the page node: `notices` (`[{key, …}]` as the model has them), `sheet` (the compact
//! parameter sheet is open), `dialog` (the open question), `background` (the run a notice is
//! about), and what the share dialog and the drawer keep.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env, encode_component};
use crate::daterange::preset;
use crate::display::message;
use crate::egress::Request;
use crate::format::format_value;
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{empty_object, object, str_of};
use crate::models::record_list::{link, link_with_query};
use crate::models::report_ask::Sent;
use crate::models::{
    home_reports, record_input, report_ask, report_block, report_changed, report_draft,
    report_drill, report_files, report_sent, report_share, report_summary,
};
use crate::report::{Kind, Origin, PREFIX, Param, ReportState};

pub(crate) use crate::report::KEY;

/// The pause between a parameter's change and the run it starts (R34).
const PAUSE_MS: u64 = 300;
/// How long "just now" is true.
const JUST_NOW_MS: u64 = 60_000;
/// A background run's first look, and the longest wait between two.
const POLL_MS: u64 = 3_000;
const POLL_MAX_MS: u64 = 10_000;
/// The wait before a busy server is asked again, doubled each time.
const RETRY_MS: u64 = 2_000;
/// How often a busy server is asked again before the reader is told.
const RETRIES: u64 = 3;
/// `reports.displayName`'s length.
pub(crate) const NAME_MAX: usize = 255;
/// How long the first figures wait to learn whether a summary can come with them.
const OPTIONS_MS: u64 = 400;
const JSON_API: &str = "application/vnd.api+json";
pub(crate) const RUNS: &str = "/api/report-runs";
/// A definition's run: a draft's, or one the host was given.
pub(crate) const PREVIEWS: &str = "/api/report-previews";
const REPORTS: &str = "/api/reports";
const TRANSFERS: &str = "/api/report-transfers";
/// The routes a report's page goes to.
pub(crate) const REPORT_ROUTE: &str = "core.app.report";
const LIBRARY_ROUTE: &str = "core.app.reports";
/// The report builder's two addresses (kn-dev spec p11/04 R1).
pub(crate) const NEW_ROUTE: &str = "core.app.report-new";
pub(crate) const EDIT_ROUTE: &str = "core.app.report-edit";
/// Where a report is scheduled (kn-dev spec p11/06 R27).
const SCHEDULE_ROUTE: &str = "core.app.report-schedule";

// ---- requests ----

pub(crate) fn json_api(mut request: Request) -> Request {
    if request.body.is_some() {
        request
            .headers
            .insert("Content-Type".into(), Value::from(JSON_API));
    }
    request
        .headers
        .insert("Accept".into(), Value::from(JSON_API));
    request
}

pub(crate) fn get(path: &str, query: &[(&str, &str)]) -> Request {
    let query = query
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    json_api(Request::get(path, query, REQUEST_TIMEOUT_MS))
}

/// A write of one resource: `{data: {type, id?, attributes?, relationships?}}`.
pub(crate) fn write(
    method: &'static str,
    path: &str,
    kind: &str,
    id: Option<&str>,
    attributes: Value,
    relationships: Value,
) -> Request {
    let mut data = object([("type", Value::from(kind))]);
    if let Some(id) = id {
        data["id"] = Value::from(id);
    }
    for (name, value) in [("attributes", attributes), ("relationships", relationships)] {
        if value.as_object().is_some_and(|members| !members.is_empty()) {
            data[name] = value;
        }
    }
    let mut request = Request::post(path, object([("data", data)]), REQUEST_TIMEOUT_MS);
    request.method = method;
    json_api(request)
}

pub(crate) fn delete(path: &str) -> Request {
    let mut request = Request::get(path, Vec::new(), REQUEST_TIMEOUT_MS);
    request.method = "DELETE";
    json_api(request)
}

pub(crate) fn linkage(kind: &str, id: &str) -> Value {
    object([(
        "data",
        object([("type", Value::from(kind)), ("id", Value::from(id))]),
    )])
}

pub(crate) fn report_path(id: &str) -> String {
    format!("{REPORTS}/{}", encode_component(id))
}

/// The code of an error answer's first error.
pub(crate) fn code_of(reply: &Reply) -> Option<&str> {
    match reply {
        Reply::Answer {
            status,
            body: Some(body),
            ..
        } if *status >= 400 => str_of(&body["errors"][0], "code"),
        _ => None,
    }
}

pub(crate) fn node_of(controller: &Controller) -> Option<String> {
    controller.report.as_ref().map(|report| report.node.clone())
}

pub(crate) fn report_id(controller: &Controller) -> String {
    controller
        .report
        .as_ref()
        .map(|report| report.id.clone())
        .unwrap_or_default()
}

// ---- notices ----

pub(crate) fn notices(controller: &Controller, node: &str) -> Vec<Value> {
    controller
        .local(node, "notices")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Sets the notice `key`, or takes it away.
pub(crate) fn notice(
    controller: &mut Controller,
    io: &mut Io,
    key: &str,
    said: Option<(&str, String, Option<String>)>,
    dismiss: Option<String>,
) {
    let Some(node) = node_of(controller) else {
        return;
    };
    let mut all = notices(controller, &node);
    let at = all.iter().position(|each| str_of(each, "key") == Some(key));
    let new = said.map(|(tone, text, action)| {
        object([
            ("key", Value::from(key)),
            ("tone", Value::from(tone)),
            ("text", Value::from(text)),
            ("action", action.map_or(Value::Null, Value::from)),
            ("dismissLabel", dismiss.map_or(Value::Null, Value::from)),
        ])
    });
    match (at, new) {
        (None, None) => return,
        (Some(at), Some(new)) if all[at] == new => return,
        (Some(at), Some(new)) => all[at] = new,
        (Some(at), None) => {
            all.remove(at);
        }
        (None, Some(new)) => all.push(new),
    }
    controller.set_local(io, &node, "notices", Value::Array(all));
}

pub(crate) fn dismiss(env: &Env<'_>) -> Option<String> {
    Some(message(env, "blocks.report.dismiss", &[]))
}

/// Something the reader asked for did not happen.
pub(crate) fn failed(controller: &mut Controller, io: &mut Io, env: &Env<'_>, key: &str) {
    let text = message(env, key, &[]);
    notice(
        controller,
        io,
        "action",
        Some(("danger", text, None)),
        dismiss(env),
    );
}

// ---- parameters ----

/// Writes one parameter's value into its input.
fn put(controller: &mut Controller, io: &mut Io, env: &Env<'_>, param: &Param, value: &Value) {
    let writes = param.writes(value, env);
    if !controller.is_live() {
        controller.seed_state(writes);
    } else if !controller.write_all(io, &writes) {
        return;
    }
    match param.kind {
        Kind::DateRange => {
            // The input shows its last own choice when no preset is named: a hand-set range is
            // `custom`, none is nothing.
            let chosen = match value {
                Value::Object(range) => range
                    .get("preset")
                    .cloned()
                    .unwrap_or_else(|| Value::from("custom")),
                _ => Value::from(""),
            };
            controller.set_local(io, &param.node, "chosen", chosen);
        }
        // Its label is read when the input starts.
        Kind::Reference => {
            let key = controller
                .node(&param.node)
                .and_then(|node| str_of(node, "type"))
                .unwrap_or_default()
                .to_owned();
            controller.restart_block(io, env, &param.node, &key);
        }
        _ => {}
    }
}

pub(crate) fn params(controller: &Controller) -> Vec<Param> {
    controller
        .report
        .as_ref()
        .map(|report| report.params.clone())
        .unwrap_or_default()
}

/// Takes the values the address names (R29), the default of each it does not; one a parameter
/// does not accept is dropped with a notice.
pub(crate) fn take_address(controller: &mut Controller, io: &mut Io, env: &Env<'_>) {
    let named: Map<String, Value> = crate::report::addressed(&controller.query)
        .map(|(key, text)| (key.to_owned(), Value::from(text)))
        .collect();
    let mut dropped = named
        .keys()
        .any(|key| !params(controller).iter().any(|param| param.key == *key));
    let first = controller
        .report
        .as_ref()
        .map(|report| report.first.clone())
        .unwrap_or_default();
    for param in params(controller) {
        let value = match named.get(&param.key).and_then(Value::as_str) {
            Some(text) => param.addressed(text).unwrap_or_else(|_| {
                dropped = true;
                param.start()
            }),
            None => first
                .get(&param.key)
                .map_or_else(|| param.start(), |value| param.read(value)),
        };
        if param.value(controller) != Ok(value.clone()) || param.kind == Kind::DateRange {
            put(controller, io, env, &param, &value);
        }
    }
    let said = dropped.then(|| {
        (
            "warning",
            message(env, "blocks.report.notice.address", &[]),
            None,
        )
    });
    notice(controller, io, "address", said, dismiss(env));
}

/// The values a reader chose, for the same page with a changed definition.
pub(crate) fn chosen(controller: &Controller) -> Map<String, Value> {
    let read = |param: &Param| {
        let value = param.value(controller).ok()?;
        (value != param.start()).then(|| (param.key.clone(), value))
    };
    params(controller).iter().filter_map(read).collect()
}

/// The values that differ from the report's own, as a run takes them; `Err` is what the reader
/// must put right first.
pub(crate) fn wanted(controller: &Controller, env: &Env<'_>) -> Result<Map<String, Value>, String> {
    let mut out = Map::new();
    for param in params(controller) {
        let label = Value::from(param.label.as_str());
        let value = param.value(controller).map_err(|_| {
            let key = match param.kind {
                Kind::Number => "blocks.report.notice.number",
                Kind::Date => "blocks.report.notice.date",
                _ => "blocks.report.notice.value",
            };
            message(env, key, &[("name", label.clone())])
        })?;
        if value.is_null() && param.required {
            return Err(message(
                env,
                "blocks.report.notice.required",
                &[("name", label)],
            ));
        }
        if value != param.start() {
            out.insert(param.key.clone(), value);
        }
    }
    Ok(out)
}

/// After every change of the page: a value that moved starts the pause before the next run. True
/// when it did something.
pub(crate) fn sync(controller: &mut Controller, io: &mut Io, env: &Env<'_>) -> bool {
    let Some(node) = node_of(controller) else {
        return false;
    };
    // A draft that has no report yet runs nothing, and the first run is about to be sent.
    if controller
        .report
        .as_ref()
        .is_some_and(|report| report.origin == Origin::Draft && !report_draft::runs(report))
        || controller.block_busy(&node, "first")
        || report_block::misfit(controller)
    {
        return false;
    }
    let wants = wanted(controller, env);
    let before = notices(controller, &node);
    let said = wants
        .as_ref()
        .err()
        .map(|text| ("warning", text.clone(), None));
    notice(controller, io, "value", said, None);
    let moved = notices(controller, &node) != before;
    let Some(report) = controller.report.as_ref() else {
        return moved;
    };
    match wants {
        Ok(wants) if report.sent.as_ref() != Some(&wants) => {
            if report.waiting.as_ref() == Some(&wants) {
                return moved;
            }
            if let Some(report) = controller.report.as_mut() {
                report.waiting = Some(wants);
            }
            controller.block_timer(io, &node, "pause", PAUSE_MS);
            true
        }
        // Back at what was asked for, or not yet a value: nothing waits.
        _ if report.waiting.is_some() => {
            if let Some(report) = controller.report.as_mut() {
                report.waiting = None;
            }
            controller.block_cancel(io, &node, "pause");
            true
        }
        _ => moved,
    }
}

/// The chosen values as the address holds them.
pub(crate) fn query_of(controller: &Controller, values: &Map<String, Value>) -> Map<String, Value> {
    params(controller)
        .iter()
        .filter_map(|param| {
            let value = values.get(&param.key)?;
            Some((
                format!("{PREFIX}{}", param.key),
                Value::from(param.address(value)),
            ))
        })
        .collect()
}

/// Writes the chosen values into the address when it does not have them (R29): one history entry.
fn write_address(controller: &mut Controller, io: &mut Io, values: &Map<String, Value>) {
    let query = query_of(controller, values);
    let has: Map<String, Value> = controller
        .query
        .iter()
        .filter(|(name, _)| name.starts_with(PREFIX))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    if has == query {
        return;
    }
    controller.query.retain(|name, _| !name.starts_with(PREFIX));
    controller.query.extend(query.clone());
    controller.write_parameters(io, query);
}

// ---- runs ----

fn run_request(
    controller: &Controller,
    env: &Env<'_>,
    values: &Map<String, Value>,
    mode: &str,
) -> Request {
    let mut attributes = object([("timeZone", Value::from(env.time_zone))]);
    if !values.is_empty() {
        attributes["parameters"] = Value::Object(values.clone());
    }
    if let Some(definition) = controller
        .report
        .as_ref()
        .and_then(|report| report.definition.clone())
    {
        attributes["definition"] = definition;
        return write(
            "POST",
            PREVIEWS,
            "report-previews",
            None,
            attributes,
            empty_object(),
        );
    }
    attributes["mode"] = Value::from(mode);
    let embed = controller
        .report
        .as_ref()
        .and_then(|report| report.embed.as_ref());
    if let Some(seconds) = embed.and_then(|embed| embed.max_age) {
        attributes["maxAgeSeconds"] = Value::from(seconds);
    }
    if mode == "live"
        && controller
            .report
            .as_ref()
            .is_some_and(|report| report.summarized)
    {
        attributes["summary"] = Value::Bool(true);
    }
    write(
        "POST",
        RUNS,
        "report-runs",
        None,
        attributes,
        object([("report", linkage("reports", &report_id(controller)))]),
    )
}

/// Runs the report and asks for its summary, when there can be one (kn-dev spec p11/03 R30).
fn run_with_summary(controller: &mut Controller, io: &mut Io, env: &Env<'_>) {
    let summarized = report_summary::wanted(controller);
    if let Some(report) = controller.report.as_mut() {
        report.summarized = summarized;
    }
    run(controller, io, env);
}

/// Runs the report with what is chosen now; an earlier run still out is dropped.
fn run(controller: &mut Controller, io: &mut Io, env: &Env<'_>) {
    if let Some(values) = ask(controller, io, env) {
        write_address(controller, io, &values);
    }
}

/// Sends the run, and answers the values it was asked for.
pub(crate) fn ask(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
) -> Option<Map<String, Value>> {
    let node = node_of(controller)?;
    let values = wanted(controller, env).ok()?;
    if report_block::misfit(controller) {
        return None;
    }
    controller.block_cancel(io, &node, "retry");
    if let Some(report) = controller.report.as_mut() {
        report.sent = Some(values.clone());
        report.waiting = None;
    }
    if !report_block::queued(controller, io, &node) {
        send(controller, io, env, &node, &values);
    }
    controller.touched(io);
    Some(values)
}

/// Sends the run of `values`.
pub(crate) fn send(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    values: &Map<String, Value>,
) {
    let request = run_request(controller, env, values, "live");
    if !controller.block_http(io, node, "run", request) {
        run_failed(controller, io, env, "blocks.report.notice.failed");
    }
}

pub(crate) fn run_failed(controller: &mut Controller, io: &mut Io, env: &Env<'_>, key: &str) {
    let text = message(env, key, &[]);
    if let Some(report) = controller.report.as_mut() {
        report.failed = Some(text.clone());
    }
    let again = message(env, "blocks.report.again", &[]);
    notice(
        controller,
        io,
        "run",
        Some(("danger", text, Some(again))),
        None,
    );
}

fn run_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    reply: &Reply,
) {
    if reply.error_status() == Some(429) {
        let tried = controller
            .local(node, "tried")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let (times, longest) = if report_block::is_embedded(controller) {
            report_block::RETRY
        } else {
            (RETRIES, u64::MAX)
        };
        if tried < times {
            controller.set_local(io, node, "tried", Value::from(tried + 1));
            controller.block_timer(io, node, "retry", (RETRY_MS << tried).min(longest));
            return;
        }
    }
    controller.set_local(io, node, "tried", Value::from(0));
    let result = reply.ok_body().and_then(|body| {
        // A preview is its own result; a run includes it.
        if str_of(&body["data"], "type") == Some("report-previews") {
            return Some(body["data"]["attributes"].clone());
        }
        body["included"]
            .as_array()?
            .iter()
            .find(|one| str_of(one, "type") == Some("report-results"))
            .map(|one| one["attributes"].clone())
    });
    match result {
        Some(result) => {
            let values = controller
                .report
                .as_ref()
                .and_then(|report| report.sent.clone())
                .unwrap_or_default();
            // A kept result says when it was built (kn-dev spec p11/07 R5).
            let built = str_of(&result, "ranAt")
                .filter(|_| report_block::is_embedded(controller))
                .unwrap_or(env.now)
                .parse()
                .ok();
            show(controller, io, env, node, result, values, built);
            if let Some(body) = reply.ok_body() {
                report_summary::ran(controller, io, node, &body["data"]);
            }
        }
        None => {
            let key = match (reply.error_status(), code_of(reply)) {
                (_, Some("REPORT_INVALID")) => "blocks.report.notice.invalid",
                (Some(429), _) => "blocks.report.notice.busy",
                (Some(404), _) => "blocks.report.notice.gone",
                // The relay's own limit (kn-dev spec p11/03 R8).
                (Some(413), _) if env.read_only => "blocks.report.notice.tooLarge",
                _ => "blocks.report.notice.failed",
            };
            run_failed(controller, io, env, key);
        }
    }
    controller.touched(io);
}

/// Shows a result.
fn show(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    result: Value,
    values: Map<String, Value>,
    at: Option<jiff::Timestamp>,
) {
    if let Some(report) = controller.report.as_mut() {
        report.answered(result, values, at, env);
    }
    report_summary::clear(controller, io, node);
    notice(controller, io, "run", None, None);
    controller.block_timer(io, node, "old", JUST_NOW_MS);
    controller.touched(io);
}

// ---- background (R27, R36) ----

/// Runs what is shown again with more time, without holding the page.
pub(crate) fn background(controller: &mut Controller, io: &mut Io, env: &Env<'_>) {
    let Some(node) = node_of(controller) else {
        return;
    };
    let saved = controller
        .report
        .as_ref()
        .is_some_and(|report| report.definition.is_none());
    if controller.block_busy(&node, "background") || env.read_only || !saved {
        return;
    }
    let values = controller
        .report
        .as_ref()
        .map(|report| report.shown.clone())
        .unwrap_or_default();
    let request = run_request(controller, env, &values, "background");
    if !controller.block_http(io, &node, "background", request) {
        failed(controller, io, env, "blocks.report.notice.backgroundFailed");
    }
}

/// Whether a finished run's result can still be opened.
fn kept(attributes: &Value, env: &Env<'_>) -> bool {
    str_of(attributes, "resultUntil").is_some_and(|until| {
        match (
            until.parse::<jiff::Timestamp>(),
            env.now.parse::<jiff::Timestamp>(),
        ) {
            (Ok(until), Ok(now)) => until > now,
            _ => false,
        }
    })
}

/// Says where the caller's background run stands, and looks again while it goes on.
fn follow(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, run: &Value) {
    let attributes = &run["attributes"];
    let kept = kept(attributes, env);
    let waits = matches!(str_of(attributes, "status"), Some("queued" | "running"));
    let said = if waits {
        (
            "info",
            message(env, "blocks.report.notice.building", &[]),
            Some(message(env, "blocks.report.cancel", &[])),
        )
    } else if kept {
        (
            "success",
            message(env, "blocks.report.notice.built", &[]),
            Some(message(env, "blocks.report.open", &[])),
        )
    } else {
        let key = match str_of(attributes, "status") {
            Some("timedOut") => "blocks.report.notice.backgroundTimedOut",
            Some("cancelled") => "blocks.report.notice.backgroundCancelled",
            _ => "blocks.report.notice.backgroundFailed",
        };
        ("warning", message(env, key, &[]), None)
    };
    controller.set_local(io, node, "background", run.clone());
    let end = if waits { None } else { dismiss(env) };
    notice(controller, io, "background", Some(said), end);
    if waits {
        let wait = controller
            .local(node, "poll")
            .and_then(Value::as_u64)
            .unwrap_or(POLL_MS);
        controller.block_timer(io, node, "poll", wait);
        controller.set_local(
            io,
            node,
            "poll",
            Value::from((wait * 3 / 2).min(POLL_MAX_MS)),
        );
    } else {
        controller.set_local(io, node, "poll", Value::from(POLL_MS));
    }
}

fn background_run(controller: &Controller, node: &str) -> Option<String> {
    controller
        .local(node, "background")
        .and_then(|run| str_of(run, "id"))
        .map(str::to_owned)
}

/// The button of the background notice: stops a run that goes on, opens one that ended.
fn background_action(controller: &mut Controller, io: &mut Io, node: &str) {
    let Some(id) = background_run(controller, node) else {
        return;
    };
    let path = format!("{RUNS}/{}", encode_component(&id));
    let waits = controller
        .local(node, "background")
        .and_then(|run| str_of(&run["attributes"], "status"))
        .is_some_and(|status| matches!(status, "queued" | "running"));
    if waits {
        controller.block_cancel(io, node, "poll");
        let stop = object([("status", Value::from("cancelled"))]);
        let request = write(
            "PATCH",
            &path,
            "report-runs",
            Some(&id),
            stop,
            empty_object(),
        );
        controller.block_http(io, node, "status", request);
    } else {
        controller.block_http(io, node, "result", get(&format!("{path}/result"), &[]));
    }
}

/// A kept result opens with the values it was built with, and runs nothing.
fn opened_result(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    reply: &Reply,
) {
    let Some(result) = reply
        .ok_body()
        .map(|body| body["data"]["attributes"].clone())
        .filter(Value::is_object)
    else {
        let key = if code_of(reply) == Some("REPORT_RESULT_OUTDATED") {
            "blocks.report.notice.outdated"
        } else {
            "blocks.report.notice.failed"
        };
        notice(controller, io, "background", None, None);
        failed(controller, io, env, key);
        return;
    };
    for param in params(controller) {
        let value = param.read(&result["parameters"][&param.key]);
        put(controller, io, env, &param, &value);
    }
    let values = wanted(controller, env).unwrap_or_default();
    controller.block_cancel(io, node, "run");
    controller.block_cancel(io, node, "pause");
    if let Some(report) = controller.report.as_mut() {
        report.sent = Some(values.clone());
        report.waiting = None;
    }
    write_address(controller, io, &values);
    let at = str_of(&result, "ranAt").and_then(|at| at.parse().ok());
    show(controller, io, env, node, result, values, at);
    notice(controller, io, "background", None, None);
}

// ---- the block ----

pub(crate) fn start(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    let Some(report) = controller.report.as_ref() else {
        return;
    };
    if report.embed.is_some() {
        report_block::opened(controller, io, env);
        return;
    }
    let origin = report.origin;
    let summary = report.page()["summary"] == true;
    if origin == Origin::Draft {
        if report_draft::runs(report) {
            ask(controller, io, env);
        }
        if !env.read_only {
            report_draft::start(controller, io, node);
        }
        return;
    }
    if origin == Origin::Given && report.result.is_some() {
        // Its author moved a block: the figures are the same (kn-dev spec p11/04 R20).
        controller.block_timer(io, node, "old", JUST_NOW_MS);
        return;
    }
    if origin == Origin::Given || env.read_only {
        ask(controller, io, env);
        return;
    }
    controller.block_http(io, node, "options", get(report_ask::OPTIONS, &[]));
    if summary {
        // One run holds the figures and the facts of their summary, so it waits a moment to learn
        // whether there can be one; the figures never wait longer than that.
        controller.block_timer(io, node, "first", OPTIONS_MS);
    } else {
        // Opening a page adds nothing to the history.
        ask(controller, io, env);
    }
    let id = report_id(controller);
    let latest = get(
        RUNS,
        &[
            ("filter[report][eq]", id.as_str()),
            ("filter[mode][eq]", "background"),
            ("sort", "-createdAt"),
            ("page[size]", "1"),
        ],
    );
    controller.block_http(io, node, "latest", latest);
    report_files::start(controller, io, node);
}

/// `report-options` answered; a failed read offers nothing.
fn options_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    reply: &Reply,
) {
    let options = reply
        .ok_body()
        .map(|body| body["data"]["attributes"].clone())
        .filter(Value::is_object)
        .unwrap_or_else(empty_object);
    if options["delivery"].is_object() {
        let id = report_id(controller);
        report_sent::start(controller, io, node, &id);
    }
    if let Some(report) = controller.report.as_mut() {
        report.options = Some(options);
    }
    if controller.block_busy(node, "first") {
        controller.block_cancel(io, node, "first");
        let summarized = report_summary::wanted(controller);
        if let Some(report) = controller.report.as_mut() {
            report.summarized = summarized;
        }
        ask(controller, io, env);
    } else if controller
        .report
        .as_ref()
        .is_some_and(|report| report.result.is_some())
    {
        report_summary::offer(controller, io, node);
    }
    controller.touched(io);
}

/// The resource read again after a change of the report itself: its words, who may open it and
/// what the caller may do now. Its figures and its blocks stay.
pub(crate) fn reread(controller: &mut Controller, io: &mut Io) {
    let Some(node) = node_of(controller) else {
        return;
    };
    let path = report_path(&report_id(controller));
    controller.block_http(io, &node, "reread", get(&path, &[]));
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
        "run" => run_answered(controller, io, env, node, reply),
        "options" => options_answered(controller, io, env, node, reply),
        "summary" => report_summary::answered(controller, io, node, reply),
        "ask" => report_ask::answered(controller, io, env, node, reply),
        "explain" => report_changed::answered(controller, io, node, reply),
        "draft" | "draft-stop" | "base" | "save-changes" => {
            report_draft::answered(controller, io, env, node, step, reply);
        }
        "latest" => {
            // A run still going, or one whose result is kept: anything else is old news.
            let run = reply.ok_body().map(|body| body["data"][0].clone());
            if let Some(run) = run.filter(|run| {
                let attributes = &run["attributes"];
                matches!(str_of(attributes, "status"), Some("queued" | "running"))
                    || kept(attributes, env)
            }) {
                follow(controller, io, env, node, &run);
            }
        }
        "background" => match reply.ok_body() {
            Some(body) => {
                let run = body["data"].clone();
                follow(controller, io, env, node, &run);
            }
            None => {
                let key = if reply.error_status() == Some(429) {
                    "blocks.report.notice.busy"
                } else {
                    "blocks.report.notice.backgroundFailed"
                };
                failed(controller, io, env, key);
            }
        },
        "status" => match reply.ok_body() {
            Some(body) => {
                let run = body["data"].clone();
                follow(controller, io, env, node, &run);
            }
            // It ended first, or the network blinked: the next look tells.
            None => controller.block_timer(io, node, "poll", POLL_MAX_MS),
        },
        "result" => opened_result(controller, io, env, node, reply),
        "reread" => {
            if let Some(resource) = reply
                .ok_body()
                .map(|body| body["data"].clone())
                .filter(|resource| resource["attributes"]["page"].is_object())
            {
                if let Some(report) = controller.report.as_mut() {
                    report.resource = resource;
                }
                controller.touched(io);
            } else if reply.error_status() == Some(404) {
                run_failed(controller, io, env, "blocks.report.notice.gone");
            }
        }
        "copy" => {
            let id = reply
                .ok_body()
                .and_then(|body| str_of(&body["data"], "id"))
                .map(str::to_owned);
            match id {
                Some(id) => {
                    let params = Map::from_iter([("id".to_owned(), Value::from(id))]);
                    io.navigate(env.manifest, REPORT_ROUTE, params, false);
                }
                None => failed(controller, io, env, "blocks.report.notice.copyFailed"),
            }
        }
        step if home_reports::page_owns(step) => {
            home_reports::page_answered(controller, io, env, node, step, reply);
        }
        step if step.starts_with("sent") => {
            report_sent::answered(controller, io, env, node, step, reply);
        }
        step if step.starts_with("file") => {
            report_files::answered(controller, io, env, node, step, reply);
        }
        step if step.starts_with("dialog") => {
            dialog_answered(controller, io, env, node, step, reply);
        }
        step if step.starts_with("share") => {
            report_share::answered(controller, io, env, node, step, reply);
        }
        "drill" => report_drill::answered(controller, io, node, reply),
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
        // A choice changed: the figures alone (kn-dev spec p11/03 R30).
        "pause" => {
            if let Some(report) = controller.report.as_mut() {
                report.summarized = false;
            }
            run(controller, io, env);
        }
        "retry" => run(controller, io, env),
        "first" => {
            ask(controller, io, env);
        }
        "summary-poll" => report_summary::again(controller, io, node),
        "draft-poll" => report_draft::fired(controller, io, node),
        "old" => controller.touched(io),
        "poll" => {
            if let Some(id) = background_run(controller, node) {
                let path = format!("{RUNS}/{}", encode_component(&id));
                controller.block_http(io, node, "status", get(&path, &[]));
            }
        }
        "share-pause" => report_share::find(controller, io, node),
        "file-slow" | "file-poll" => report_files::fired(controller, io, env, node, step),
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
        "action" => action(controller, io, env, node, key),
        "download" => report_files::choose(controller, io, env, node, key),
        "notice" => match key {
            "run" => run(controller, io, env),
            "background" => background_action(controller, io, node),
            "file" => report_files::pressed(controller, io, env, node),
            _ => {}
        },
        "dismiss" => notice(controller, io, key, None, None),
        "sheet" => {
            let open = payload["open"] == true;
            controller.set_local(io, node, "sheet", Value::Bool(open));
        }
        "clear" => {
            let param = controller
                .report
                .as_ref()
                .and_then(|report| report.param(key))
                .filter(|param| !param.required)
                .cloned();
            if let Some(param) = param {
                put(controller, io, env, &param, &Value::Null);
            }
        }
        _ if controller
            .local(node, "dialog")
            .is_some_and(Value::is_object) =>
        {
            dialog_event(controller, io, env, node, name, payload);
        }
        _ if report_share::is_open(controller, node) => {
            report_share::event(controller, io, env, node, name, payload);
        }
        "close" => report_drill::close(controller, io, node),
        "explain" => report_changed::ask(controller, io, node),
        "explainBy" => {
            let field = str_of(payload, "value").unwrap_or_default();
            report_changed::choose(controller, io, node, field);
        }
        "summarize" => run_with_summary(controller, io, env),
        "question" => {
            let text = str_of(payload, "value").unwrap_or_default();
            report_ask::typed(controller, io, node, text);
        }
        _ if report_draft::event(controller, io, env, node, name, payload) => {}
        "ask" if asks(controller, env) => {
            let question = report_ask::text(controller, node);
            let about = object([("report", linkage("reports", &report_id(controller)))]);
            report_ask::send(controller, io, env, node, &question, about, None);
        }
        _ => return false,
    }
    true
}

fn action(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, key: &str) {
    if key == "refresh" {
        report_block::refreshed(controller);
        // A preset is resolved again, so "this month" is this month's.
        for param in params(controller) {
            if let (Kind::DateRange, Ok(value)) = (param.kind, param.value(controller)) {
                put(controller, io, env, &param, &value);
            }
        }
        run_with_summary(controller, io, env);
        return;
    }
    let Some(report) = controller.report.as_ref() else {
        return;
    };
    if key == "addToHome" && report.origin == Origin::Saved && home_reports::adds(controller, env) {
        notice(controller, io, "action", None, None);
        home_reports::add_page(controller, io, env, node);
        return;
    }
    if key == "stopGetting" {
        notice(controller, io, "action", None, None);
        report_sent::stop(controller, io, node);
        return;
    }
    if !allowed(report, key, env) {
        return;
    }
    notice(controller, io, "action", None, None);
    match key {
        "share" => report_share::open(controller, io, env, node),
        "email" => report_files::choose(controller, io, env, node, key),
        "copy" => copy(controller, io, env, node),
        "saveChanges" => report_draft::save_changes(controller, io, env, node),
        "rename" | "move" | "publish" | "takeBack" | "delete" | "save" | "saveAsNew" => {
            open_dialog(controller, io, env, node, key);
        }
        _ => {}
    }
}

/// Whether the page offers the action now.
fn allowed(report: &ReportState, key: &str, env: &Env<'_>) -> bool {
    if report.embed.is_some() {
        return false;
    }
    match report.origin {
        Origin::Draft => !env.read_only && report_draft::actions(report).contains(&key),
        Origin::Given => key == "refresh",
        Origin::Saved if key == "email" => report_files::mails(report, env),
        Origin::Saved => key == "refresh" || (report.may(key) && !env.read_only),
    }
}

/// Whether this host can draw the report builder, and the reader may use it (kn-dev spec p11/04
/// R1): the builder is a screen of the web, and a phone has no room for it (R34).
pub(crate) fn builds(controller: &Controller, env: &Env<'_>) -> bool {
    env.offers("report-builder")
        && !env.read_only
        && !controller.compact
        && crate::display::holds_permission(env, "CREATE_REPORTS")
}

/// The way into the builder (kn-dev spec p11/04 R1, R5): a saved report's **Edit**, off with the
/// reason where its definition is withheld, or a draft's **Edit in builder**.
fn edit_item(controller: &Controller, report: &ReportState, env: &Env<'_>) -> Option<Value> {
    if !builds(controller, env) || report.embed.is_some() {
        return None;
    }
    let of = |id: &str| Map::from_iter([("id".to_owned(), Value::from(id))]);
    let (label, link) = match (report.origin, &report.base) {
        (Origin::Saved, _) if report.may("edit") => {
            ("edit", link(env, Some(EDIT_ROUTE), of(&report.id)))
        }
        (Origin::Saved, _) if report.page()["editWithheld"] == true => {
            return Some(object([
                ("key", Value::from("edit")),
                (
                    "label",
                    Value::from(message(env, "blocks.report.action.edit", &[])),
                ),
                ("place", Value::from("bar")),
                (
                    "disabled",
                    object([(
                        "reason",
                        Value::from(message(env, "blocks.report.editWithheld", &[])),
                    )]),
                ),
            ]));
        }
        (Origin::Draft, Some(base)) if report_draft::runs(report) => {
            let query = Map::from_iter([("draft".to_owned(), Value::from(report.id.as_str()))]);
            let (route, params) = match str_of(base, "id") {
                Some(id) => (EDIT_ROUTE, of(id)),
                None => (NEW_ROUTE, Map::new()),
            };
            (
                "editDraft",
                link_with_query(env, Some(route), params, query),
            )
        }
        _ => return None,
    };
    link.is_object().then(|| {
        object([
            ("key", Value::from("edit")),
            (
                "label",
                Value::from(message(env, &format!("blocks.report.action.{label}"), &[])),
            ),
            ("place", Value::from("bar")),
            ("link", link),
        ])
    })
}

/// The way to sending this report at set times (kn-dev spec p11/06 R27), with the values the page
/// shows: a screen of the web.
fn schedule_item(controller: &Controller, report: &ReportState, env: &Env<'_>) -> Option<Value> {
    let may = report
        .options
        .as_ref()
        .is_some_and(|options| options["delivery"]["schedules"] == true);
    if report.origin != Origin::Saved || env.read_only || !may || !env.offers("report-schedules") {
        return None;
    }
    let params = Map::from_iter([("id".to_owned(), Value::from(report.id.as_str()))]);
    let query = query_of(controller, &wanted(controller, env).unwrap_or_default());
    let link = link_with_query(env, Some(SCHEDULE_ROUTE), params, query);
    link.is_object().then(|| {
        object([
            ("key", Value::from("schedule")),
            (
                "label",
                Value::from(message(env, "blocks.report.action.schedule", &[])),
            ),
            ("place", Value::from("bar")),
            ("link", link),
        ])
    })
}

/// Whether the reader can ask about this saved report (kn-dev spec p11/03 R26, R43): one whose
/// definition they see.
fn asks(controller: &Controller, env: &Env<'_>) -> bool {
    !env.read_only
        && controller.report.as_ref().is_some_and(|report| {
            report.origin == Origin::Saved
                && report.offers("ask")
                && report.resource["attributes"]["definition"].is_object()
        })
}

fn copy(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    let Some(report) = controller.report.as_ref() else {
        return;
    };
    let title: String = message(
        env,
        "blocks.report.copyName",
        &[(
            "name",
            Value::from(report.text("displayName").unwrap_or_default()),
        )],
    )
    .chars()
    .take(NAME_MAX)
    .collect();
    let mut attributes = object([
        ("displayName", Value::from(title)),
        (
            "definition",
            report.resource["attributes"]["definition"].clone(),
        ),
    ]);
    if let Some(description) = report.text("description") {
        attributes["description"] = Value::from(description);
    }
    if !controller.block_busy(node, "copy") {
        let request = write("POST", REPORTS, "reports", None, attributes, empty_object());
        controller.block_http(io, node, "copy", request);
    }
}

// ---- the dialog of one question ----

/// A transfer (R14): what it would do, or itself.
pub(crate) fn transfer(controller: &Controller, to: &str, dry: bool) -> Request {
    write(
        "POST",
        TRANSFERS,
        "report-transfers",
        None,
        object([("to", Value::from(to)), ("dryRun", Value::Bool(dry))]),
        object([("report", linkage("reports", &report_id(controller)))]),
    )
}

/// Where a publish or a take-back sends the report.
pub(crate) fn destination(action: &str) -> &'static str {
    if action == "publish" {
        "workspace"
    } else {
        "self"
    }
}

/// What a dry run of a transfer says to the reader, one line each (R14, R15).
pub(crate) fn transfer_warnings(answer: &Value, env: &Env<'_>) -> Vec<Value> {
    let attributes = &answer["data"]["attributes"];
    let mut out = Vec::new();
    let shares = attributes["removedShares"].as_u64().unwrap_or(0);
    if shares > 0 {
        out.push(Value::from(message(
            env,
            "blocks.report.dialog.removedShares",
            &[("count", Value::from(shares))],
        )));
    }
    for warning in attributes["warnings"].as_array().into_iter().flatten() {
        out.push(Value::from(message(
            env,
            "blocks.report.dialog.namesRecord",
            &[("name", warning["label"].clone())],
        )));
    }
    out
}

/// A free key for a report whose own is taken where it goes: the server's suggestion.
pub(crate) fn suggestion(reply: &Reply) -> Option<String> {
    match reply {
        Reply::Answer {
            body: Some(body), ..
        } if code_of(reply) == Some("REPORT_NAME_TAKEN") => {
            str_of(&body["errors"][0]["meta"], "suggestion").map(str::to_owned)
        }
        _ => None,
    }
}

/// The `PATCH` of the report's own attributes.
pub(crate) fn patch(controller: &Controller, attributes: Value, relationships: Value) -> Request {
    let id = report_id(controller);
    write(
        "PATCH",
        &report_path(&id),
        "reports",
        Some(&id),
        attributes,
        relationships,
    )
}

fn open_dialog(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, kind: &str) {
    let Some(report) = controller.report.as_ref() else {
        return;
    };
    let mut dialog = object([
        ("kind", Value::from(kind)),
        ("status", Value::from("ready")),
        ("value", Value::from("")),
        ("warnings", Value::Array(Vec::new())),
    ]);
    let mut read = None;
    match kind {
        "rename" | "save" | "saveAsNew" => {
            dialog["value"] = Value::from(report.text("displayName").unwrap_or_default());
        }
        "move" => {
            dialog["value"] = report
                .resource
                .pointer("/relationships/folder/data/id")
                .cloned()
                .unwrap_or_else(|| Value::from(""));
            read = Some(get(
                "/api/report-folders",
                &[("sort", "displayName"), ("page[size]", "200")],
            ));
        }
        "publish" | "takeBack" => {
            read = Some(transfer(controller, destination(kind), true));
        }
        _ => {}
    }
    if read.is_some() {
        dialog["status"] = Value::from("loading");
    }
    controller.set_local(io, node, "dialog", dialog);
    if let Some(read) = read
        && !controller.block_http(io, node, "dialog-read", read)
    {
        dialog_failed(
            controller,
            io,
            env,
            node,
            "blocks.report.dialog.failed",
            "error",
        );
    }
}

fn dialog_of(controller: &Controller, node: &str) -> Option<Value> {
    controller
        .local(node, "dialog")
        .filter(|dialog| dialog.is_object())
        .cloned()
}

fn dialog_failed(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    status: &str,
) {
    if let Some(mut dialog) = dialog_of(controller, node) {
        dialog["status"] = Value::from(status);
        dialog["error"] = Value::from(message(env, key, &[]));
        controller.set_local(io, node, "dialog", dialog);
    }
}

fn close_dialog(controller: &mut Controller, io: &mut Io, node: &str) {
    for step in ["dialog-read", "dialog-submit"] {
        controller.block_cancel(io, node, step);
    }
    controller.set_local(io, node, "dialog", Value::Null);
}

fn dialog_event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    name: &str,
    payload: &Value,
) {
    let Some(mut dialog) = dialog_of(controller, node) else {
        return;
    };
    let kind = str_of(&dialog, "kind").unwrap_or_default().to_owned();
    match name {
        "close" => close_dialog(controller, io, node),
        "input" | "choose" => {
            let value = str_of(payload, "value").unwrap_or_default();
            dialog["value"] = Value::from(value.chars().take(NAME_MAX).collect::<String>());
            dialog["error"] = Value::Null;
            controller.set_local(io, node, "dialog", dialog);
        }
        "submit" if str_of(&dialog, "status") == Some("ready") => {
            let value = str_of(&dialog, "value")
                .unwrap_or_default()
                .trim()
                .to_owned();
            let request = match kind.as_str() {
                "rename" | "save" | "saveAsNew" if value.is_empty() => {
                    dialog_failed(
                        controller,
                        io,
                        env,
                        node,
                        "blocks.report.dialog.nameNeeded",
                        "ready",
                    );
                    return;
                }
                "save" | "saveAsNew" => write(
                    "POST",
                    REPORTS,
                    "reports",
                    None,
                    object([
                        ("displayName", Value::from(value)),
                        (
                            "definition",
                            controller
                                .report
                                .as_ref()
                                .and_then(|report| report.definition.clone())
                                .unwrap_or(Value::Null),
                        ),
                    ]),
                    empty_object(),
                ),
                "rename" => patch(
                    controller,
                    object([("displayName", Value::from(value))]),
                    empty_object(),
                ),
                "move" => patch(
                    controller,
                    empty_object(),
                    object([(
                        "folder",
                        if value.is_empty() {
                            object([("data", Value::Null)])
                        } else {
                            linkage("report-folders", &value)
                        },
                    )]),
                ),
                // Its key is taken there: the free one first, then the question again.
                "publish" | "takeBack" if dialog["name"].is_string() => patch(
                    controller,
                    object([("name", dialog["name"].clone())]),
                    empty_object(),
                ),
                "publish" | "takeBack" => transfer(controller, destination(&kind), false),
                _ => delete(&report_path(&report_id(controller))),
            };
            dialog["status"] = Value::from("saving");
            dialog["error"] = Value::Null;
            controller.set_local(io, node, "dialog", dialog);
            if !controller.block_http(io, node, "dialog-submit", request) {
                dialog_failed(
                    controller,
                    io,
                    env,
                    node,
                    "blocks.report.dialog.failed",
                    "ready",
                );
            }
        }
        _ => {}
    }
}

fn dialog_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    let Some(mut dialog) = dialog_of(controller, node) else {
        return;
    };
    let kind = str_of(&dialog, "kind").unwrap_or_default().to_owned();
    if let Some(name) = suggestion(reply) {
        dialog["status"] = Value::from("ready");
        dialog["warnings"] = Value::Array(vec![Value::from(message(
            env,
            "blocks.report.dialog.nameTaken",
            &[("name", Value::from(name.as_str()))],
        ))]);
        dialog["name"] = Value::from(name);
        controller.set_local(io, node, "dialog", dialog);
        return;
    }
    let Some(body) = reply.ok_body() else {
        let key = if code_of(reply) == Some("REPORT_IS_PACKAGED") {
            "blocks.report.dialog.packaged"
        } else {
            "blocks.report.dialog.failed"
        };
        let status = if step == "dialog-read" {
            "error"
        } else {
            "ready"
        };
        dialog_failed(controller, io, env, node, key, status);
        return;
    };
    if step == "dialog-read" {
        dialog["status"] = Value::from("ready");
        if kind == "move" {
            dialog["options"] = Value::Array(
                body["data"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|folder| {
                        object([
                            ("value", folder["id"].clone()),
                            ("label", folder["attributes"]["displayName"].clone()),
                        ])
                    })
                    .collect(),
            );
        } else {
            dialog["warnings"] = Value::Array(transfer_warnings(body, env));
        }
        controller.set_local(io, node, "dialog", dialog);
        return;
    }
    if dialog["name"].is_string() {
        // The key is free now: what the transfer would do, asked again.
        open_dialog(controller, io, env, node, &kind);
        return;
    }
    close_dialog(controller, io, node);
    if let ("save" | "saveAsNew", Some(id)) = (kind.as_str(), str_of(&body["data"], "id")) {
        let params = Map::from_iter([("id".to_owned(), Value::from(id))]);
        io.navigate(env.manifest, REPORT_ROUTE, params, false);
    } else if kind == "delete" {
        if !io.navigate(env.manifest, LIBRARY_ROUTE, Map::new(), true) {
            run_failed(controller, io, env, "blocks.report.notice.gone");
        }
    } else {
        reread(controller, io);
    }
}

// ---- the model ----

/// A parameter's value in words (R38's chips).
fn words(controller: &Controller, param: &Param, env: &Env<'_>) -> String {
    let none = || message(env, "blocks.report.any", &[]);
    let Ok(value) = param.value(controller) else {
        return none();
    };
    let day = |text: &Value, back: i64| {
        let shown = text
            .as_str()
            .and_then(|text| text.parse::<jiff::civil::Date>().ok())
            .and_then(|day| day.checked_sub(jiff::Span::new().days(back)).ok())
            .map_or(Value::Null, |day| Value::from(day.to_string()));
        let format = object([("kind", Value::from("date"))]);
        format_value(&shown, Some(&format), env.time_zone, env.locale)
    };
    let one = |value: &Value| match (param.kind, value) {
        (Kind::Choice, Value::String(text)) => param
            .options
            .iter()
            .find(|(option, _)| option == text)
            .map_or_else(|| text.clone(), |(_, label)| label.clone()),
        (Kind::Boolean, Value::Bool(flag)) => message(
            env,
            if *flag {
                "blocks.report.yes"
            } else {
                "blocks.report.no"
            },
            &[],
        ),
        (Kind::Number, value) => format_value(value, None, env.time_zone, env.locale),
        (Kind::Date, value) => day(value, 0),
        (_, Value::String(text)) => text.clone(),
        _ => none(),
    };
    match &value {
        Value::Null => none(),
        Value::Object(range) => match range.get("preset").and_then(Value::as_str) {
            Some(key) => preset(key)
                .and_then(|preset| str_of(preset, "label"))
                .and_then(|label| env.message(label, &Map::new()))
                .unwrap_or_else(|| key.to_owned()),
            None => message(
                env,
                "blocks.report.range",
                &[
                    ("from", Value::from(day(&value["from"], 0))),
                    // `to` is the first day after the range.
                    ("to", Value::from(day(&value["to"], 1))),
                ],
            ),
        },
        Value::Array(items)
            if param.kind == Kind::Reference || (items.len() > 3 && !env.paper()) =>
        {
            message(
                env,
                "blocks.report.chosen",
                &[("count", Value::from(items.len()))],
            )
        }
        Value::Array(items) => items.iter().map(one).collect::<Vec<_>>().join(", "),
        _ if param.kind == Kind::Reference => controller
            .block_props(&param.node)
            .map(|props| record_input::model(controller, &param.node, props, env))
            .and_then(|model| str_of(&model, "selectedLabel").map(str::to_owned))
            .unwrap_or_else(none),
        one_value => one(one_value),
    }
}

fn dialog_model(controller: &Controller, node: &str, report: &ReportState, env: &Env<'_>) -> Value {
    let Some(dialog) = dialog_of(controller, node) else {
        return Value::Null;
    };
    let kind = str_of(&dialog, "kind").unwrap_or_default();
    let name = || Value::from(report.text("displayName").unwrap_or_default());
    let say = |part: &str| {
        message(
            env,
            &format!("blocks.report.dialog.{kind}.{part}"),
            &[("name", name())],
        )
    };
    let text = if matches!(
        kind,
        "publish" | "takeBack" | "delete" | "save" | "saveAsNew"
    ) {
        vec![Value::from(say("text"))]
    } else {
        Vec::new()
    };
    let input = if matches!(kind, "rename" | "save" | "saveAsNew") {
        object([
            ("label", Value::from(say("label"))),
            ("value", dialog["value"].clone()),
            ("maxLength", Value::from(NAME_MAX)),
        ])
    } else {
        Value::Null
    };
    let choices = if kind == "move" {
        let mut options = vec![object([
            ("value", Value::from("")),
            (
                "label",
                Value::from(message(env, "blocks.report.dialog.noFolder", &[])),
            ),
        ])];
        options.extend(dialog["options"].as_array().cloned().unwrap_or_default());
        object([
            ("label", Value::from(say("label"))),
            ("value", dialog["value"].clone()),
            ("options", Value::Array(options)),
        ])
    } else {
        Value::Null
    };
    object([
        ("kind", Value::from(kind)),
        ("title", Value::from(say("title"))),
        ("text", Value::Array(text)),
        ("input", input),
        ("choices", choices),
        ("warnings", dialog["warnings"].clone()),
        ("status", dialog["status"].clone()),
        ("error", dialog.get("error").cloned().unwrap_or(Value::Null)),
        (
            "submit",
            object([
                ("label", Value::from(say("submit"))),
                ("danger", Value::Bool(kind == "delete")),
            ]),
        ),
        (
            "cancel",
            Value::from(message(env, "blocks.report.dialog.cancel", &[])),
        ),
    ])
}

/// Who can open the report, in words (R33, R35).
fn audience(report: &ReportState, env: &Env<'_>) -> String {
    match report.origin {
        Origin::Saved => {}
        Origin::Draft => return message(env, "blocks.report.audience.draft", &[]),
        // The host knows; the page was not told.
        Origin::Given => return String::new(),
    }
    let key = match report.text("visibility") {
        Some("workspace") => "blocks.report.audience.everyone",
        Some("shared") => "blocks.report.audience.people",
        _ => "blocks.report.audience.private",
    };
    match (
        report.may("share"),
        report.text("ownerName"),
        report.text("visibility"),
    ) {
        // Someone else's report says whose it is.
        (false, Some(owner), Some("private" | "shared")) => message(
            env,
            "blocks.report.audience.owned",
            &[("name", Value::from(owner))],
        ),
        _ => message(env, key, &[]),
    }
}

fn built(report: &ReportState, env: &Env<'_>) -> Value {
    let Some(at) = report.received else {
        return Value::Null;
    };
    let old = env
        .now
        .parse::<jiff::Timestamp>()
        .is_ok_and(|now| now.as_millisecond() - at.as_millisecond() >= JUST_NOW_MS as i64);
    if !old {
        return Value::from(message(env, "blocks.report.built.now", &[]));
    }
    let format = object([("kind", Value::from("datetime"))]);
    let time = format_value(
        &Value::from(at.to_string()),
        Some(&format),
        env.time_zone,
        env.locale,
    );
    Value::from(message(
        env,
        "blocks.report.built.at",
        &[("time", Value::from(time))],
    ))
}

pub(crate) fn model(controller: &Controller, node: &str, env: &Env<'_>) -> Value {
    let Some(report) = controller.report.as_ref() else {
        return Value::Null;
    };
    let mut actions: Vec<Value> = [
        ("save", "bar"),
        ("saveChanges", "bar"),
        ("saveAsNew", "bar"),
        ("refresh", "bar"),
        ("share", "bar"),
        ("copy", "bar"),
        ("email", "menu"),
        ("rename", "menu"),
        ("move", "menu"),
        ("publish", "menu"),
        ("takeBack", "menu"),
        ("delete", "menu"),
    ]
    .into_iter()
    .filter(|(key, _)| allowed(report, key, env))
    .map(|(key, place)| {
        object([
            ("key", Value::from(key)),
            (
                "label",
                Value::from(message(env, &format!("blocks.report.action.{key}"), &[])),
            ),
            ("place", Value::from(place)),
        ])
    })
    .collect();
    if let Some(edit) = edit_item(controller, report, env) {
        // After what keeps a draft, before what reads a saved report again.
        let at = actions
            .iter()
            .take_while(|action| {
                matches!(
                    str_of(action, "key"),
                    Some("save" | "saveChanges" | "saveAsNew")
                )
            })
            .count();
        actions.insert(at, edit);
    }
    if let Some(schedule) = schedule_item(controller, report, env) {
        let at = actions
            .iter()
            .position(|action| str_of(action, "place") == Some("menu"))
            .unwrap_or(actions.len());
        actions.insert(at, schedule);
    }
    if report.origin == Origin::Saved
        && report.embed.is_none()
        && home_reports::adds(controller, env)
    {
        let at = actions
            .iter()
            .position(|action| str_of(action, "place") == Some("menu"))
            .unwrap_or(actions.len());
        actions.insert(
            at,
            object([
                ("key", Value::from("addToHome")),
                (
                    "label",
                    Value::from(message(env, "blocks.report.action.addToHome", &[])),
                ),
                ("place", Value::from("menu")),
            ]),
        );
    }
    if report.origin == Origin::Saved && !env.read_only && report_sent::stops(controller, node) {
        actions.push(object([
            ("key", Value::from("stopGetting")),
            (
                "label",
                Value::from(message(env, "blocks.report.action.stopGetting", &[])),
            ),
            ("place", Value::from("menu")),
        ]));
    }
    let items: Vec<Value> = report
        .params
        .iter()
        // One with no input is the page's choice, not the reader's (kn-dev spec p11/07 R1).
        .filter(|param| controller.node(&param.node).is_some())
        .map(|param| {
            let clear = !param.required && param.value(controller) != Ok(Value::Null);
            object([
                ("key", Value::from(param.key.as_str())),
                ("node", Value::from(param.node.as_str())),
                ("label", Value::from(param.label.as_str())),
                ("text", Value::from(words(controller, param, env))),
                (
                    "clearLabel",
                    if clear {
                        Value::from(message(
                            env,
                            "blocks.report.clear",
                            &[("name", Value::from(param.label.as_str()))],
                        ))
                    } else {
                        Value::Null
                    },
                ),
            ])
        })
        .collect();
    let busy = ["first", "pause", "run", "retry"]
        .iter()
        .any(|step| controller.block_busy(node, step))
        || report
            .embed
            .as_ref()
            .is_some_and(|embed| embed.turn.is_some());
    let own = |name: &str| report.text(name).map_or(Value::Null, Value::from);
    let mut model = object([
        (
            "title",
            report
                .text("displayName")
                .or_else(|| str_of(report.page(), "title"))
                .map_or_else(|| Value::from(""), Value::from),
        ),
        ("description", own("description")),
        (
            "audience",
            Value::from(match report_sent::text(controller, node, env) {
                Some(sent) => format!("{} · {sent}", audience(report, env)),
                None => audience(report, env),
            }),
        ),
        ("built", built(report, env)),
        ("busy", Value::Bool(busy)),
        ("compact", Value::Bool(controller.compact)),
        (
            "menuLabel",
            Value::from(message(env, "blocks.report.more", &[])),
        ),
        ("actions", Value::Array(actions)),
        ("notices", Value::Array(notices(controller, node))),
        (
            "parameters",
            object([
                (
                    "label",
                    Value::from(message(env, "blocks.report.parameters", &[])),
                ),
                (
                    "open",
                    Value::Bool(
                        controller.compact
                            && controller.local(node, "sheet") == Some(&Value::Bool(true)),
                    ),
                ),
                (
                    "closeLabel",
                    Value::from(message(env, "blocks.report.done", &[])),
                ),
                ("items", Value::Array(items)),
            ]),
        ),
        ("dialog", dialog_model(controller, node, report, env)),
        ("share", report_share::model(controller, node, report, env)),
        ("drill", report_drill::model(controller, node, env)),
        ("summary", report_summary::model(controller, node, env)),
        (
            "ask",
            if report.origin == Origin::Draft {
                report_draft::input(controller, node, report, env)
            } else if asks(controller, env) {
                let sent = if report.page()["summary"] == true && report.offers("summaries") {
                    Sent::Totals
                } else {
                    Sent::Report
                };
                report_ask::input(controller, node, "reportLabel", "reportSubmit", sent, env)
            } else {
                Value::Null
            },
        ),
        ("draft", report_draft::model(controller, node, report, env)),
    ]);
    if report.embed.is_some() {
        model["embed"] = report_block::embed_model(controller, node, report, env);
    } else if let Some(download) = report_files::model(report, env) {
        model["download"] = download;
    }
    model
}

#[cfg(test)]
#[path = "report_page_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[path = "report_ai_tests.rs"]
mod ai_tests;
