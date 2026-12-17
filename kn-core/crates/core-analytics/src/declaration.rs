//! The `analytics-schemas` item's `views` and `policy`, parsed from the stored JSON (kn-dev spec
//! p10/17 R1-R3, R8, R9). Parsing is strict: an unknown member is a problem, so a declaration says
//! exactly what it publishes.

use kn_db::analytics::TruncatePart;
use serde_json::{Map, Value};

/// One problem with a declaration: a JSON pointer under `/data/attributes`, a constraint code
/// (`columnNotExtractable`, `reservedColumn`, ...), a message that names no value, and a `reason`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// `/views/0/columns/1`, relative to the attributes.
    pub pointer: String,
    /// The constraint code.
    pub code: &'static str,
    /// The message.
    pub message: String,
    /// `meta.reason` of `columnNotExtractable`.
    pub reason: Option<&'static str>,
}

impl Problem {
    /// A problem.
    pub fn new(pointer: impl Into<String>, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            pointer: pointer.into(),
            code,
            message: message.into(),
            reason: None,
        }
    }

    /// With a reason.
    pub fn because(mut self, reason: &'static str) -> Self {
        self.reason = Some(reason);
        self
    }
}

/// `exclude` or `allow` (R9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// A classified column that is not redacted is refused.
    Exclude,
    /// Allowed, if the tenant switch is on too.
    Allow,
}

/// The declaration's `policy` (R9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    /// `pii`.
    pub pii: Mode,
    /// `sensitive`.
    pub sensitive: Mode,
    /// JSON columns allowed.
    pub allow_json: bool,
    /// R16's exit markers.
    pub filter_exit_markers: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            pii: Mode::Exclude,
            sensitive: Mode::Exclude,
            allow_json: false,
            filter_exit_markers: false,
        }
    }
}

/// A column's redaction (R8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Redaction {
    /// As stored.
    None,
    /// Always null.
    Null,
    /// Mask all but the ends.
    Mask {
        /// Kept at the start.
        keep_left: u32,
        /// Kept at the end.
        keep_right: u32,
    },
    /// A date to a part.
    Truncate(TruncatePart),
    /// A number to a multiple.
    Bucket(i64),
    /// The keyed pseudonym (R10).
    Hash,
}

impl Redaction {
    /// Whether the value is withheld or reduced (everything but `none`).
    pub fn is_redacted(self) -> bool {
        self != Redaction::None
    }

    /// The text of `_columns.redaction`.
    pub fn label(self) -> String {
        match self {
            Redaction::None => "none".into(),
            Redaction::Null => "null".into(),
            Redaction::Mask { keep_left, keep_right } => format!("mask({keep_left},{keep_right})"),
            Redaction::Truncate(part) => format!("truncate({})", part_name(part)),
            Redaction::Bucket(width) => format!("bucket({width})"),
            Redaction::Hash => "hash".into(),
        }
    }

    /// The stored JSON form.
    pub fn to_json(self) -> Value {
        match self {
            Redaction::None => Value::from("none"),
            Redaction::Null => Value::from("null"),
            Redaction::Hash => Value::from("hash"),
            Redaction::Mask { keep_left, keep_right } => {
                serde_json::json!({"mask": {"keepLeft": keep_left, "keepRight": keep_right}})
            }
            Redaction::Truncate(part) => serde_json::json!({"truncate": part_name(part)}),
            Redaction::Bucket(width) => serde_json::json!({"bucket": width}),
        }
    }
}

fn part_name(part: TruncatePart) -> &'static str {
    match part {
        TruncatePart::Year => "year",
        TruncatePart::Quarter => "quarter",
        TruncatePart::Month => "month",
        TruncatePart::Day => "day",
    }
}

/// One column of a view (R3).
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    /// The explicit published name; defaults to the field's column.
    pub name: Option<String>,
    /// The field (or system column) named.
    pub field: String,
    /// A narrowing type, if the item states one.
    pub ty: Option<String>,
    /// The description (required, at most 500).
    pub description: String,
    /// A classification the item states; it must match the field's.
    pub classification: Option<String>,
    /// The redaction.
    pub redaction: Redaction,
}

/// One view (R2).
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    /// The view's name.
    pub name: String,
    /// The collection.
    pub collection: String,
    /// The description.
    pub description: String,
    /// The columns.
    pub columns: Vec<Column>,
    /// The record query grammar's filter tree (R11).
    pub filter: Option<Value>,
}

/// A declaration's `views` and `policy`.
#[derive(Clone, Debug, PartialEq)]
pub struct Declaration {
    /// The views.
    pub views: Vec<View>,
    /// The policy.
    pub policy: Policy,
}

fn text<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    map.get(key).and_then(Value::as_str)
}

fn unknown(map: &Map<String, Value>, allowed: &[&str], pointer: &str, problems: &mut Vec<Problem>) {
    for key in map.keys().filter(|k| !allowed.contains(&k.as_str())) {
        problems.push(Problem::new(
            format!("{pointer}/{key}"),
            "analyticsDeclaration",
            "an unknown member",
        ));
    }
}

fn parse_mode(map: &Map<String, Value>, key: &str, problems: &mut Vec<Problem>) -> Mode {
    match map.get(key) {
        None => Mode::Exclude,
        Some(Value::String(s)) if s == "exclude" => Mode::Exclude,
        Some(Value::String(s)) if s == "allow" => Mode::Allow,
        Some(_) => {
            problems.push(Problem::new(
                format!("/policy/{key}"),
                "analyticsDeclaration",
                "must be exclude or allow",
            ));
            Mode::Exclude
        }
    }
}

/// The policy (R9) from its stored JSON.
pub fn parse_policy(value: &Value, problems: &mut Vec<Problem>) -> Policy {
    let Some(map) = value.as_object() else {
        if !value.is_null() {
            problems.push(Problem::new("/policy", "analyticsDeclaration", "must be an object"));
        }
        return Policy::default();
    };
    unknown(
        map,
        &["pii", "sensitive", "allowJson", "filterExitMarkers"],
        "/policy",
        problems,
    );
    let flag = |key: &str, problems: &mut Vec<Problem>| match map.get(key) {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            problems.push(Problem::new(
                format!("/policy/{key}"),
                "analyticsDeclaration",
                "must be a boolean",
            ));
            false
        }
    };
    Policy {
        pii: parse_mode(map, "pii", problems),
        sensitive: parse_mode(map, "sensitive", problems),
        allow_json: flag("allowJson", problems),
        filter_exit_markers: flag("filterExitMarkers", problems),
    }
}

fn parse_redaction(value: Option<&Value>, pointer: &str, problems: &mut Vec<Problem>) -> Redaction {
    let bad = |problems: &mut Vec<Problem>, message: &str| {
        problems.push(Problem::new(pointer, "analyticsDeclaration", message));
        Redaction::None
    };
    match value {
        None => Redaction::None,
        Some(Value::String(s)) => match s.as_str() {
            "none" => Redaction::None,
            "null" => Redaction::Null,
            "hash" => Redaction::Hash,
            _ => bad(problems, "an unknown redaction"),
        },
        Some(Value::Object(map)) if map.len() == 1 => {
            let (key, value) = map.iter().next().map_or(("", &Value::Null), |(k, v)| (k.as_str(), v));
            match (key, value) {
                ("mask", Value::Object(m)) => {
                    let n = |k: &str| m.get(k).and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok());
                    match (n("keepLeft"), n("keepRight")) {
                        (Some(keep_left), Some(keep_right)) if m.len() == 2 => {
                            Redaction::Mask { keep_left, keep_right }
                        }
                        _ => bad(problems, "mask needs keepLeft and keepRight"),
                    }
                }
                ("truncate", Value::String(part)) => match part.as_str() {
                    "year" => Redaction::Truncate(TruncatePart::Year),
                    "quarter" => Redaction::Truncate(TruncatePart::Quarter),
                    "month" => Redaction::Truncate(TruncatePart::Month),
                    "day" => Redaction::Truncate(TruncatePart::Day),
                    _ => bad(problems, "truncate to year, quarter, month or day"),
                },
                ("bucket", Value::Number(n)) => match n.as_i64().filter(|w| *w > 0) {
                    Some(width) => Redaction::Bucket(width),
                    None => bad(problems, "a bucket width is a positive integer"),
                },
                _ => bad(problems, "an unknown redaction"),
            }
        }
        Some(_) => bad(problems, "an unknown redaction"),
    }
}

fn parse_column(value: &Value, pointer: &str, problems: &mut Vec<Problem>) -> Option<Column> {
    let Some(map) = value.as_object() else {
        problems.push(Problem::new(pointer, "analyticsDeclaration", "a column is an object"));
        return None;
    };
    unknown(
        map,
        &["name", "field", "type", "description", "classification", "redaction"],
        pointer,
        problems,
    );
    let Some(field) = text(map, "field").filter(|f| !f.is_empty()) else {
        problems.push(Problem::new(
            format!("{pointer}/field"),
            "analyticsDeclaration",
            "a column names a field",
        ));
        return None;
    };
    let description = text(map, "description").unwrap_or_default();
    if description.is_empty() || description.chars().count() > 500 {
        problems.push(Problem::new(
            format!("{pointer}/description"),
            "analyticsDeclaration",
            "a description of 1 to 500 characters is required",
        ));
    }
    Some(Column {
        name: text(map, "name").map(str::to_owned),
        field: field.to_owned(),
        ty: text(map, "type").map(str::to_owned),
        description: description.to_owned(),
        classification: text(map, "classification").map(str::to_owned),
        redaction: parse_redaction(map.get("redaction"), &format!("{pointer}/redaction"), problems),
    })
}

fn view_name_ok(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Parses `views` and `policy` (R1-R3). Every problem is collected.
pub fn parse(views: &Value, policy: &Value) -> Result<Declaration, Vec<Problem>> {
    let mut problems = Vec::new();
    let policy = parse_policy(policy, &mut problems);
    let mut out = Vec::new();
    let Some(list) = views.as_array() else {
        problems.push(Problem::new("/views", "analyticsDeclaration", "views is a list"));
        return Err(problems);
    };
    let mut names = std::collections::BTreeSet::new();
    for (i, view) in list.iter().enumerate() {
        let pointer = format!("/views/{i}");
        let Some(map) = view.as_object() else {
            problems.push(Problem::new(&pointer, "analyticsDeclaration", "a view is an object"));
            continue;
        };
        unknown(
            map,
            &[
                "name",
                "collection",
                "description",
                "columns",
                "filter",
                "changeTracking",
            ],
            &pointer,
            &mut problems,
        );
        let name = text(map, "name").unwrap_or_default();
        if !view_name_ok(name)
            || name.starts_with('_') && !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_lowercase())
        {
            problems.push(Problem::new(
                format!("{pointer}/name"),
                "analyticsDeclaration",
                "a view name matches ^[a-z][a-z0-9_]{0,62}$",
            ));
        } else if !names.insert(name.to_owned()) {
            problems.push(Problem::new(
                format!("{pointer}/name"),
                "analyticsDeclaration",
                "a view name is unique in the declaration",
            ));
        }
        if map.get("changeTracking").is_some_and(|v| v != &Value::Bool(true)) {
            problems.push(Problem::new(
                format!("{pointer}/changeTracking"),
                "analyticsDeclaration",
                "changeTracking is true: a view cannot opt out",
            ));
        }
        let collection = text(map, "collection").unwrap_or_default();
        if collection.is_empty() {
            problems.push(Problem::new(
                format!("{pointer}/collection"),
                "analyticsDeclaration",
                "a view names a collection",
            ));
        }
        let description = text(map, "description").unwrap_or_default();
        if description.chars().count() > 500 {
            problems.push(Problem::new(
                format!("{pointer}/description"),
                "analyticsDeclaration",
                "at most 500 characters",
            ));
        }
        let mut columns = Vec::new();
        match map.get("columns").and_then(Value::as_array) {
            Some(cols) if !cols.is_empty() => {
                for (j, column) in cols.iter().enumerate() {
                    if let Some(c) = parse_column(column, &format!("{pointer}/columns/{j}"), &mut problems) {
                        columns.push(c);
                    }
                }
            }
            _ => problems.push(Problem::new(
                format!("{pointer}/columns"),
                "analyticsDeclaration",
                "a view lists at least one column",
            )),
        }
        out.push(View {
            name: name.to_owned(),
            collection: collection.to_owned(),
            description: description.to_owned(),
            columns,
            filter: map.get("filter").filter(|f| !f.is_null()).cloned(),
        });
    }
    if problems.is_empty() {
        Ok(Declaration { views: out, policy })
    } else {
        Err(problems)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    /// Spec p10/17 R8: the closed list of redactions parses, nothing else does.
    #[test]
    fn redactions_parse_and_unknown_ones_do_not() {
        let col = |r: Value| {
            json!([{"name": "v", "collection": "c", "description": "d", "changeTracking": true,
                    "columns": [{"field": "f", "description": "d", "redaction": r}]}])
        };
        for (value, expected) in [
            (json!("none"), Redaction::None),
            (json!("null"), Redaction::Null),
            (json!("hash"), Redaction::Hash),
            (
                json!({"mask": {"keepLeft": 1, "keepRight": 4}}),
                Redaction::Mask {
                    keep_left: 1,
                    keep_right: 4,
                },
            ),
            (json!({"truncate": "month"}), Redaction::Truncate(TruncatePart::Month)),
            (json!({"bucket": 100}), Redaction::Bucket(100)),
        ] {
            let parsed = parse(&col(value), &Value::Null).unwrap();
            assert_eq!(parsed.views[0].columns[0].redaction, expected);
        }
        for bad in [
            json!("erase"),
            json!({"bucket": 0}),
            json!({"mask": {"keepLeft": 1}}),
            json!({"truncate": "hour"}),
            json!(3),
        ] {
            assert!(parse(&col(bad), &Value::Null).is_err());
        }
    }

    /// Spec p10/17 R1, R2, R9: unknown members, repeated view names and a missing description are
    /// refused; the policy defaults to exclude.
    #[test]
    fn shape_is_strict() {
        let ok = json!([{"name": "orders", "collection": "order", "description": "d",
                         "columns": [{"field": "total", "description": "the total"}]}]);
        let parsed = parse(&ok, &json!({})).unwrap();
        assert_eq!(parsed.policy, Policy::default());
        let twice = json!([ok[0].clone(), ok[0].clone()]);
        assert!(
            parse(&twice, &Value::Null)
                .unwrap_err()
                .iter()
                .any(|p| p.pointer == "/views/1/name")
        );
        let extra = json!([{"name": "orders", "collection": "order", "sql": "select 1",
                            "columns": [{"field": "total", "description": "d"}]}]);
        assert!(
            parse(&extra, &Value::Null)
                .unwrap_err()
                .iter()
                .any(|p| p.pointer == "/views/0/sql")
        );
        let blank = json!([{"name": "orders", "collection": "order", "columns": [{"field": "total"}]}]);
        assert!(parse(&blank, &Value::Null).is_err());
        assert!(parse(&ok, &json!({"pii": "sometimes"})).is_err());
    }
}
