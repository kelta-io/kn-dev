//! "Report on this list" (kn-dev spec p11/07 R12, R13): a list's filters, grouping and columns as
//! the definition of a new report (kn-protocol `reporting/report.v1`), and in words what of the
//! list a report does not hold. The reader sees those words before the builder opens: a report with
//! a silently lost filter is wrong.

use serde_json::{Map, Value};

use crate::controller::Env;
use crate::display::message;
use crate::fields::{
    FieldTypes, collection_label, field_label, field_named, is_sortable, money_rule, name_of,
    renderer_of,
};
use crate::json::{object, str_of};
use crate::record_view::stage_field_of;

/// What `report.v1` holds: fields of a data set of records, conditions of a filter, values of one
/// condition, levels of a sort.
const FIELDS: usize = 30;
const CONDITIONS: usize = 50;
const VALUES: usize = 200;
const LEVELS: usize = 5;
/// How many of the shown number columns are added up.
const SUMS: usize = 3;
/// What is added up. A whole number is as often a version, a year or a rank as an amount, and nothing
/// in its field says which, so it is listed and the person adds the sums that mean something.
const NUMBER: &str = "number";
/// Amounts: added up when the field has one currency. Otherwise a report does so only once it is
/// split by currency.
const MONEY: &str = "money";
/// Kinds no report splits its rows by.
const WHOLE: [&str; 3] = [MONEY, "json", "rich_text"];
/// A branch of a tree: a report has no such filter.
const WALKS: [&str; 2] = ["ancestorsOf", "descendantOf"];

/// What a list shows now.
pub(crate) struct Listed {
    /// `{field, op, value}`: the fixed filters and the reader's, relative values as written.
    pub(crate) conditions: Vec<Value>,
    /// The columns, each its path and its field.
    pub(crate) columns: Vec<(String, Value)>,
    pub(crate) group: Option<String>,
    /// Each field, and whether it sorts downwards.
    pub(crate) sort: Vec<(String, bool)>,
    pub(crate) search: String,
    /// Whether rows are chosen by hand.
    pub(crate) picked: bool,
    /// Whether it shows one month of a calendar.
    pub(crate) month: bool,
}

/// The report's definition, and what of the list it leaves out.
pub(crate) fn report_from_list(
    list: &Listed,
    schema: &Value,
    types: &FieldTypes,
    env: &Env<'_>,
) -> (Value, Vec<String>) {
    let say = |key: &str, name: &str| {
        let key = format!("blocks.list.report.{key}");
        message(env, &key, &[("name", Value::from(name))])
    };
    let mut left_out = Vec::new();
    if !list.search.trim().is_empty() {
        left_out.push(say("search", list.search.trim()));
    }
    if list.picked {
        left_out.push(say("selection", ""));
    }
    if list.month {
        left_out.push(say("month", ""));
    }
    let mut conditions = Vec::new();
    for listed in &list.conditions {
        let name = str_of(listed, "field").unwrap_or_default();
        let field = field_named(schema, name);
        match condition(listed, field, types).filter(|_| conditions.len() < CONDITIONS) {
            Some(condition) => conditions.push(condition),
            None => {
                let label = field.map_or_else(|| name.to_owned(), field_label);
                left_out.push(say("filter", &label));
            }
        }
    }
    let mut columns: Vec<&(String, Value)> = Vec::new();
    for column in &list.columns {
        let (path, field) = column;
        let held = field["computed"] != Value::Bool(true)
            && is_path(path)
            // A column the server works out, and no field of the collection.
            && (path.contains('.') || path == "id" || field_named(schema, path).is_some());
        if held && columns.len() < FIELDS {
            columns.push(column);
        } else {
            left_out.push(say("column", &field_label(field)));
        }
    }

    let label = clipped(&collection_label(schema));
    let splits =
        |field: &&Value| is_sortable(Some(field)) && !WHOLE.contains(&renderer_of(field, types));
    let group = list
        .group
        .as_deref()
        .and_then(|name| field_named(schema, name))
        .filter(splits)
        .or_else(|| stage_field_of(schema).filter(splits));
    let filter = (!conditions.is_empty()).then(|| object([("all", Value::Array(conditions))]));
    let dataset = |key: &str, title: String| {
        let mut set = object([
            ("key", Value::from(key)),
            ("title", Value::from(clipped(&title))),
            ("collection", schema["name"].clone()),
        ]);
        if let Some(filter) = &filter {
            set["filter"] = filter.clone();
        }
        set
    };

    let title = group.map_or_else(
        || label.clone(),
        |field| {
            let by = ("field", Value::from(field_label(field)));
            let name = ("name", Value::from(label.as_str()));
            message(env, "blocks.list.report.by", &[name, by])
        },
    );
    let mut groups = dataset("main", title);
    if let Some(field) = group {
        let mut row = object([
            ("key", Value::from("group")),
            ("field", Value::from(name_of(field))),
        ]);
        if renderer_of(field, types) == "datetime" {
            row["bucket"] = Value::from("day");
        }
        groups["rows"] = Value::Array(vec![row]);
    }
    let mut values = vec![object([
        ("key", Value::from("count")),
        ("fn", Value::from("count")),
        ("label", Value::from(label.as_str())),
    ])];
    let numbers = columns
        .iter()
        .filter(|(_, field)| match renderer_of(field, types) {
            MONEY => money_rule(field).fixed.is_some(),
            renderer => renderer == NUMBER,
        });
    for (at, (path, _)) in numbers.take(SUMS).enumerate() {
        values.push(object([
            ("key", Value::from(format!("sum{}", at + 1))),
            ("fn", Value::from("sum")),
            ("field", Value::from(path.as_str())),
        ]));
    }
    for (_, field) in &columns {
        if renderer_of(field, types) == MONEY && money_rule(field).fixed.is_none() {
            left_out.push(say("money", &field_label(field)));
        }
    }
    groups["values"] = Value::Array(values);
    let mut datasets = vec![groups];

    if !columns.is_empty() {
        let key = |at: usize| Value::from(format!("c{}", at + 1));
        let mut records = dataset("records", label.clone());
        records["kind"] = Value::from("records");
        records["fields"] = columns
            .iter()
            .enumerate()
            .map(|(at, (path, _))| {
                object([("key", key(at)), ("field", Value::from(path.as_str()))])
            })
            .collect();
        let sort: Vec<Value> = list
            .sort
            .iter()
            .filter_map(|(field, down)| {
                let at = columns.iter().position(|(path, _)| path == field)?;
                let dir = Value::from(if *down { "desc" } else { "asc" });
                Some(object([("by", key(at)), ("dir", dir)]))
            })
            .take(LEVELS)
            .collect();
        if !sort.is_empty() {
            records["sort"] = Value::Array(sort);
        }
        datasets.push(records);
    }
    let definition = object([
        ("schemaVersion", Value::from(1)),
        ("datasets", Value::Array(datasets)),
    ]);
    (definition, left_out)
}

/// A list's condition as a report's; `None` for one a report does not have.
fn condition(listed: &Value, field: Option<&Value>, types: &FieldTypes) -> Option<Value> {
    let (name, op) = (str_of(listed, "field")?, str_of(listed, "op")?);
    if WALKS.contains(&op) || !is_path(name) || field.is_some_and(|f| f["computed"] == true) {
        return None;
    }
    let yes_no = op == "isnull" || field.is_some_and(|f| renderer_of(f, types) == "checkbox");
    let one = |value: &Value| match value {
        Value::String(text) if yes_no => match text.as_str() {
            "true" => Some(Value::Bool(true)),
            "false" => Some(Value::Bool(false)),
            _ => None,
        },
        Value::String(_) | Value::Number(_) | Value::Bool(_) => Some(value.clone()),
        _ => None,
    };
    let value = match &listed["value"] {
        Value::Array(items) => {
            if items.is_empty() || items.len() > VALUES {
                return None;
            }
            Value::Array(items.iter().map(one).collect::<Option<_>>()?)
        }
        // A relative value stays relative: a report binds it at each run.
        value if crate::relative::is_tagged(value) => value.clone(),
        value => one(value)?,
    };
    Some(Value::Object(Map::from_iter([
        ("field".to_owned(), Value::from(name)),
        ("op".to_owned(), Value::from(op)),
        ("value".to_owned(), value),
    ])))
}

/// A path of `report.v1`: names joined by dots.
fn is_path(path: &str) -> bool {
    path.split('.').all(crate::query::is_name)
}

/// A title of `report.v1`.
fn clipped(text: &str) -> String {
    text.chars().take(255).collect()
}

#[cfg(test)]
#[path = "report_from_list_tests.rs"]
mod tests;
