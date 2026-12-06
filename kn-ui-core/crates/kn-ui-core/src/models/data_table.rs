//! `kn.data-table`'s model (kn-dev spec p4/16 G2, p2/46 R25, R33): a view source's `data` list as
//! rows of plain-text cells, the row keys, which row is chosen, and the source's paging. The port of
//! `data-table/format.ts` (`formatCell`, `statusTone`) and the derived data of `DataTable.tsx`.

use std::cell::RefCell;
use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::exact::Decimal;
use crate::format::{Locale, format_value};
use crate::json::{js_number, object, path_value};
use crate::models::chart::SourceData;

/// A source's paging, as the controller keeps it.
pub(crate) struct PagingState {
    pub(crate) more: bool,
    pub(crate) loading: bool,
    pub(crate) failed: bool,
}

/// `String(value)` of a scalar, JSON of anything else; `''` for null or missing.
pub(crate) fn shown(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => js_number(number),
        Some(Value::Bool(flag)) => flag.to_string(),
        Some(other) => other.to_string(),
    }
}

/// A cell's text (`formatCell`): empty for null or missing; a value the format cannot read is
/// shown as text, so a skewed answer stays visible.
pub(crate) fn cell_text(
    value: Option<&Value>,
    format: &str,
    time_zone: &str,
    locale: &dyn Locale,
) -> String {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return String::new();
    };
    let spec = match format {
        "number" | "duration" | "bytes" if Decimal::from_json(value).is_some() => {
            Some(serde_json::json!({"kind": format}))
        }
        "datetime" if crate::format::instant_of(value).is_some() => {
            Some(serde_json::json!({"kind": "datetime"}))
        }
        _ => None,
    };
    match spec {
        Some(spec) => format_value(value, Some(&spec), time_zone, locale),
        None => shown(Some(value)),
    }
}

/// The core's memo of cell texts (R58): a table re-projected for a `loadMore` or a selection
/// formats only the cells it has not drawn before. Keyed by the format, the zone and the raw
/// scalar; the locale is the core's own, fixed for its life. Cleared when it grows past
/// `CellMemo::MAX`.
#[derive(Default)]
pub(crate) struct CellMemo {
    texts: RefCell<HashMap<String, String>>,
}

impl CellMemo {
    const MAX: usize = 16_384;

    pub(crate) fn text(
        &self,
        value: Option<&Value>,
        format: &str,
        time_zone: &str,
        locale: &dyn Locale,
    ) -> String {
        let (kind, raw) = match value {
            Some(Value::String(text)) => ('s', text.as_str()),
            Some(Value::Number(number)) => ('n', number.as_str()),
            _ => return cell_text(value, format, time_zone, locale),
        };
        let key = format!("{format}\u{1}{time_zone}\u{1}{kind}{raw}");
        if let Some(text) = self.texts.borrow().get(&key) {
            return text.clone();
        }
        let text = cell_text(value, format, time_zone, locale);
        let mut memo = self.texts.borrow_mut();
        if memo.len() >= Self::MAX {
            memo.clear();
        }
        memo.insert(key, text.clone());
        text
    }
}

/// A status badge's tone from its text: generic words only, else neutral.
pub(crate) fn status_tone(text: &str) -> &'static str {
    let word = text.trim().to_lowercase();
    match word.as_str() {
        "ok" | "ready" | "active" | "done" | "stored" | "succeeded" | "success" | "healthy"
        | "complete" | "completed" | "passed" => "success",
        "error" | "failed" | "failure" | "denied" | "rejected" | "unhealthy" | "dead"
        | "expired" => "danger",
        "pending" | "warning" | "degraded" | "queued" | "waiting" | "retrying" | "stale" => {
            "warning"
        }
        "running" | "in-progress" | "in_progress" | "in progress" | "started" | "uploading" => {
            "primary"
        }
        _ => "neutral",
    }
}

/// A row key's text: a non-empty string or a finite number.
pub(crate) fn key_text(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        Some(Value::Number(number)) => Some(js_number(number)),
        _ => None,
    }
}

fn path(value: Option<&Value>) -> Option<&[Value]> {
    value.and_then(Value::as_array).map(Vec::as_slice)
}

/// The rows of a source's result: its `data` list.
pub(crate) fn rows_of(result: &Value) -> &[Value] {
    result
        .get("data")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// One row's cells, `{raw, text, tone}` per column.
fn row_cells(
    row: &Value,
    columns: &[Value],
    time_zone: &str,
    locale: &dyn Locale,
    cells: &CellMemo,
    unavailable: &str,
) -> Value {
    Value::Array(
        columns
            .iter()
            .map(|column| {
                let format = column
                    .get("format")
                    .and_then(Value::as_str)
                    .unwrap_or("text");
                let raw = path(column.get("path")).and_then(|at| path_value(row, at));
                if format == "reference" {
                    return reference_cell(raw, unavailable);
                }
                let text = cells.text(raw, format, time_zone, locale);
                let tone = if format == "status" && !text.is_empty() {
                    Value::from(status_tone(&text))
                } else {
                    Value::Null
                };
                object([
                    ("raw", raw.cloned().unwrap_or(Value::Null)),
                    ("text", Value::from(text)),
                    ("tone", tone),
                ])
            })
            .collect(),
    )
}

/// Kn-dev spec p8/15 R31: a relationship cell shows its `meta.label`, `unavailable` when it has an
/// id but no label, and nothing for `data: null`; never the id.
fn reference_cell(raw: Option<&Value>, unavailable: &str) -> Value {
    let raw = raw.cloned().unwrap_or(Value::Null);
    let label = raw["meta"]["label"].as_str().map(str::to_owned);
    let has_id = raw["data"]["id"].is_string();
    let mut cell = object([
        (
            "text",
            Value::from(match (&label, has_id) {
                (Some(label), _) => label.clone(),
                (None, true) => unavailable.to_owned(),
                (None, false) => String::new(),
            }),
        ),
        ("tone", Value::Null),
    ]);
    if label.is_none() && has_id {
        cell["unavailable"] = Value::Bool(true);
    }
    cell["raw"] = raw;
    cell
}

/// `kn.data-table`'s model (`render-models/kn.data-table.v1`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn data_table_model(
    props: &Map<String, Value>,
    data: SourceData,
    selected: Option<&Value>,
    paging: &PagingState,
    time_zone: &str,
    locale: &dyn Locale,
    cells: &CellMemo,
    unavailable: &str,
) -> Value {
    let result = match data {
        SourceData::Pending => return serde_json::json!({"data": "pending"}),
        SourceData::Error => return serde_json::json!({"data": "error"}),
        SourceData::Ready(result) => result,
    };
    let id = [Value::from("id")];
    let key_path = path(props.get("rowKey")).unwrap_or(&id);
    let selecting = props.get("select").is_some_and(Value::is_string);
    let columns: &[Value] = path(props.get("columns")).unwrap_or(&[]);
    let rows: Vec<Value> = rows_of(result)
        .iter()
        .map(|row| {
            let key = key_text(path_value(row, key_path));
            let chosen =
                selecting && key.is_some() && selected.and_then(Value::as_str) == key.as_deref();
            object([
                ("key", key.map_or(Value::Null, Value::from)),
                (
                    "cells",
                    row_cells(row, columns, time_zone, locale, cells, unavailable),
                ),
                ("selected", Value::Bool(chosen)),
            ])
        })
        .collect();
    let actions: Vec<Value> = path(props.get("rowActions"))
        .unwrap_or(&[])
        .iter()
        .map(|action| {
            object([
                ("kind", action.get("kind").cloned().unwrap_or(Value::Null)),
                ("label", action.get("label").cloned().unwrap_or(Value::Null)),
            ])
        })
        .collect();
    object([
        ("data", Value::from("ready")),
        ("rows", Value::Array(rows)),
        ("selectable", Value::Bool(selecting)),
        ("actions", Value::Array(actions)),
        (
            "paging",
            object([
                ("more", Value::Bool(paging.more)),
                ("loading", Value::Bool(paging.loading)),
                ("failed", Value::Bool(paging.failed)),
            ]),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::FixtureLocale;

    #[test]
    fn cells_fall_back_to_text() {
        let text =
            |value: Value, format: &str| cell_text(Some(&value), format, "UTC", &FixtureLocale);
        assert_eq!(text(Value::from(1234), "number"), "⟦number:1234|digits=3⟧");
        assert_eq!(text(Value::from("abc"), "number"), "abc");
        assert_eq!(text(serde_json::json!({"a": [1]}), "text"), "{\"a\":[1]}");
        assert_eq!(text(Value::from("nope"), "datetime"), "nope");
        assert_eq!(cell_text(None, "number", "UTC", &FixtureLocale), "");
        assert_eq!(text(Value::from(true), "text"), "true");
    }

    #[test]
    fn tones() {
        assert_eq!(status_tone(" Done "), "success");
        assert_eq!(status_tone("FAILED"), "danger");
        assert_eq!(status_tone("queued"), "warning");
        assert_eq!(status_tone("in progress"), "primary");
        assert_eq!(status_tone("whatever"), "neutral");
    }
}
