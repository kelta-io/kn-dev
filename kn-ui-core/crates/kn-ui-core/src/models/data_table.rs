//! `kn.data-table`'s model (kn-dev spec p4/16 G2, p2/46 R25, R33): a view source's `data` list as
//! rows of plain-text cells, the row keys, which row is chosen, and the source's paging. The port of
//! `data-table/format.ts` (`formatCell`, `statusTone`) and the derived data of `DataTable.tsx`.

use std::cell::RefCell;
use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::format::{Locale, format_value};
use crate::json::{js_number, object, path_value};
use crate::models::chart::SourceData;
use kn_value_format::Decimal;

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

/// A cell's text in a value format (kn-dev spec p8/14 R14, `kn.data-table` 1.4.0's column
/// `format` as an object): empty for null or missing; a value the format's kind cannot read is
/// shown as text, as [`cell_text`] does; else [`format_value`] of the format.
pub(crate) fn formatted_cell(
    value: Option<&Value>,
    format: &Value,
    time_zone: &str,
    locale: &dyn Locale,
) -> String {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return String::new();
    };
    let readable = match format.get("kind").and_then(Value::as_str).unwrap_or("text") {
        "datetime" | "date" => {
            crate::format::instant_of(value).is_some()
                || value
                    .as_str()
                    .is_some_and(|text| text.parse::<jiff::civil::Date>().is_ok())
        }
        "text" => true,
        _ => Decimal::from_json(value).is_some(),
    };
    if readable {
        format_value(value, Some(format), time_zone, locale)
    } else {
        shown(Some(value))
    }
}

/// The core's memo of cell texts (R58): a table re-projected for a `loadMore` or a selection
/// formats only the cells it has not drawn before. Keyed by the format, the zone and the raw
/// scalar; the locale is the core's own, fixed for its life. Cleared when it grows past
/// `CellMemo::MAX`.
#[derive(Default)]
pub(crate) struct CellMemo {
    texts: RefCell<HashMap<String, String>>,
    /// Display rules compiled by collection, field and expression (kn-dev spec p8/14 R23): each
    /// once per session; `None` for one that does not compile as BOOLEAN.
    rules: RefCell<HashMap<String, Option<core_formula::CompiledFormula>>>,
    /// How many rules this session compiled (a test reads it).
    compiled: std::cell::Cell<usize>,
}

impl CellMemo {
    const MAX: usize = 16_384;

    /// The display rule `key`, compiled by `compile` the first time the session meets it.
    pub(crate) fn rule(
        &self,
        key: &str,
        compile: impl FnOnce() -> Option<core_formula::CompiledFormula>,
    ) -> Option<core_formula::CompiledFormula> {
        if let Some(found) = self.rules.borrow().get(key) {
            return found.clone();
        }
        let compiled = compile();
        self.compiled.set(self.compiled.get() + 1);
        let mut rules = self.rules.borrow_mut();
        if rules.len() >= Self::MAX {
            rules.clear();
        }
        rules.insert(key.to_owned(), compiled.clone());
        compiled
    }

    /// How many display rules the session compiled.
    #[cfg(test)]
    pub(crate) fn compiled_rules(&self) -> usize {
        self.compiled.get()
    }

    /// [`formatted_cell`], memoized by the format's JSON, the zone and the raw value.
    pub(crate) fn formatted(
        &self,
        value: Option<&Value>,
        format: &Value,
        time_zone: &str,
        locale: &dyn Locale,
    ) -> String {
        let (kind, raw) = match value {
            Some(Value::String(text)) => ('s', text.as_str()),
            Some(Value::Number(number)) => ('n', number.as_str()),
            _ => return formatted_cell(value, format, time_zone, locale),
        };
        let key = format!("{format}\u{1}{time_zone}\u{1}{kind}{raw}");
        if let Some(text) = self.texts.borrow().get(&key) {
            return text.clone();
        }
        let text = formatted_cell(value, format, time_zone, locale);
        let mut memo = self.texts.borrow_mut();
        if memo.len() >= Self::MAX {
            memo.clear();
        }
        memo.insert(key, text.clone());
        text
    }

    pub(crate) fn text(
        &self,
        value: Option<&Value>,
        format: &str,
        time_zone: &str,
        locale: &dyn Locale,
    ) -> String {
        // Any other format shows the value as it is: a memo's key would cost more than its text.
        if !matches!(format, "number" | "duration" | "bytes" | "datetime") {
            return cell_text(value, format, time_zone, locale);
        }
        let (kind, raw) = match value {
            Some(Value::String(text)) => ('s', text.as_str()),
            Some(Value::Number(number)) => ('n', number.as_str()),
            _ => return cell_text(value, format, time_zone, locale),
        };
        let mut key = String::with_capacity(format.len() + time_zone.len() + raw.len() + 3);
        key.push_str(format);
        key.push('\u{1}');
        key.push_str(time_zone);
        key.push('\u{1}');
        key.push(kind);
        key.push_str(raw);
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
        // A report's dataset is `{rows, total}` (kn-dev spec p11/02 R41).
        .get("data")
        .or_else(|| result.get("rows"))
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
                let raw = path(column.get("path")).and_then(|at| path_value(row, at));
                if let Some(spec) = column.get("format").filter(|format| format.is_object()) {
                    return object([
                        ("raw", raw.cloned().unwrap_or(Value::Null)),
                        (
                            "text",
                            Value::from(cells.formatted(raw, spec, time_zone, locale)),
                        ),
                        ("tone", Value::Null),
                    ]);
                }
                let format = column
                    .get("format")
                    .and_then(Value::as_str)
                    .unwrap_or("text");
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

    /// Kn-dev spec p8/14 R14: a column's format may be a value format object; its texts are
    /// memoized by the format, so two formats of one value never share a text.
    #[test]
    fn value_format_column() {
        let cells = CellMemo::default();
        let percent = serde_json::json!({"kind": "percent", "scale": "points", "digits": 1});
        let compact = serde_json::json!({"kind": "number", "notation": "compact"});
        let value = Value::from(42);
        assert_eq!(
            cells.formatted(Some(&value), &percent, "UTC", &FixtureLocale),
            "⟦percent:0.42|digits=1⟧"
        );
        assert_eq!(
            cells.formatted(Some(&value), &compact, "UTC", &FixtureLocale),
            "⟦number:42|notation=compact⟧"
        );
        assert_eq!(cells.formatted(None, &compact, "UTC", &FixtureLocale), "");
        assert_eq!(
            cells.formatted(Some(&Value::from("n/a")), &compact, "UTC", &FixtureLocale),
            "n/a"
        );
        let row = serde_json::json!({"attributes": {"share": 42}});
        let columns = [serde_json::json!({"path": ["attributes", "share"], "format": percent})];
        let out = row_cells(&row, &columns, "UTC", &FixtureLocale, &cells, "?");
        assert_eq!(
            out,
            serde_json::json!([{"raw": 42, "text": "⟦percent:0.42|digits=1⟧", "tone": null}])
        );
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
