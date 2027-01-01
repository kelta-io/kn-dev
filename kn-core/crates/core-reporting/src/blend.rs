//! Datasets side by side (kn-dev spec p11/01 R15, R33). Each is totalled first; rows meet by the
//! value of their keys, so no record of one is ever joined to a record of another.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::access::{Facts, Kind};
use crate::calc::{self, Pass, Rules};
use crate::model::Totals;
use crate::plan::Table;
use crate::run::Outcome;
use crate::shape::{Axis, Grid, Heading, Name, Role, Slot};
use crate::sound::{Blend, What};

/// A group by its value: a bucket's place says nothing in another dataset.
fn shared(slot: &Slot, name: Option<&Name>) -> Slot {
    match (slot, name) {
        // Number ranges have the same edges on both sides; the first has no start.
        (Slot::Place(place), Some(name)) if name.to.is_some() => Slot::Place(*place),
        (Slot::NoAccess | Slot::Empty, _) => slot.clone(),
        (_, Some(name)) => Slot::Raw(match &name.value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        }),
        (slot, None) => slot.clone(),
    }
}

/// For each of the `depth` row keys of member `first`, its place among each member's keys.
pub(crate) fn places(blend: &Blend, first: usize, depth: usize) -> Vec<&Vec<usize>> {
    (0..depth)
        .filter_map(|key| blend.on.iter().find(|on| on.get(first) == Some(&key)))
        .collect()
}

/// The blend of finished members.
pub(crate) fn blend(blend: &Blend, outcomes: &[Option<Outcome>], facts: &Facts) -> Outcome {
    let mut members: Vec<Option<&Table>> = Vec::new();
    for (place, closed) in blend.of.iter().zip(&blend.closed) {
        members.push(match outcomes.get(*place).and_then(Option::as_ref) {
            _ if *closed => None,
            Some(Outcome::Table(table)) => Some(table),
            // Half a comparison looks whole, so a member that did not finish stops the blend.
            Some(Outcome::TimedOut) | None => return Outcome::TimedOut,
            Some(Outcome::TooLarge(limit)) => return Outcome::TooLarge(*limit),
            Some(_) => None,
        });
    }
    let Some(first) = members.iter().position(Option::is_some) else {
        return Outcome::NoAccess;
    };
    let Some(head) = members[first] else {
        return Outcome::NoAccess;
    };
    let depth = head.grid.rows.headings.len();
    let places = places(blend, first, depth);

    let mut headings: Vec<Heading> = head
        .grid
        .rows
        .headings
        .iter()
        .map(|heading| Heading {
            names: BTreeMap::new(),
            seen: Vec::new(),
            ..heading.clone()
        })
        .collect();
    // Buckets go by time and ranges by size; any other key in the order it was first met.
    let by_value: Vec<bool> = head
        .grid
        .rows
        .headings
        .iter()
        .zip(&head.row_keys)
        .map(|(_, key)| key.get("bucket").is_some())
        .collect();
    let mut rows: Vec<BTreeMap<Vec<Slot>, usize>> = vec![BTreeMap::new(); members.len()];
    let mut paths = Vec::new();
    for (j, member) in members.iter().enumerate() {
        let Some(table) = member else { continue };
        for (row, line) in table.grid.rows.lines.iter().enumerate() {
            if line.role != Role::Group {
                continue;
            }
            let mut path = Vec::with_capacity(depth);
            for (level, on) in places.iter().enumerate() {
                let from = &table.grid.rows.headings[on[j]];
                let slot = &line.path[on[j]];
                let name = from.names.get(slot);
                let slot = shared(slot, name);
                if let Some(name) = name {
                    headings[level]
                        .names
                        .entry(slot.clone())
                        .or_insert_with(|| name.clone());
                }
                path.push(slot);
            }
            if j == first || !blend.first_only {
                for (level, slot) in path.iter().enumerate() {
                    if !by_value[level] && !headings[level].seen.contains(slot) {
                        headings[level].seen.push(slot.clone());
                    }
                }
                paths.push(path.clone());
            }
            rows[j].insert(path, row);
        }
    }
    for (heading, by_value) in headings.iter_mut().zip(&by_value) {
        if *by_value && heading.kind == Kind::Date {
            // Dates order as text already.
            heading.seen.clear();
        }
    }
    let mut grid = Grid::new(
        Axis::new(headings, paths),
        Axis::new(Vec::new(), []),
        blend.values.len(),
    );
    for row in 0..grid.rows.lines.len() {
        let line = grid.rows.lines[row].clone();
        for (place, value) in blend.values.iter().enumerate() {
            let What::From(j, name) = &value.what else { continue };
            let Some(table) = members[*j] else { continue };
            let from = match line.role {
                Role::Group => rows[*j].get(&line.path).copied(),
                Role::Total => table.grid.rows.total(),
                _ => None,
            };
            let of = table.values.iter().position(|v| v.shown.key == *name);
            if let (Some(from), Some(of), Some(column)) = (from, of, table.grid.columns.total()) {
                grid.cells[row][0][place] = table.grid.cells[from][column][of].clone();
            }
        }
    }
    let live = || members.iter().flatten();
    let mut currencies = BTreeMap::new();
    live().for_each(|table| currencies.extend(table.currencies.clone()));
    let rules = Rules::new(facts, currencies);
    let compared = live().any(|table| table.compared);
    grid.arrange(&|_| Vec::new(), &|_| Vec::new());
    calc::fill(&mut grid, &blend.values, &rules, Pass::Final, compared);
    Outcome::Table(Box::new(Table {
        row_keys: head.row_keys.clone(),
        column_keys: Vec::new(),
        values: blend.values.clone(),
        grid,
        totals: Totals {
            // A total beside a member that shows none would be a number the author did not ask for.
            rows: live().all(|table| table.totals.rows),
            columns: false,
            subtotals: false,
        },
        hidden: blend.hidden,
        limited: live().any(|table| table.limited),
        left_out: live().any(|table| table.left_out),
        covers_all: live().any(|table| table.covers_all) && live().all(|table| table.totals.rows),
        more: live().any(|table| table.more),
        compared,
        currencies: BTreeMap::new(),
        source: None,
    }))
}

#[cfg(test)]
mod tests;
