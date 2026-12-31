//! What moved one figure of a report (kn-dev spec p11/03 R38, R43), in the records drawer: for each
//! field the groups with the largest change, the first field shown and a choice among the others.
//! Kept in the page node's `drill` as `changed`: `{request, status, answer, by}`, with the figure
//! the drawer asked its records for.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::display::message;
use crate::exact::{Decimal, Rounding};
use crate::format::format_value;
use crate::io::{Io, Reply};
use crate::json::{object, str_of};
use crate::models::report_page::write;
use crate::report::{datum_text, key_label, number_of};

const PATH: &str = "/api/report-drivers";
/// The comparison of a figure whose dataset has none.
const COMPARE: &str = "previous";

/// Keeps what the drawer's figure is asked for with it.
pub(crate) fn keep(drill: &mut Value, attributes: &Value, compared: bool) {
    let mut request = attributes.clone();
    if !compared {
        request["compare"] = Value::from(COMPARE);
    }
    drill["changed"] = object([("request", request), ("status", Value::from("idle"))]);
}

fn drill_of(controller: &Controller, node: &str) -> Option<Value> {
    controller
        .local(node, "drill")
        .filter(|drill| drill["changed"].is_object())
        .cloned()
}

fn settle(controller: &mut Controller, io: &mut Io, node: &str, status: &str, answer: Value) {
    if let Some(mut drill) = drill_of(controller, node) {
        drill["changed"]["status"] = Value::from(status);
        drill["changed"]["answer"] = answer;
        controller.set_local(io, node, "drill", drill);
    }
}

/// `explain`: asks what moved the figure.
pub(crate) fn ask(controller: &mut Controller, io: &mut Io, node: &str) {
    let Some(drill) = drill_of(controller, node) else {
        return;
    };
    let Some(report) = controller.report.as_ref() else {
        return;
    };
    let (_, relationships) = report.named();
    let request = write(
        "POST",
        PATH,
        "report-drivers",
        None,
        drill["changed"]["request"].clone(),
        relationships,
    );
    settle(controller, io, node, "loading", Value::Null);
    if !controller.block_http(io, node, "explain", request) {
        settle(controller, io, node, "error", Value::Null);
    }
}

/// `explainBy {value}`: another field of the answer.
pub(crate) fn choose(controller: &mut Controller, io: &mut Io, node: &str, field: &str) {
    if let Some(mut drill) = drill_of(controller, node) {
        drill["changed"]["by"] = Value::from(field);
        controller.set_local(io, node, "drill", drill);
    }
}

pub(crate) fn answered(controller: &mut Controller, io: &mut Io, node: &str, reply: &Reply) {
    let answer = reply
        .ok_body()
        .map(|body| body["data"]["attributes"].clone())
        .filter(|answer| answer["dimensions"].is_array());
    match answer {
        Some(answer) => settle(controller, io, node, "ready", answer),
        None => settle(controller, io, node, "error", Value::Null),
    }
}

fn list_of<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    value[name].as_array().map_or(&[], Vec::as_slice)
}

/// A ratio in words; a rise has its sign.
fn percent(ratio: &Value, signed: bool, env: &Env<'_>) -> Value {
    let Some(number) = Decimal::from_json(ratio) else {
        return Value::Null;
    };
    let format = serde_json::json!({"kind": "percent", "digits": 1});
    let text = format_value(ratio, Some(&format), env.time_zone, env.locale);
    let sign = if signed && !number.is_negative() && !number.is_zero() {
        "+"
    } else {
        ""
    };
    Value::from(format!("{sign}{text}"))
}

/// A change's figures: `{value, previous, delta, ratio, trend, tone}` in words.
fn moved(change: &Value, column: &Value, good: Option<&str>, env: &Env<'_>) -> Map<String, Value> {
    let delta = Decimal::from_json(&number_of(&change["delta"])).unwrap_or_else(Decimal::zero);
    let trend = if delta.is_zero() {
        "flat"
    } else if delta.is_negative() {
        "down"
    } else {
        "up"
    };
    let tone = match good {
        Some(good @ ("up" | "down")) if trend != "flat" => {
            if trend == good {
                "positive"
            } else {
                "negative"
            }
        }
        _ => "neutral",
    };
    let sign = if trend == "up" { "+" } else { "" };
    Map::from_iter([
        (
            "value".to_owned(),
            Value::from(datum_text(column, &change["value"], env)),
        ),
        (
            "previous".to_owned(),
            Value::from(datum_text(column, &change["previous"], env)),
        ),
        (
            "delta".to_owned(),
            Value::from(format!(
                "{sign}{}",
                datum_text(column, &change["delta"], env)
            )),
        ),
        (
            "ratio".to_owned(),
            percent(&change["deltaRatio"], true, env),
        ),
        ("trend".to_owned(), Value::from(trend)),
        ("tone".to_owned(), Value::from(tone)),
    ])
}

fn size(change: &Value) -> Decimal {
    Decimal::from_json(&number_of(&change["delta"]))
        .unwrap_or_else(Decimal::zero)
        .abs()
}

fn larger(one: Decimal, other: Decimal) -> Decimal {
    if one.subtract(&other).is_negative() {
        other
    } else {
        one
    }
}

/// The groups of one field, each bar as a part of the longest.
fn rows(dimension: &Value, answer: &Value, env: &Env<'_>) -> Vec<Value> {
    let column = &answer["value"];
    let values = list_of(dimension, "values");
    let longest = values.iter().map(size).fold(Decimal::zero(), larger);
    values
        .iter()
        .enumerate()
        .map(|(index, one)| {
            let mut row = moved(one, column, str_of(answer, "goodDirection"), env);
            let bar = size(one)
                .multiply(&Decimal::from_int(100))
                .divide(&longest, 0, Rounding::HalfEven)
                .and_then(|part| part.text().parse::<u64>().ok())
                .unwrap_or(0);
            row.insert("key".to_owned(), Value::from(index.to_string()));
            row.insert(
                "label".to_owned(),
                Value::from(key_label(&dimension["column"], &one["key"], env)),
            );
            row.insert("bar".to_owned(), Value::from(bar));
            row.insert("share".to_owned(), percent(&one["share"], false, env));
            Value::Object(row)
        })
        .collect()
}

pub(crate) fn model(drill: &Value, env: &Env<'_>) -> Value {
    let kept = &drill["changed"];
    if !kept.is_object() || env.read_only {
        return Value::Null;
    }
    let say = |key: &str| Value::from(message(env, &format!("blocks.report.changed.{key}"), &[]));
    let status = str_of(kept, "status").unwrap_or("idle");
    let answer = &kept["answer"];
    let dimensions = list_of(answer, "dimensions");
    let by = str_of(kept, "by");
    let chosen = dimensions
        .iter()
        .find(|one| str_of(one, "field") == by)
        .or_else(|| {
            dimensions.iter().find(|one| {
                str_of(one, "status") == Some("ok") && !list_of(one, "values").is_empty()
            })
        })
        .or_else(|| dimensions.first());
    let label = |one: &Value| {
        str_of(&one["column"], "label")
            .or_else(|| str_of(one, "field"))
            .unwrap_or_default()
            .to_owned()
    };
    let found = chosen.map_or_else(Vec::new, |one| rows(one, answer, env));
    let shared = found.iter().any(|row| row["share"].is_string());
    let note = match (status, chosen) {
        ("error", _) => say("failed"),
        // The figure may have moved: only its parts cannot be shown.
        ("ready", None) => say("unsplit"),
        ("ready", Some(one)) => match str_of(one, "status") {
            Some("tooLarge") => say("tooLarge"),
            Some("timedOut") => say("timedOut"),
            _ if found.is_empty() => say("empty"),
            _ if one["more"] == true => say("more"),
            _ => Value::Null,
        },
        _ => Value::Null,
    };
    let ready = status == "ready";
    object([
        ("title", say("title")),
        ("status", Value::from(status)),
        ("busy", say("busy")),
        (
            "total",
            if ready {
                Value::Object(moved(
                    &answer["total"],
                    &answer["value"],
                    str_of(answer, "goodDirection"),
                    env,
                ))
            } else {
                Value::Null
            },
        ),
        (
            "choice",
            if ready && dimensions.len() > 1 {
                object([
                    ("label", say("by")),
                    (
                        "value",
                        chosen.map_or(Value::Null, |one| one["field"].clone()),
                    ),
                    (
                        "options",
                        Value::Array(
                            dimensions
                                .iter()
                                .map(|one| {
                                    object([
                                        ("value", one["field"].clone()),
                                        ("label", Value::from(label(one))),
                                    ])
                                })
                                .collect(),
                        ),
                    ),
                ])
            } else {
                Value::Null
            },
        ),
        (
            "headings",
            object([
                ("group", Value::from(chosen.map(label).unwrap_or_default())),
                ("value", say("now")),
                ("previous", say("before")),
                ("delta", say("change")),
                ("share", if shared { say("share") } else { Value::Null }),
            ]),
        ),
        ("rows", Value::Array(found)),
        ("note", note),
    ])
}
