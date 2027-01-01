//! What a flow gets of a report (kn-dev spec p11/07 R15, R16): each dataset's total and its groups
//! with their values by key, numbers as numbers, so a flow can branch on a figure. **Security path.**

use std::collections::{BTreeMap, BTreeSet};

use core_metadata::related;
use core_model::Collection;
use serde_json::{Map, Value, json};

use crate::access::Facts;
use crate::datum::Datum;
use crate::params;
use crate::plan::Table;
use crate::run::{self, Outcome, Reads, RunError};
use crate::shape::{Axis, Line, Role};
use crate::sound::{Body, Sound};

/// Why a flow gets no answer: a figure that is missing must never read like one that is zero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Halt {
    /// A field or a collection the reader cannot read decides what the dataset holds.
    Refused(String),
    /// The dataset has more groups than this.
    TooLarge(String, u64),
    /// The run's time ended first.
    TimedOut,
}

/// The collections whose fields `definition` reads (R16): its data sets', the ones a path goes
/// through, and its metrics'. `of` is the collection of a name and `metric` the collection of a
/// metric's; a path that names none of them reads nothing.
pub fn collections<'c>(
    definition: &Value,
    of: &dyn Fn(&str) -> Option<&'c Collection>,
    metric: &dyn Fn(&str) -> Option<String>,
) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = crate::ask::collections(definition).into_iter().collect();
    for (root, path) in crate::ask::names(definition) {
        let mut at = root;
        let mut steps = path.split('.').peekable();
        while let Some(step) = steps.next() {
            let Some(target) = of(&at).and_then(|c| c.field(step)).and_then(related::link) else {
                break;
            };
            // A path that ends at a reference has its id, and nothing of the record.
            if steps.peek().is_none() {
                break;
            }
            target.clone_into(&mut at);
            out.insert(at.clone());
        }
    }
    let datasets = definition["datasets"].as_array().into_iter().flatten();
    let values = datasets.flat_map(|dataset| dataset["values"].as_array().into_iter().flatten());
    out.extend(values.filter_map(|value| metric(value["metric"].as_str()?)));
    out
}

/// Who may be named in an answer: whether the labels of a collection's records may stand in it.
pub type Names<'a> = &'a (dyn Fn(&str) -> bool + Sync);

/// Runs the datasets `asked` names, every one for `None`, and answers `{ranAt, datasets}` with at
/// most `most` groups of each. A list of records is named and not read.
pub async fn answer<R: Reads>(
    sound: &Sound,
    given: &Map<String, Value>,
    asked: Option<&[String]>,
    facts: &Facts,
    reads: &mut R,
    most: usize,
    names: Names<'_>,
) -> Result<Result<Value, Halt>, RunError<R::Error>> {
    let values = params::chosen(&sound.parameters, given).map_err(RunError::Parameters)?;
    let (lists, tables) = run::printed(sound, asked)?
        .into_iter()
        .partition::<BTreeSet<usize>, _>(|place| matches!(sound.datasets[*place].body, Body::Records(_)));
    let (outcomes, timed_out) = run::outcomes(sound, &tables, &values, facts, reads).await?;
    if timed_out {
        return Ok(Err(Halt::TimedOut));
    }
    // A blend prints what it can of its members; here each of them has to be whole.
    for (dataset, outcome) in sound.datasets.iter().zip(&outcomes) {
        let key = || dataset.key.clone();
        match outcome {
            None | Some(Outcome::Table(_) | Outcome::List(_)) => {}
            Some(Outcome::Refused | Outcome::NoAccess) => return Ok(Err(Halt::Refused(key()))),
            Some(Outcome::TooLarge(limit)) => return Ok(Err(Halt::TooLarge(key(), *limit))),
            Some(Outcome::TimedOut) => return Ok(Err(Halt::TimedOut)),
        }
    }
    let mut datasets = Map::new();
    for place in &lists {
        datasets.insert(sound.datasets[*place].key.clone(), json!({"status": "notReturned"}));
    }
    for place in &tables {
        if let Some(Outcome::Table(table)) = &outcomes[*place] {
            datasets.insert(sound.datasets[*place].key.clone(), written(table, most, names));
        }
    }
    Ok(Ok(json!({"ranAt": facts.clock.now.to_string(), "datasets": datasets})))
}

/// A number as a number, and an amount with its number beside the text that is exact.
fn figure(datum: Option<&Datum>) -> Value {
    let number = |text: String| serde_json::from_str::<serde_json::Number>(&text).map_or(Value::Null, Value::Number);
    match datum {
        None => Value::Null,
        Some(Datum::Number(value)) => number(value.normalize().to_string()),
        Some(Datum::Money(amount, currency)) => json!({
            "amount": amount.to_string(),
            "currency": currency,
            "number": number(amount.normalize().to_string()),
        }),
        Some(Datum::Other(value)) => value.clone(),
    }
}

/// The values of one cell by key, the comparison's for `before`.
fn cell(table: &Table, row: usize, column: usize, before: bool) -> Value {
    let pairs = table.values.iter().zip(&table.grid.cells[row][column]);
    Value::Object(
        pairs
            .map(|(value, pair)| (value.shown.key.clone(), figure(pair.get(before))))
            .collect(),
    )
}

/// Puts the keys of `line` into `keys`, and their labels into `labels`.
fn named(
    (axis, columns): (&Axis, &[Value]),
    line: &Line,
    names: Names<'_>,
    keys: &mut Map<String, Value>,
    labels: &mut Map<String, Value>,
) {
    for ((slot, heading), column) in line.path.iter().zip(&axis.headings).zip(columns) {
        let key = column["key"].as_str().unwrap_or_default();
        let written = heading.json(slot);
        // Related records the reader cannot open stay told apart from no value.
        keys.insert(key.to_owned(), written.get("value").unwrap_or(&written).clone());
        let may = column["collection"].as_str().is_none_or(names);
        if let Some(label) = written.get("label").filter(|_| may) {
            labels.insert(key.to_owned(), label.clone());
        }
    }
}

fn written(table: &Table, most: usize, names: Names<'_>) -> Value {
    let grid = &table.grid;
    let places = |axis: &Axis| -> Vec<usize> {
        let is_group = |place: &usize| axis.headings.is_empty() || axis.lines[*place].role == Role::Group;
        (0..axis.lines.len()).filter(is_group).collect()
    };
    let (rows, columns) = (places(&grid.rows), places(&grid.columns));
    let mut out = Map::from_iter([("status".to_owned(), json!("ok"))]);
    if let (Some(row), Some(column)) = (grid.rows.total(), grid.columns.total()) {
        out.insert("total".into(), cell(table, row, column, false));
        if table.compared {
            out.insert("previousTotal".into(), cell(table, row, column, true));
        }
    }
    let mut groups = Vec::new();
    // A dataset with no keys is its total.
    let all = if grid.rows.headings.is_empty() && grid.columns.headings.is_empty() {
        0
    } else {
        rows.len() * columns.len()
    };
    for (row, column) in rows
        .iter()
        .flat_map(|row| columns.iter().map(move |column| (*row, *column)))
        .take(all.min(most))
    {
        let (mut keys, mut labels) = (Map::new(), Map::new());
        for (axis, columns, place) in [
            (&grid.rows, &table.row_keys, row),
            (&grid.columns, &table.column_keys, column),
        ] {
            named(
                (axis, columns.as_slice()),
                &axis.lines[place],
                names,
                &mut keys,
                &mut labels,
            );
        }
        let mut group = BTreeMap::from([
            ("keys", Value::Object(keys)),
            ("labels", Value::Object(labels)),
            ("values", cell(table, row, column, false)),
        ]);
        if table.compared {
            group.insert("previous", cell(table, row, column, true));
        }
        groups.push(json!(group));
    }
    out.insert("more".into(), json!(table.more || all > groups.len()));
    out.insert("groups".into(), json!(groups));
    out.insert("hidden".into(), run::hidden(table.hidden));
    Value::Object(out)
}

#[cfg(test)]
mod tests;
