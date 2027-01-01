//! What schedules send the reader of this report (kn-dev spec p11/06 R19, R30): "Sent to you on
//! Mondays" beside who can open it, and "Stop getting this report" in the menu. Kept on the page
//! node as `sent`, the rows of `report-subscriptions`.

use serde_json::{Value, json};

use crate::controller::{Controller, Env, encode_component};
use crate::display::message;
use crate::io::{Io, Reply};
use crate::json::{empty_object, object, str_of};
use crate::models::report_page::{dismiss, failed, get, notice, write};

const SUBSCRIPTIONS: &str = "/api/report-subscriptions";
const STOP: &str = "sent-stop:";

pub(crate) fn start(controller: &mut Controller, io: &mut Io, node: &str, report: &str) {
    let request = get(SUBSCRIPTIONS, &[("filter[report]", report)]);
    controller.block_http(io, node, "sent", request);
}

fn kept(controller: &Controller, node: &str) -> Vec<Value> {
    controller
        .local(node, "sent")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The rows that still reach the reader.
fn reaching(rows: &[Value]) -> impl Iterator<Item = &Value> {
    rows.iter()
        .filter(|row| row["attributes"]["stopped"] != true)
}

/// Those somebody else sends; their own schedule a person pauses.
fn others(rows: &[Value]) -> impl Iterator<Item = &Value> {
    reaching(rows).filter(|row| row["attributes"]["mine"] != true)
}

/// Whether there is something to stop.
pub(crate) fn stops(controller: &Controller, node: &str) -> bool {
    others(&kept(controller, node)).next().is_some()
}

/// How often `cron` comes round, as the end of a message's key: a day it names, or `several` for
/// what has no short name.
fn rhythm(cron: &str) -> &'static str {
    const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
    let cron = cron.trim().to_ascii_lowercase();
    match cron.as_str() {
        "@hourly" => return "hour",
        "@daily" => return "day",
        "@weekly" => return "sun",
        "@monthly" => return "month",
        _ => {}
    }
    let fields: Vec<&str> = cron.split_whitespace().collect();
    let once = |field: &str| field.parse::<u8>().is_ok();
    let [minute, hour, day, month, weekday] = fields.as_slice() else {
        return "several";
    };
    if !once(minute) {
        return "several";
    }
    match (*hour, *day, *month, *weekday) {
        ("*", "*", "*", "*") => "hour",
        (hour, "*", "*", "*") if once(hour) => "day",
        (hour, "*", "*", "1-5" | "mon-fri") if once(hour) => "weekday",
        (hour, "*", "*", day) if once(hour) => {
            let at = DAYS.iter().position(|name| *name == day);
            let at = at.or_else(|| {
                day.parse()
                    .ok()
                    .filter(|day| *day <= 7)
                    .map(|day: usize| day % 7)
            });
            at.and_then(|at| DAYS.get(at)).copied().unwrap_or("several")
        }
        (hour, day, "*", "*") if once(hour) && (once(day) || day == "l") => "month",
        (hour, day, "1,4,7,10" | "*/3" | "1-12/3", "*")
            if once(hour) && (once(day) || day == "l") =>
        {
            "quarter"
        }
        _ => "several",
    }
}

/// "Sent to you on Mondays".
pub(crate) fn text(controller: &Controller, node: &str, env: &Env<'_>) -> Option<String> {
    let rows = kept(controller, node);
    let mut keys: Vec<&str> = reaching(&rows)
        .map(|row| {
            let attributes = &row["attributes"];
            if attributes["conditional"] == true {
                "condition"
            } else if attributes["flow"].is_string() {
                "flow"
            } else {
                str_of(attributes, "cron").map_or("several", rhythm)
            }
        })
        .collect();
    keys.sort_unstable();
    keys.dedup();
    let key = match keys.as_slice() {
        [] => return None,
        [one] => *one,
        _ => "several",
    };
    Some(message(env, &format!("blocks.report.sent.{key}"), &[]))
}

/// Stops every schedule of somebody else that sends the reader this report.
pub(crate) fn stop(controller: &mut Controller, io: &mut Io, node: &str) {
    let rows = kept(controller, node);
    for id in others(&rows).filter_map(|row| str_of(row, "id")) {
        let path = format!("{SUBSCRIPTIONS}/{}", encode_component(id));
        let stopped = object([("stopped", Value::Bool(true))]);
        let request = write(
            "PATCH",
            &path,
            "report-subscriptions",
            Some(id),
            stopped,
            empty_object(),
        );
        controller.block_http(io, node, &format!("{STOP}{id}"), request);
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
    let Some(id) = step.strip_prefix(STOP) else {
        // A failed read says nothing: the report is there all the same.
        let rows = reply
            .ok_body()
            .map_or_else(|| json!([]), |body| body["data"].clone());
        controller.set_local(io, node, "sent", rows);
        return;
    };
    if reply.ok_body().is_none() {
        failed(controller, io, env, "blocks.report.sent.stopFailed");
        return;
    }
    let mut rows = kept(controller, node);
    for row in rows.iter_mut().filter(|row| str_of(row, "id") == Some(id)) {
        row["attributes"]["stopped"] = Value::Bool(true);
    }
    let is_last = others(&rows).next().is_none();
    controller.set_local(io, node, "sent", Value::Array(rows));
    if is_last {
        let said = (
            "success",
            message(env, "blocks.report.sent.stopped", &[]),
            None,
        );
        notice(controller, io, "action", Some(said), dismiss(env));
    }
}

#[cfg(test)]
mod tests {
    use super::rhythm;

    #[test]
    fn a_rhythm_has_a_short_name_or_none() {
        for (cron, name) in [
            ("0 * * * *", "hour"),
            ("@daily", "day"),
            ("0 8 * * *", "day"),
            ("0 8 * * 1-5", "weekday"),
            ("30 8 * * 1", "mon"),
            ("30 8 * * SUN", "sun"),
            ("30 8 * * 7", "sun"),
            ("0 8 1 * *", "month"),
            ("0 8 L * *", "month"),
            ("0 8 1 1,4,7,10 *", "quarter"),
            ("*/15 * * * *", "several"),
            ("0 8 * * 1,3", "several"),
            ("0 8 1 * 1", "several"),
            ("nonsense", "several"),
        ] {
            assert_eq!(rhythm(cron), name, "{cron}");
        }
    }
}
