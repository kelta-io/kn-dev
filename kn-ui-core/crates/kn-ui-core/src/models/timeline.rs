//! `kn.timeline` (kn-dev spec p2/44 R32–R36). In `source` mode each row of a source is an entry,
//! read by paths; the entries sort by time (ties by key), group by the local day in the view's
//! zone, and "Show more" shows `step` more locally, never reading. In `activity` mode the
//! renderer draws the record in context's activity as the record page does (p2/30), so the core
//! only names the mode. `timeline_entries` is pure, on kn-protocol
//! `ui/conformance/timeline/entries.json`.

use jiff::Timestamp;
use jiff::civil::Date;
use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::display::message;
use crate::format::{Locale, format_value};
use crate::io::Io;
use crate::json::{object, path_value};
use crate::models::chart::SourceData;

const DEFAULT_LIMIT: u64 = 5;
const MAX_LIMIT: u64 = 200;

/// One row as the timeline reads it.
#[derive(Debug, Clone)]
pub(crate) struct Row {
    pub(crate) key: String,
    pub(crate) time: Value,
    pub(crate) fields: Map<String, Value>,
}

/// A row's instant and local day; `None` when its time is missing or unparsable.
fn when(time: &Value, zone: &jiff::tz::TimeZone) -> Option<(Timestamp, Date, bool)> {
    let text = time.as_str()?;
    if let Ok(instant) = text.parse::<Timestamp>() {
        return Some((instant, instant.to_zoned(zone.clone()).date(), false));
    }
    let date = text.parse::<Date>().ok()?;
    let instant = date.to_zoned(zone.clone()).ok()?.timestamp();
    Some((instant, date, true))
}

/// R33: the shown entries grouped by local day, newest first unless `ascending`, and what is
/// left (`more.remaining`, `more.invalid`). `day` is an ISO date; `label` names today and
/// yesterday as `"today"` and `"yesterday"` (the caller words them), else null.
pub(crate) fn timeline_entries(
    rows: &[Row],
    ascending: bool,
    shown: usize,
    now: &str,
    time_zone: &str,
) -> Value {
    let Some(zone) = crate::daterange::time_zone(time_zone) else {
        return object([
            ("groups", Value::Array(Vec::new())),
            (
                "more",
                object([
                    ("remaining", Value::from(0)),
                    ("invalid", Value::from(rows.len())),
                ]),
            ),
        ]);
    };
    let today = now
        .parse::<Timestamp>()
        .ok()
        .map(|now| now.to_zoned(zone.clone()).date());
    let mut invalid = 0usize;
    let mut valid: Vec<(Timestamp, Date, bool, &Row)> = rows
        .iter()
        .filter_map(|row| match when(&row.time, &zone) {
            Some((instant, date, all_day)) => Some((instant, date, all_day, row)),
            None => {
                invalid += 1;
                None
            }
        })
        .collect();
    valid.sort_by(|a, b| {
        let by_time = if ascending {
            a.0.cmp(&b.0)
        } else {
            b.0.cmp(&a.0)
        };
        by_time.then_with(|| a.3.key.cmp(&b.3.key))
    });
    let remaining = valid.len().saturating_sub(shown);
    let mut groups: Vec<Value> = Vec::new();
    for (instant, date, all_day, row) in valid.into_iter().take(shown) {
        let day = date.to_string();
        if groups
            .last()
            .is_none_or(|group| group["day"] != day.as_str())
        {
            let label = match today {
                Some(today) if today == date => Value::from("today"),
                Some(today) if today.yesterday().ok() == Some(date) => Value::from("yesterday"),
                _ => Value::Null,
            };
            groups.push(object([
                ("day", Value::from(day)),
                ("label", label),
                ("entries", Value::Array(Vec::new())),
            ]));
        }
        let mut entry = object([
            ("key", Value::from(row.key.clone())),
            (
                "time",
                Value::from(if all_day {
                    date.to_string()
                } else {
                    instant.to_string()
                }),
            ),
            ("allDay", Value::Bool(all_day)),
        ]);
        for (name, value) in &row.fields {
            entry[name] = value.clone();
        }
        if let Some(entries) = groups
            .last_mut()
            .and_then(|group| group["entries"].as_array_mut())
        {
            entries.push(entry);
        }
    }
    object([
        ("groups", Value::Array(groups)),
        (
            "more",
            object([
                ("remaining", Value::from(remaining)),
                ("invalid", Value::from(invalid)),
            ]),
        ),
    ])
}

fn path_of<'a>(props: &'a Map<String, Value>, name: &str) -> Option<&'a [Value]> {
    props.get(name).and_then(Value::as_array).map(Vec::as_slice)
}

fn text_at(row: &Value, path: Option<&[Value]>) -> Value {
    match path.and_then(|path| path_value(row, path)) {
        None | Some(Value::Null) => Value::Null,
        Some(Value::String(text)) => Value::from(text.clone()),
        Some(other) => Value::from(crate::fields::as_text(Some(other))),
    }
}

/// The source's rows as timeline rows.
fn rows_of(result: &Value, props: &Map<String, Value>) -> Vec<Row> {
    let rows = path_of(props, "rows")
        .and_then(|path| path_value(result, path))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let key_path: Vec<Value> =
        path_of(props, "key").map_or_else(|| vec![Value::from("id")], <[Value]>::to_vec);
    rows.iter()
        .enumerate()
        .map(|(index, row)| {
            let key = match path_value(row, &key_path) {
                Some(Value::String(text)) => text.clone(),
                Some(Value::Null) | None => index.to_string(),
                Some(other) => crate::fields::as_text(Some(other)),
            };
            let mut fields = Map::new();
            for name in ["title", "detail", "actor", "icon"] {
                fields.insert(name.to_owned(), text_at(row, path_of(props, name)));
            }
            let tone = match text_at(row, path_of(props, "tone")).as_str() {
                Some(tone @ ("info" | "success" | "warning" | "danger")) => Value::from(tone),
                _ => Value::from("neutral"),
            };
            fields.insert("tone".to_owned(), tone);
            Row {
                key,
                time: path_of(props, "time")
                    .and_then(|path| path_value(row, path))
                    .cloned()
                    .unwrap_or(Value::Null),
                fields,
            }
        })
        .collect()
}

fn limit_of(props: &Map<String, Value>, name: &str) -> u64 {
    props
        .get(name)
        .and_then(Value::as_u64)
        .filter(|limit| (1..=MAX_LIMIT).contains(limit))
        .unwrap_or(DEFAULT_LIMIT)
}

/// "3 h ago": the words of an entry's distance from now.
fn relative(env: &Env<'_>, time: &str) -> String {
    let (Ok(now), Some(instant)) = (env.now.parse::<Timestamp>(), time.parse::<Timestamp>().ok())
    else {
        return String::new();
    };
    let seconds = now.as_second() - instant.as_second();
    let (key, count) = match seconds {
        ..60 => ("blocks.timeline.justNow", 0),
        60..3_600 => ("blocks.timeline.minutesAgo", seconds / 60),
        3_600..86_400 => ("blocks.timeline.hoursAgo", seconds / 3_600),
        _ => ("blocks.timeline.daysAgo", seconds / 86_400),
    };
    message(env, key, &[("count", Value::from(count))])
}

fn worded(model: &mut Value, env: &Env<'_>, locale: &dyn Locale) {
    let date = object([("kind", Value::from("date"))]);
    let datetime = object([("kind", Value::from("datetime"))]);
    for group in model["groups"].as_array_mut().into_iter().flatten() {
        let day = group["day"].clone();
        group["label"] = Value::from(match group["label"].as_str() {
            Some("today") => message(env, "blocks.timeline.today", &[]),
            Some("yesterday") => message(env, "blocks.timeline.yesterday", &[]),
            _ => format_value(&day, Some(&date), env.time_zone, locale),
        });
        for entry in group["entries"].as_array_mut().into_iter().flatten() {
            let time = entry["time"].clone();
            let all_day = entry["allDay"] == Value::Bool(true);
            entry["timeText"] = Value::from(format_value(
                &time,
                Some(if all_day { &date } else { &datetime }),
                env.time_zone,
                locale,
            ));
            entry["relative"] = if all_day {
                Value::Null
            } else {
                Value::from(relative(env, time.as_str().unwrap_or_default()))
            };
            let tone = entry["tone"].as_str().unwrap_or("neutral").to_owned();
            entry["toneLabel"] =
                Value::from(message(env, &format!("blocks.alert.tone.{tone}"), &[]));
        }
    }
}

pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let label = Value::from(message(env, "blocks.timeline.label", &[]));
    if props.get("activity") == Some(&Value::Bool(true)) {
        return object([("mode", Value::from("activity")), ("label", label)]);
    }
    let result = match crate::project::source_data(controller, props.get("source")) {
        SourceData::Pending => {
            return object([
                ("mode", Value::from("source")),
                ("data", Value::from("pending")),
            ]);
        }
        SourceData::Error => {
            return object([
                ("mode", Value::from("source")),
                ("data", Value::from("error")),
            ]);
        }
        SourceData::Ready(result) => result,
    };
    let rows = rows_of(result, props);
    let shown = controller
        .local(node, "shown")
        .and_then(Value::as_u64)
        .unwrap_or_else(|| limit_of(props, "limit"));
    let ascending = props.get("order").and_then(Value::as_str) == Some("asc");
    let mut model = timeline_entries(
        &rows,
        ascending,
        usize::try_from(shown).unwrap_or(usize::MAX),
        env.now,
        env.time_zone,
    );
    worded(&mut model, env, env.locale);
    let empty = model["groups"].as_array().is_none_or(Vec::is_empty);
    model["mode"] = Value::from("source");
    model["data"] = Value::from("ready");
    model["label"] = label;
    model["empty"] = Value::Bool(empty);
    model["emptyText"] = Value::from(message(env, "blocks.timeline.empty", &[]));
    model["moreLabel"] = Value::from(message(env, "blocks.timeline.more", &[]));
    model["selectable"] = Value::Bool(props.get("selectState").and_then(Value::as_str).is_some());
    model["selected"] = props
        .get("selectState")
        .and_then(Value::as_str)
        .and_then(|name| controller.state_value(name))
        .cloned()
        .unwrap_or(Value::Null);
    model
}

pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    match name {
        "more" => {
            let shown = controller
                .local(node, "shown")
                .and_then(Value::as_u64)
                .unwrap_or_else(|| limit_of(props, "limit"));
            let next = shown.saturating_add(limit_of(props, "step"));
            controller.set_local(io, node, "shown", Value::from(next));
            true
        }
        "select" => {
            if let (Some(state), Some(key)) = (
                props.get("selectState").and_then(Value::as_str),
                payload.get("key").and_then(Value::as_str),
            ) {
                controller.write_state(io, state, Value::from(key));
            }
            true
        }
        _ => false,
    }
}

#[cfg(test)]
fn keys_of(model: &Value) -> Vec<String> {
    model["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|group| group["entries"].as_array().cloned().unwrap_or_default())
        .filter_map(|entry| crate::json::str_of(&entry, "key").map(str::to_owned))
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::models::tests::vectors;

    #[test]
    fn timeline_vectors() {
        for case in vectors("timeline/entries.json") {
            let rows: Vec<Row> = case["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|row| Row {
                    key: row["key"].as_str().unwrap_or_default().to_owned(),
                    time: row["time"].clone(),
                    fields: Map::new(),
                })
                .collect();
            let got = timeline_entries(
                &rows,
                case["order"] == "asc",
                usize::try_from(case["shown"].as_u64().unwrap_or(5)).unwrap_or(5),
                case["now"].as_str().unwrap_or_default(),
                case["timeZone"].as_str().unwrap_or("UTC"),
            );
            let days: Vec<Value> = got["groups"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|group| {
                    object([
                        ("day", group["day"].clone()),
                        ("label", group["label"].clone()),
                    ])
                })
                .collect();
            assert_eq!(
                Value::Array(days),
                case["expect"]["days"],
                "{}",
                case["name"]
            );
            assert_eq!(
                keys_of(&got),
                case["expect"]["keys"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect::<Vec<_>>(),
                "{}",
                case["name"]
            );
            assert_eq!(got["more"], case["expect"]["more"], "{}", case["name"]);
        }
    }
}
