//! What a builder gets beside a check (kn-dev spec p11/04 R12, R19, R21): the ways out of a problem
//! as edits of the definition, and the blocks each dataset has while nobody arranged them. The fixes
//! are data, `report-problems.json`'s `fixes` and `stops`; this file knows the few edits they are
//! made of and no problem.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};

use crate::check::Checked;
use crate::model;
use crate::problem::{Problem, filled, fixes};

/// The most row keys, and parts of a filter's list (`report.v1`).
const ROWS: usize = 4;
const PARTS: usize = 50;

/// `forBuilder`'s members of a check's answer, `reading` apart: that one has labels to read.
#[derive(Clone, Debug)]
pub struct Builder {
    /// The problems, each with its fixes.
    pub problems: Vec<Value>,
    /// What helps a dataset that stopped, by dataset and status.
    pub stops: Vec<Value>,
    /// Each dataset's automatic blocks.
    pub blocks: Map<String, Value>,
}

/// The builder's part of the answer to the check of `definition`. `currency` is the workspace's own.
pub fn builder(definition: &Value, checked: &Checked, currency: Option<&str>) -> Builder {
    let (read, _) = model::read(definition);
    let known = |problem: &Problem| {
        let own = problem.fixable.iter().map(|(name, value)| (*name, value.as_str()));
        own.chain(currency.map(|code| ("currency", code)))
            .map(|(name, value)| (name, value.to_owned()))
            .collect::<Vec<_>>()
    };
    let problems = checked
        .problems
        .iter()
        .map(|problem| {
            let mut out = problem.json();
            let made = made(
                definition,
                &problem.pointer,
                fixes("problems", problem.code),
                &known(problem),
            );
            if !made.is_empty() {
                out["fixes"] = Value::Array(made);
            }
            out
        })
        .collect();
    let mut stops = Vec::new();
    for dataset in &read.datasets {
        for status in ["tooLarge", "timedOut"] {
            let made = made(definition, &dataset.pointer, fixes("stops", status), &[]);
            if !made.is_empty() {
                stops.push(json!({"dataset": dataset.key, "status": status, "fixes": made}));
            }
        }
    }
    let blocks = checked
        .sound
        .as_ref()
        .map(|sound| crate::layout::automatic(&read, &sound.datasets))
        .unwrap_or_default();
    Builder {
        problems,
        stops,
        blocks,
    }
}

/// `fixes` for the dataset `pointer` is in, as RFC 6902 operations: one that lacks a name or does
/// not fit the definition is left out.
fn made(definition: &Value, pointer: &str, fixes: &[Value], names: &[(&str, String)]) -> Vec<Value> {
    let place = pointer
        .strip_prefix("/datasets/")
        .and_then(|rest| rest.split('/').next());
    let Some(at) = place.map(|place| format!("/datasets/{place}")) else {
        return Vec::new();
    };
    let Some(dataset) = definition.pointer(&at) else {
        return Vec::new();
    };
    let names: Vec<(&str, &str)> = names.iter().map(|(name, value)| (*name, value.as_str())).collect();
    fixes
        .iter()
        .filter_map(|fix| {
            let label = whole(fix.get("label")?, &names)?;
            let edits = fix.get("edits")?.as_array()?;
            let made: Option<Vec<Value>> = edits
                .iter()
                .map(|edit| {
                    let (name, value) = edit.as_object()?.iter().next()?;
                    operation(name, whole(value, &names)?, dataset, &at)
                })
                .collect();
            Some(json!({"label": label, "edits": made?}))
        })
        .collect()
}

/// `value` with its names filled in; `None` when one is not known.
fn whole(value: &Value, names: &[(&str, &str)]) -> Option<Value> {
    Some(match value {
        Value::String(text) => {
            let text = filled(text, names);
            if text.contains('{') {
                return None;
            }
            Value::String(text)
        }
        Value::Array(items) => Value::Array(items.iter().map(|item| whole(item, names)).collect::<Option<_>>()?),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(name, value)| Some((name.clone(), whole(value, names)?)))
                .collect::<Option<_>>()?,
        ),
        other => other.clone(),
    })
}

/// One edit of the closed set on `dataset`, which stands at `at`.
fn operation(name: &str, mut value: Value, dataset: &Value, at: &str) -> Option<Value> {
    let add = |path: String, value: Value| json!({"op": "add", "path": path, "value": value});
    let list = |name: &str| dataset.get(name).and_then(Value::as_array);
    let totals = dataset.get("kind").is_none_or(|kind| kind == "groups");
    match name {
        "addRow" => {
            let rows = list("rows");
            if !totals || rows.is_some_and(|rows| rows.len() >= ROWS) {
                return None;
            }
            let wanted = value.get("key")?.as_str()?.to_owned();
            value["key"] = json!(free(dataset, &wanted));
            Some(match rows {
                Some(_) => add(format!("{at}/rows/-"), value),
                None => add(format!("{at}/rows"), json!([value])),
            })
        }
        "addFilter" => Some(match dataset.get("filter") {
            None => add(format!("{at}/filter"), json!({"all": [value]})),
            Some(filter) => match filter.get("all").and_then(Value::as_array) {
                Some(parts) if parts.len() >= PARTS => return None,
                Some(_) => add(format!("{at}/filter/all/-"), value),
                None => json!({"op": "replace", "path": format!("{at}/filter"), "value": {"all": [filter, value]}}),
            },
        }),
        "setLimit" => {
            (totals && list("rows").is_some_and(|rows| !rows.is_empty())).then(|| add(format!("{at}/limit"), value))
        }
        _ => None,
    }
}

/// `wanted`, or the first `wanted2`, `wanted3`, … no key or value of `dataset` has.
pub(crate) fn free(dataset: &Value, wanted: &str) -> String {
    let taken: BTreeSet<&str> = ["rows", "columns", "values"]
        .iter()
        .filter_map(|name| dataset.get(name)?.as_array())
        .flatten()
        .filter_map(|entry| entry.get("key")?.as_str())
        .collect();
    std::iter::once(wanted.to_owned())
        .chain((2_u32..).map(|n| format!("{wanted}{n}")))
        .find(|key| !taken.contains(key.as_str()))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
