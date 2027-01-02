//! A report as a file (kn-dev spec p11/05), the pure part. kn-core runs the report as its person
//! and keeps the bytes; this crate says what is in them: the page on paper as the shared UI core
//! draws it (R3), the workbook (R10, R11), the CSV (R12), their names and what was left out.

mod chart;
mod csv;
mod data;
mod message;
mod name;
mod page;
mod paper;
mod svg;
mod xlsx;

pub use csv::csv;
pub use kn_ui_core::ReportWords;
pub use kn_ui_core::report_address_text as address_text;
pub use kn_value_format::Glyphs;
pub use message::Figure;
pub use name::file_name;
pub use page::{Given, Page, Summary, say};
pub use paper::Sheet;
pub use xlsx::{About, NotWritten, workbook};

use std::sync::LazyLock;

use serde_json::{Map, Value, json};

const CATALOG: &str = include_str!("../view-runtime/compiled.json");
const MESSAGES: &str = include_str!("../view-runtime/messages.json");

/// The blocks' descriptors, compiled: what the shell draws its pages with.
pub fn catalog() -> &'static Value {
    static READ: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(CATALOG).unwrap_or_default());
    &READ
}

/// The blocks' own messages with `own` over them.
pub fn messages(own: Map<String, Value>) -> Value {
    static READ: LazyLock<Map<String, Value>> = LazyLock::new(|| serde_json::from_str(MESSAGES).unwrap_or_default());
    let mut all = READ.clone();
    all.extend(own);
    Value::Object(all)
}

/// The instant `at` in words, with the short name of its zone.
pub fn moment(words: &dyn kn_ui_core::Locale, at: jiff::Timestamp, time_zone: &str) -> String {
    let text = words.format(&json!({"kind": "datetime", "value": at.to_string(), "timeZone": time_zone}));
    let zone = kn_value_format::time_zone(time_zone).unwrap_or(jiff::tz::TimeZone::UTC);
    format!("{text} {}", at.to_zoned(zone).strftime("%Z"))
}

#[cfg(test)]
mod samples;
