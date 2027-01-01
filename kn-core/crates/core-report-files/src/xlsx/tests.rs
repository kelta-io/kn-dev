//! Workbooks written and read back by another crate, cell by cell.

use std::io::Cursor;

use calamine::{Data, Reader as _, Xlsx};

use super::*;
use crate::samples::{PERIODS, invoices, messages, periods, sales};

fn result(datasets: Vec<Value>) -> Value {
    json!({"ranAt": "2026-03-31T12:00:00Z", "timeZone": "Europe/Berlin", "parameters": {}, "datasets": datasets})
}

fn made(datasets: Vec<Value>) -> Result<Vec<u8>, NotWritten> {
    let (messages, locale) = (messages(), Glyphs::new("en-US"));
    let words = ReportWords {
        messages: &messages,
        time_zone: "Europe/Berlin",
        locale: &locale,
    };
    let about = About {
        title: "Sales by region",
        person: "Ada Example",
        time: "March 31, 2026, 14:00 CEST",
        chosen: &[["Period", "This month"]],
        summary: None,
        left_out: &["A list of records was left out. You need permission to export records.".to_owned()],
        address: Some("https://example.com/t/reports/1"),
    };
    workbook(&result(datasets), &words, &locale, &about)
}

fn read(datasets: Vec<Value>) -> Xlsx<Cursor<Vec<u8>>> {
    Xlsx::new(Cursor::new(made(datasets).unwrap())).unwrap()
}

fn sheet(book: &mut Xlsx<Cursor<Vec<u8>>>, name: &str) -> Vec<Vec<Data>> {
    let range = book.worksheet_range(name).unwrap();
    range.rows().map(<[Data]>::to_vec).collect()
}

/// One file inside the workbook.
fn part(bytes: &[u8], name: &str) -> String {
    let mut files = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    std::io::read_to_string(files.by_name(name).unwrap()).unwrap()
}

fn words(text: &str) -> Data {
    Data::String(text.to_owned())
}

/// The cells under the heading of one field's values.
fn cells(column: &Value, values: &[Value]) -> Vec<Data> {
    let rows: Vec<Value> = values
        .iter()
        .map(|value| json!({"id": "1", "cells": [value]}))
        .collect();
    let dataset =
        json!({"key": "a", "kind": "records", "status": "ok", "title": "A", "fields": [column], "rows": rows});
    let mut book = read(vec![dataset]);
    let range = book.worksheet_range("A").unwrap();
    (1..=values.len())
        .map(|row| {
            range
                .get_value((u32::try_from(row).unwrap(), 0))
                .cloned()
                .unwrap_or(Data::Empty)
        })
        .collect()
}

/// The number format of the one cell of `column` with `value`.
fn code(column: &Value, value: &Value) -> String {
    let dataset = json!({"key": "a", "kind": "records", "status": "ok", "title": "A", "fields": [column],
        "rows": [{"id": "1", "cells": [{"value": value}]}]});
    let styles = part(&made(vec![dataset]).unwrap(), "xl/styles.xml");
    // One of Excel's own has no code in the file, only its number: `#,##0` is 3.
    let (_, after) = styles.split_once("formatCode=\"").unwrap();
    after.split_once('"').unwrap().0.replace("&quot;", "\"")
}

#[test]
fn a_sheet_for_each_dataset_in_the_pages_shape() {
    let mut book = read(vec![sales("sales"), invoices("invoices", 8)]);
    assert_eq!(book.sheet_names(), ["Sales", "Invoices", "About"]);
    let rows = sheet(&mut book, "Sales");
    let heads = |row: usize| rows[row].iter().take(5).cloned().collect::<Vec<_>>();
    assert_eq!(
        heads(0),
        [Data::Empty, words("Open"), words("Open"), words("Open"), words("Won")]
    );
    assert_eq!(
        heads(1),
        [
            words("Region"),
            words("Amount"),
            words("Amount, before"),
            words("Deals"),
            words("Amount")
        ]
    );
    assert_eq!(
        heads(2),
        [
            words("North"),
            Data::Float(12345.5),
            Data::Float(11110.0),
            Data::Float(12.0),
            Data::Float(14045.5)
        ]
    );
    // Five regions and the total; three stages and the total.
    assert_eq!(rows.len(), 2 + 6);
    assert_eq!(rows[7][0], words("Total"));
    assert_eq!(rows[0][10], words("Total"));
    assert_eq!(rows[7][10], Data::Float(581_025.5));

    let rows = sheet(&mut book, "Invoices");
    assert_eq!(rows[0][1], words("Customer"));
    assert_eq!(rows[4][1], words("No access"));
    assert_eq!(rows[4][3], Data::Float(933.25));
    assert_eq!(rows[4][4], words("Yes"));
    let Data::DateTime(due) = &rows[4][2] else {
        panic!("{:?}", rows[4][2]);
    };
    // 2026-03-04.
    assert!((due.as_f64() - 46_085.0).abs() < f64::EPSILON, "{due:?}");
}

#[test]
fn no_formulas_no_merged_cells_and_a_frozen_heading() {
    let bytes = made(vec![sales("sales")]).unwrap();
    let sheet = part(&bytes, "xl/worksheets/sheet1.xml");
    assert!(!sheet.contains("<f>") && !sheet.contains("mergeCell"));
    assert!(sheet.contains("xSplit=\"1\" ySplit=\"2\"") && sheet.contains("state=\"frozen\""));
    // The same report gives the same bytes.
    assert!(bytes == made(vec![sales("sales")]).unwrap());
}

#[test]
fn text_is_text_whatever_it_begins_with() {
    let column = json!({"key": "a", "label": "A", "type": "text"});
    let values = ["=1+1", "+1", "-1", "@SUM(A1)", "0012", "https://example.com"];
    let cells = cells(&column, &values.map(|value| json!({"value": value})));
    assert_eq!(cells, values.map(words));
}

#[test]
fn long_numbers_are_text_and_about_says_so() {
    let column = json!({"key": "a", "label": "A", "type": "number"});
    let values = [
        "123456789012345",
        "1234567890123456",
        "-0.1234567890123456789",
        "1000000000000000000",
    ];
    let found = cells(&column, &values.map(|value| json!({"value": value})));
    assert_eq!(found[0], Data::Float(123_456_789_012_345.0));
    assert_eq!(found[1], words("1234567890123456"));
    // The page shows three digits of it, and Excel keeps those.
    assert_eq!(found[2], Data::Float(-0.123_456_789_012_345_68));
    assert_eq!(found[3], Data::Float(1e18));
    let about = |value: &str| {
        let rows = json!([{"id": "1", "cells": [{"value": value}]}]);
        let mut book = read(vec![
            json!({"key": "a", "kind": "records", "status": "ok", "title": "A", "fields": [column], "rows": rows}),
        ]);
        sheet(&mut book, "About")
            .iter()
            .any(|row| row[1].to_string().contains("more than 15 digits"))
    };
    assert!(about(values[1]) && !about(values[0]));
}

#[test]
fn numbers_have_the_values_format() {
    let number = |format: Value| json!({"key": "a", "label": "A", "type": "number", "format": format});
    assert_eq!(
        code(&number(json!({"kind": "number", "digits": 1})), &json!("1234.567")),
        "#,##0.0"
    );
    assert_eq!(
        code(&number(json!({"kind": "percent", "digits": 1})), &json!("0.12345")),
        "#,##0.0%"
    );
    assert_eq!(
        code(&number(json!({"kind": "unit", "unit": "celsius"})), &json!("21.5")),
        "#,##0.0 \"°C\""
    );
    assert_eq!(
        code(
            &number(json!({"kind": "number", "grouping": false, "signDisplay": "always"})),
            &json!("2.5")
        ),
        "+0.0;-0.0;+0.0"
    );
    let money = json!({"key": "a", "label": "A", "type": "money"});
    assert_eq!(
        code(&money, &json!({"amount": "12.5", "currency": "EUR"})),
        "#,##0.00 [$EUR]"
    );
    assert_eq!(
        code(&money, &json!({"amount": "1200", "currency": "JPY"})),
        "#,##0 [$JPY]"
    );
}

#[test]
fn a_percent_is_a_fraction() {
    let column = |scale: &str| json!({"key": "a", "label": "A", "type": "number", "format": {"kind": "percent", "scale": scale}});
    assert_eq!(
        cells(&column("fraction"), &[json!({"value": "0.125"})]),
        [Data::Float(0.125)]
    );
    assert_eq!(
        cells(&column("points"), &[json!({"value": "12.5"})]),
        [Data::Float(0.125)]
    );
}

#[test]
fn dates_and_times_are_the_zones() {
    let day = json!({"key": "a", "label": "A", "type": "date"});
    let found = cells(
        &day,
        &[
            json!({"value": "1899-12-31"}),
            json!({"value": "1900-03-01"}),
            json!({"value": null}),
        ],
    );
    assert!(
        matches!(&found[0], Data::String(text) if text.contains("1899")),
        "{:?}",
        found[0]
    );
    assert!(matches!(&found[1], Data::DateTime(day) if (day.as_f64() - 61.0).abs() < f64::EPSILON));
    assert_eq!(found[2], Data::Empty);
    let time = json!({"key": "a", "label": "A", "type": "datetime"});
    let found = cells(&time, &[json!({"value": "2026-03-31T10:00:00Z"})]);
    // Noon in Berlin.
    assert!(
        matches!(&found[0], Data::DateTime(time) if (time.as_f64() - 46_112.5).abs() < 1e-9),
        "{:?}",
        found[0]
    );
}

#[test]
fn groups_without_a_name_other_and_months() {
    let dataset = json!({"key": "a", "title": "A", "kind": "groups", "status": "ok",
        "rowKeys": [{"key": "m", "label": "Month", "type": "date", "bucket": "month"}, {"key": "b", "label": "Name", "type": "text"}],
        "columnKeys": [], "values": [{"key": "n", "label": "Count", "type": "number"}],
        "rows": [{"kind": "group", "keys": [{"value": "2026-03-01"}, {"value": null}]},
            {"kind": "other", "keys": [{"value": "2026-03-01"}]}, {"kind": "total", "keys": []}],
        "columns": [{"kind": "total", "keys": []}], "cells": [[[{"value": "1"}]], [[null]], [[{"value": "3"}]]]});
    let mut book = read(vec![dataset]);
    let rows = sheet(&mut book, "A");
    assert_eq!(rows[0], [words("Month"), words("Name"), words("Count")]);
    assert!(matches!(&rows[1][0], Data::DateTime(_)));
    assert_eq!(rows[1][1..], [words("None"), Data::Float(1.0)]);
    assert_eq!(rows[2][1..], [words("Other"), Data::Empty]);
    assert_eq!(rows[3], [words("Total"), Data::Empty, Data::Float(3.0)]);
}

/// R11: a month of a date is a date Excel shows as one; any other period is its words.
#[test]
fn a_period_reads_as_on_the_page() {
    for (unit, starts, english, _) in PERIODS {
        let mut book = read(vec![periods(unit, starts)]);
        let rows = sheet(&mut book, unit);
        for (row, word) in rows[1..].iter().zip(english) {
            if unit == "month" && !starts[0].contains('T') {
                assert!(matches!(&row[0], Data::DateTime(_)), "{row:?}");
            } else {
                assert_eq!(row[0], words(word), "{unit}");
            }
        }
    }
}

#[test]
fn names_excel_takes() {
    let titled = |title: &str| json!({"key": "a", "title": title, "kind": "groups", "status": "noAccess"});
    let long = "Bookings by region and by city of departure";
    let titles = ["In/out [all]", "about", "", "'History'", long, long, "Sales", "sales"];
    let book = read(titles.map(titled).to_vec());
    assert_eq!(
        book.sheet_names(),
        [
            "In out all",
            "about (2)",
            "Table 3",
            "Table 4",
            "Bookings by region and by city…",
            "Bookings by region and by … (2)",
            "Sales",
            "sales (2)",
            "About"
        ]
    );
}

#[test]
fn about_says_what_it_is() {
    let mut book = read(vec![
        sales("sales"),
        json!({"key": "b", "title": "B", "kind": "records", "status": "noAccess"}),
    ]);
    let rows = sheet(&mut book, "About");
    let pairs: Vec<[String; 2]> = rows
        .iter()
        .map(|row| [row[0].to_string(), row[1].to_string()])
        .collect();
    let pair = |a: &str, b: &str| [a.to_owned(), b.to_owned()];
    assert_eq!(pairs[0], pair("Report", "Sales by region"));
    assert_eq!(pairs[1], pair("Data visible to", "Ada Example"));
    assert_eq!(pairs[3], pair("Period", "This month"));
    assert!(pairs.contains(&pair("Sales", "1 row is hidden from you")));
    assert!(pairs.contains(&pair("B", "You don't have access to this data")));
    assert!(
        pairs
            .iter()
            .any(|[_, text]| text.starts_with("A list of records was left out"))
    );
    assert_eq!(
        pairs.last().unwrap(),
        &pair("Open the report", "https://example.com/t/reports/1")
    );
}

#[test]
fn a_long_text_is_cut_and_said() {
    let column = json!({"key": "a", "label": "A", "type": "text"});
    let rows = json!([{"id": "1", "cells": [{"value": "ä".repeat(40_000)}]}]);
    let mut book = read(vec![
        json!({"key": "a", "kind": "records", "status": "ok", "title": "A", "fields": [column], "rows": rows}),
    ]);
    assert_eq!(sheet(&mut book, "A")[1][0].to_string().chars().count(), LONGEST);
    assert!(
        sheet(&mut book, "About")
            .iter()
            .any(|row| row[1].to_string().contains("are cut"))
    );
}

#[test]
fn more_columns_than_a_sheet_is_refused() {
    let fields: Vec<Value> = (0..COLUMNS + 1)
        .map(|i| json!({"key": "a", "label": i.to_string(), "type": "text"}))
        .collect();
    let dataset = json!({"key": "a", "kind": "records", "status": "ok", "title": "A", "fields": fields, "rows": []});
    let refused = made(vec![dataset]).unwrap_err();
    assert!(
        matches!(refused, NotWritten::TooWide { columns, limit: COLUMNS } if columns == COLUMNS + 1),
        "{refused:?}"
    );
}

/// Excel shows `####` for a number or a time its column has no room for.
#[test]
fn a_column_has_room_for_its_numbers() {
    let money = json!({"amount": "-1148537.86", "currency": "EUR"});
    for (column, value, shown) in [
        (json!({"type": "money"}), money, "-1,148,537.86 EUR"),
        (
            json!({"type": "number", "format": {"kind": "unit", "unit": "kilometer"}}),
            json!("42458.05"),
            "42,458.05 km",
        ),
        (json!({"type": "number"}), json!("1234567"), "1,234,567"),
        (
            json!({"type": "datetime"}),
            json!("2026-03-31T10:00:00Z"),
            "2026-03-31 12:00:00",
        ),
        (json!({"type": "date"}), json!("2026-03-31"), "2026-03-31"),
    ] {
        let mut field = column;
        (field["key"], field["label"]) = (json!("a"), json!("A"));
        let dataset = json!({"key": "a", "kind": "records", "status": "ok", "title": "A", "fields": [field],
            "rows": [{"id": "1", "cells": [{"value": value}]}]});
        let sheet = part(&made(vec![dataset]).unwrap(), "xl/worksheets/sheet1.xml");
        let (_, width) = sheet.split_once(" width=\"").unwrap();
        let width: f64 = width.split_once('"').unwrap().0.parse().unwrap();
        let least = f64::from(u32::try_from(shown.len()).unwrap());
        assert!(width >= least, "{shown}: {width}");
        assert!(width < least * 1.5 + 2.0, "{shown}: {width}");
    }
}
