//! One dataset as CSV (R12): a line for each group or record, every key in a column of its own,
//! and no totals. Values are written by the list export's table
//! (`ui/export-values.v1.json`, [`core_api::export::cells`]).

use core_api::export::{Column, Kind as Cells, cells, csv_cell};
use kn_ui_core::ReportWords;
use serde_json::Value;

use crate::data::{self, Kind, is_own, list, text};
use crate::say;

/// The mark that tells Excel the text is UTF-8.
const MARK: &str = "\u{feff}";

/// A column of the file.
struct Written<'a> {
    column: &'a Value,
    kind: Cells,
    /// Whether its figures are another period's.
    before: bool,
}

impl<'a> Written<'a> {
    fn new(column: &'a Value, before: bool) -> Self {
        let kind = match column["type"].as_str() {
            Some("number") => Cells::Decimal,
            Some("money") => Cells::Currency,
            Some("boolean") => Cells::Boolean,
            Some("date") => Cells::Date,
            Some("datetime") => Cells::DateTime,
            _ => Cells::Text,
        };
        Self { column, kind, before }
    }

    fn headers(&self, words: &ReportWords<'_>) -> Vec<String> {
        let label = text(self.column, "label");
        let (name, display) = if self.before {
            let values = [("name", Value::from(label))];
            let display = say(words.messages, words.locale, "core.reportFile.before", &values);
            (format!("{}_before", text(self.column, "key")), display)
        } else {
            (text(self.column, "key").to_owned(), label.to_owned())
        };
        let column = Column {
            name,
            display,
            kind: self.kind,
            labels: Vec::new(),
        };
        column.headers(true, false)
    }

    /// The cells of a value, already safe to put between commas.
    fn cells(&self, value: &Value, kind: Cells) -> Vec<String> {
        let column = Column {
            name: String::new(),
            display: String::new(),
            kind,
            labels: Vec::new(),
        };
        cells(&column, value, false, true)
    }

    fn figure(&self, datum: &Value) -> Vec<String> {
        self.quoted(self.cells(datum, self.kind), datum)
    }

    fn key(&self, key: &Value, words: &ReportWords<'_>) -> Vec<String> {
        let value = &key["value"];
        let has_words = key["state"] == "noAccess" || key["label"].is_string() || key["to"].is_string();
        if value.is_null() && !has_words {
            return self.quoted(self.cells(value, self.kind), value);
        }
        // A period is its first day or instant, for a program to group by. Its key has the offset of
        // the run's zone: in UTC a month could begin in the one before.
        if let (true, Some(start)) = (self.column["bucket"].is_string(), value.as_str()) {
            return self.word(start.to_owned());
        }
        // What has a name is its name.
        if has_words || self.column["bucket"].is_object() {
            return self.word(words.key(self.column, key));
        }
        self.quoted(self.cells(value, self.kind), value)
    }

    /// `text` where a value would be.
    fn word(&self, text: String) -> Vec<String> {
        let mut out = vec![csv_cell(&text)];
        out.resize(if self.kind == Cells::Currency { 2 } else { 1 }, csv_cell(""));
        out
    }

    /// A numeral is no formula, whatever its sign: the guard is for text.
    fn quoted(&self, cells: Vec<String>, value: &Value) -> Vec<String> {
        let numeral = matches!(data::datum(self.column, value), Kind::Number(_) | Kind::Money(..));
        cells
            .into_iter()
            .enumerate()
            .map(|(index, cell)| {
                if numeral && index == 0 {
                    format!("\"{cell}\"")
                } else {
                    csv_cell(&cell)
                }
            })
            .collect()
    }
}

/// The dataset as a file's bytes; `None` when it did not run.
pub fn csv(dataset: &Value, words: &ReportWords<'_>) -> Option<Vec<u8>> {
    if dataset["status"] != "ok" {
        return None;
    }
    let mut out = MARK.to_owned();
    let mut line = |cells: Vec<String>| {
        out.push_str(&cells.join(","));
        out.push_str("\r\n");
    };
    let heads = |columns: &[Written<'_>]| {
        let names = columns.iter().flat_map(|column| column.headers(words)).collect();
        different(names).iter().map(|name| csv_cell(name)).collect()
    };
    if dataset["kind"] == "records" {
        let fields: Vec<Written<'_>> = list(dataset, "fields")
            .iter()
            .map(|field| Written::new(field, false))
            .collect();
        line(heads(&fields));
        for row in list(dataset, "rows") {
            let cells = fields.iter().zip(list(row, "cells"));
            line(cells.flat_map(|(field, cell)| field.key(cell, words)).collect());
        }
        return Some(out.into_bytes());
    }
    let (row_keys, column_keys) = (list(dataset, "rowKeys"), list(dataset, "columnKeys"));
    let keys = |all: &'static str| list(dataset, all).iter().map(|key| Written::new(key, false));
    let (down, across): (Vec<_>, Vec<_>) = (keys("rowKeys").collect(), keys("columnKeys").collect());
    let compared = compared(dataset);
    let values: Vec<Written<'_>> = list(dataset, "values")
        .iter()
        .zip(&compared)
        .flat_map(|(value, compared)| {
            let before = compared.then(|| Written::new(value, true));
            std::iter::once(Written::new(value, false)).chain(before)
        })
        .collect();
    let all: Vec<Written<'_>> = down
        .iter()
        .chain(&across)
        .chain(&values)
        .map(|each| Written::new(each.column, each.before))
        .collect();
    line(heads(&all));
    let (rows, columns, cells) = (list(dataset, "rows"), list(dataset, "columns"), &dataset["cells"]);
    for (r, row) in rows.iter().enumerate() {
        if !row_keys.is_empty() && !is_own(row) {
            continue;
        }
        for (c, column) in columns.iter().enumerate() {
            let figures = cells[r][c].as_array().map_or(&[][..], Vec::as_slice);
            // No record is in both groups.
            if !column_keys.is_empty() && (!is_own(column) || figures.iter().all(Value::is_null)) {
                continue;
            }
            let mut out = member(&down, row, words);
            out.extend(member(&across, column, words));
            for (figure, value) in values.iter().zip(places(&compared)) {
                let (index, part) = value;
                out.extend(figure.figure(&figures.get(index).unwrap_or(&Value::Null)[part]));
            }
            line(out);
        }
    }
    Some(out.into_bytes())
}

/// Which values of a dataset have a figure to compare with.
pub(crate) fn compared(dataset: &Value) -> Vec<bool> {
    let mut out = vec![false; list(dataset, "values").len()];
    for column in list(dataset, "cells").iter().filter_map(Value::as_array).flatten() {
        for (found, cell) in out.iter_mut().zip(column.as_array().into_iter().flatten()) {
            *found |= cell.get("previous").is_some();
        }
    }
    out
}

/// Where the figures of each column are: the value's index, and the member of its cell.
pub(crate) fn places(compared: &[bool]) -> Vec<(usize, &'static str)> {
    let each = compared.iter().enumerate();
    each.flat_map(|(index, compared)| std::iter::once((index, "value")).chain(compared.then_some((index, "previous"))))
        .collect()
}

/// The keys of a group; "Other" in the place of the first it has not.
fn member(keys: &[Written<'_>], member: &Value, words: &ReportWords<'_>) -> Vec<String> {
    let own = list(member, "keys");
    let of = |(index, key): (usize, &Written<'_>)| match own.get(index) {
        Some(value) => key.key(value, words),
        None if index == own.len() && member["kind"] == "other" => {
            key.word(say(words.messages, words.locale, "blocks.report.key.other", &[]))
        }
        None => key.word(String::new()),
    };
    keys.iter().enumerate().flat_map(of).collect()
}

/// `names` with a number behind the second of a kind: a program reads columns by their names.
fn different(names: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    let once = |name: String| {
        let another = (2..).map(|number| format!("{name} ({number})"));
        let free = std::iter::once(name.clone())
            .chain(another)
            .find(|each| !seen.contains(each));
        let free = free.unwrap_or(name);
        seen.insert(free.clone());
        free
    };
    names.into_iter().map(once).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::Glyphs;
    use crate::samples::{PERIODS, invoices, messages, periods, sales};

    fn written(dataset: &Value) -> Vec<String> {
        let (messages, locale) = (messages(), Glyphs::new("en-US"));
        let words = ReportWords {
            messages: &messages,
            time_zone: "Europe/Berlin",
            locale: &locale,
        };
        let bytes = csv(dataset, &words).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        let text = text.strip_prefix('\u{feff}').expect("a byte order mark");
        assert!(text.ends_with("\r\n"));
        text.trim_end().split("\r\n").map(str::to_owned).collect()
    }

    /// One dataset of one field or key, with one value.
    fn one(column: &Value, cell: &Value) -> String {
        let dataset =
            json!({"kind": "records", "status": "ok", "fields": [column], "rows": [{"id": "1", "cells": [cell]}]});
        written(&dataset)[1].clone()
    }

    #[test]
    fn a_line_for_each_group_without_totals() {
        let lines = written(&sales("sales"));
        assert_eq!(
            lines[0],
            "\"Region\",\"Stage\",\"Amount\",\"amount_currency_code\",\"Amount, before\",\"amount_before_currency_code\",\"Deals\""
        );
        assert_eq!(
            lines[1],
            "\"North\",\"Open\",\"12345.50\",\"EUR\",\"11110.00\",\"EUR\",\"12\""
        );
        // Five regions by three stages.
        assert_eq!(lines.len(), 16);
        assert!(!lines.iter().any(|line| line.contains("Total")));
    }

    #[test]
    fn records_with_every_kind_of_cell() {
        let lines = written(&invoices("invoices", 8));
        assert_eq!(
            lines[0],
            "\"Number\",\"Customer\",\"Due\",\"Amount\",\"amount_currency_code\",\"Paid\""
        );
        assert_eq!(
            lines[4],
            "\"INV-00004\",\"No access\",\"2026-03-04\",\"933.25\",\"EUR\",\"true\""
        );
        assert_eq!(lines.len(), 9);
    }

    /// The vectors of the list export, for the kinds a report has.
    #[test]
    fn values_are_the_exports() {
        let table: Value =
            serde_json::from_str(include_str!("../../../../kn-protocol/ui/export-values.v1.json")).unwrap();
        let mut seen = 0;
        for case in table["cases"].as_array().unwrap() {
            let kind = match case["field"]["type"].as_str().unwrap() {
                "integer" | "decimal" => "number",
                "boolean" => "boolean",
                "date" => "date",
                "datetime" => "datetime",
                "currency" => "money",
                "string" | "text" => "text",
                _ => continue,
            };
            if case["expected"].is_null() {
                continue;
            }
            // A result has its numbers as text.
            let value = match &case["value"] {
                Value::Number(number) => Value::from(number.to_string()),
                other => other.clone(),
            };
            let column = json!({"key": "x", "label": "X", "type": kind});
            let cells = case["expected"].as_array().unwrap().iter();
            let expected: Vec<String> = cells.map(|c| format!("\"{}\"", c["cell"].as_str().unwrap())).collect();
            assert_eq!(
                one(&column, &json!({"value": value})),
                expected.join(","),
                "{}",
                case["name"]
            );
            seen += 1;
        }
        assert!(seen >= 7, "{seen}");
    }

    #[test]
    fn a_negative_number_is_a_number() {
        let number = json!({"key": "x", "label": "X", "type": "number"});
        assert_eq!(one(&number, &json!({"value": "-5.20"})), "\"-5.20\"");
        let money = json!({"key": "x", "label": "X", "type": "money"});
        assert_eq!(
            one(&money, &json!({"value": {"amount": "-1", "currency": "EUR"}})),
            "\"-1\",\"EUR\""
        );
        let text = json!({"key": "x", "label": "X", "type": "text"});
        assert_eq!(one(&text, &json!({"value": "-5"})), "\"'-5\"");
    }

    /// A period is its first day or instant, as a program reads it.
    #[test]
    fn a_period_is_its_start() {
        for (unit, starts, ..) in PERIODS {
            let lines = written(&periods(unit, starts));
            for (line, start) in lines[1..].iter().zip(starts) {
                assert!(line.starts_with(&format!("\"{start}\",")), "{unit}: {line}");
            }
        }
    }

    #[test]
    fn other_periods_and_equal_names() {
        let dataset = json!({"kind": "groups", "status": "ok",
            "rowKeys": [{"key": "a", "label": "Name", "type": "date", "bucket": "month"},
                {"key": "b", "label": "Name", "type": "text"}],
            "columnKeys": [], "values": [{"key": "n", "label": "Name", "type": "number"}],
            "rows": [{"kind": "group", "keys": [{"value": "2026-03-01"}, {"value": null}]},
                {"kind": "other", "keys": [{"value": "2026-03-01"}]}, {"kind": "subtotal", "keys": [{"value": "2026-03-01"}]},
                {"kind": "total", "keys": []}],
            "columns": [{"kind": "total", "keys": []}],
            "cells": [[[{"value": "1"}]], [[{"value": "2"}]], [[{"value": "3"}]], [[{"value": "3"}]]]});
        assert_eq!(
            written(&dataset),
            [
                "\"Name\",\"Name (2)\",\"Name (3)\"",
                "\"2026-03-01\",\"\",\"1\"",
                "\"2026-03-01\",\"Other\",\"2\"",
            ]
        );
    }
}
