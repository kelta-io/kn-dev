//! A finished dataset (`report-result.v1`) as the workbook and the CSV read it: its keys, its
//! figures and what each of them is.

use serde_json::Value;

/// A list of `value`'s, empty when there is none.
pub(crate) fn list<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    value[name].as_array().map_or(&[], Vec::as_slice)
}

pub(crate) fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_default()
}

/// What a value is, whatever language it is read in.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Kind {
    /// A decimal as text.
    Number(String),
    /// An amount and its currency.
    Money(String, String),
    /// A day.
    Day(jiff::civil::Date),
    /// A month, by its first day.
    Month(jiff::civil::Date),
    /// An instant.
    Time(jiff::Timestamp),
    /// Nothing: no value, or no such cell.
    Nothing,
    /// Everything else, as its words.
    Words,
}

/// What a figure of `column` is.
pub(crate) fn datum(column: &Value, datum: &Value) -> Kind {
    if let (Some(amount), Some(currency)) = (datum["amount"].as_str(), datum["currency"].as_str()) {
        return Kind::Money(amount.to_owned(), currency.to_owned());
    }
    let Some(text) = datum.as_str() else {
        return if datum.is_null() { Kind::Nothing } else { Kind::Words };
    };
    let day = || text.parse::<jiff::civil::Date>().ok();
    match column["type"].as_str() {
        Some("number" | "money") if text.parse::<f64>().is_ok_and(f64::is_finite) => Kind::Number(text.to_owned()),
        Some("date") => day().map_or(Kind::Words, Kind::Day),
        Some("datetime") => text
            .parse::<jiff::Timestamp>()
            .map_or_else(|_| day().map_or(Kind::Words, Kind::Day), Kind::Time),
        _ => Kind::Words,
    }
}

/// What a group's key, or a record's field, of `column` is. A period coarser than a day keeps
/// its words, but a month, which Excel can write as one.
pub(crate) fn key(column: &Value, key: &Value) -> Kind {
    if key["state"] == "noAccess" {
        return Kind::Words;
    }
    let found = datum(column, &key["value"]);
    match (&found, column["bucket"].as_str()) {
        (Kind::Nothing, _) => Kind::Nothing,
        _ if column["bucket"].is_object() || key["to"].is_string() => Kind::Words,
        (Kind::Day(_), None | Some("day")) | (Kind::Time(_), None | Some("hour" | "minute")) => found,
        (Kind::Day(day), Some("month")) => Kind::Month(*day),
        (Kind::Number(_) | Kind::Money(..), None) if key["label"].is_null() => found,
        _ => Kind::Words,
    }
}

/// Whether a member of `rows` or `columns` stands for records of its own: a group, or the rest
/// under "Other". Totals and subtotals count them a second time.
pub(crate) fn is_own(member: &Value) -> bool {
    matches!(member["kind"].as_str(), Some("group" | "other"))
}
