//! Calculations over a finished table (kn-dev spec p11/01 R12, R13). An empty operand, a division
//! by zero and two currencies give an empty cell, never a wrong one.

use std::collections::BTreeMap;

use core_catalogs::money::RoundingMode;
use core_formula::{Engine, Environment, Limits as FormulaLimits};
use rust_decimal::Decimal;
use serde_json::{Map, Value};

use crate::access::Facts;
use crate::datum::{self, Datum, money_over, rounded};
use crate::model::{Calc, Of};
use crate::shape::{Grid, Role, Slot};
use crate::sound::{self, Formula, ValueOf, What};

/// What a calculation reads beside the table.
#[derive(Clone, Debug)]
pub(crate) struct Rules {
    pub scale: u32,
    pub rounding: RoundingMode,
    /// `None` when the host's clock or zone is none the formula engine knows: formulas are empty.
    environment: Option<Environment>,
}

impl Rules {
    pub(crate) fn new(facts: &Facts, currencies: BTreeMap<String, u8>) -> Rules {
        Rules {
            scale: facts.limits.avg_scale,
            rounding: facts.limits.money_rounding,
            environment: Environment::new(&facts.clock.now.to_string(), &facts.clock.time_zone)
                .ok()
                .map(|environment| Environment {
                    currencies: Some(currencies),
                    ..environment
                }),
        }
    }
}

/// Which calculations to work out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pass {
    /// Those the order of the rows may follow.
    BeforeOrder,
    /// Every one, over the rows as printed.
    Final,
}

/// Works out the calculations of `values` in `grid`; with `compared` for the comparison's cells
/// too.
pub(crate) fn fill(grid: &mut Grid, values: &[ValueOf], rules: &Rules, pass: Pass, compared: bool) {
    let engine = Engine::default();
    for place in sound::in_order(values) {
        let What::Calc(formula) = &values[place].what else {
            continue;
        };
        if pass == Pass::BeforeOrder && sound::follows_order(values, place) {
            continue;
        }
        for before in [false, true] {
            if before && !compared {
                continue;
            }
            match formula {
                Formula::Expression(compiled, names) => {
                    let kind = values[place].shown.kind;
                    each(grid, place, before, |grid, row, column| {
                        let mut read = Map::new();
                        for (name, from) in names {
                            read.insert(name.clone(), grid.cells[row][column][*from].get(before)?.json());
                        }
                        let environment = rules.environment.as_ref()?;
                        let answer: Value = engine
                            .evaluate(compiled, &read, environment, FormulaLimits::default())
                            .ok()?;
                        Datum::read(&answer, kind, rules.scale)
                    });
                }
                Formula::Function(calc, from) => function(grid, place, *from, calc, rules, before),
            }
        }
    }
}

/// Sets value `place` of every cell.
fn each(grid: &mut Grid, place: usize, before: bool, value: impl Fn(&Grid, usize, usize) -> Option<Datum>) {
    for row in 0..grid.rows.lines.len() {
        for column in 0..grid.columns.lines.len() {
            let answer = value(grid, row, column);
            grid.cells[row][column][place].set(before, answer);
        }
    }
}

fn share(part: Option<&Datum>, whole: Option<&Datum>, scale: u32) -> Option<Datum> {
    let (part, whole) = part?.both(whole?)?;
    (!whole.is_zero())
        .then(|| part.checked_div(whole))
        .flatten()
        .map(|ratio| Datum::Number(rounded(ratio, scale)))
}

fn function(grid: &mut Grid, place: usize, from: usize, calc: &Calc, rules: &Rules, before: bool) {
    match calc {
        Calc::Expression(_) => {}
        Calc::ShareOf(_, of) => {
            let (Some(total_row), Some(total_column)) = (grid.rows.total(), grid.columns.total()) else {
                return;
            };
            each(grid, place, before, |grid, row, column| {
                let whole = match of {
                    Of::Row => (row, total_column),
                    Of::Column => (total_row, column),
                    Of::Total => (total_row, total_column),
                };
                share(
                    grid.cells[row][column][from].get(before),
                    grid.cells[whole.0][whole.1][from].get(before),
                    rules.scale,
                )
            });
        }
        // The comparison has no comparison of its own.
        Calc::Change(_) if !before => each(grid, place, false, |grid, row, column| {
            let pair = &grid.cells[row][column][from];
            let now = pair.now.as_ref()?;
            let (value, previous) = now.both(pair.before.as_ref()?)?;
            Some(now.with(value.checked_sub(previous)?))
        }),
        Calc::ChangeRatio(_) if !before => each(grid, place, false, |grid, row, column| {
            let pair = &grid.cells[row][column][from];
            let (value, previous) = pair.now.as_ref()?.both(pair.before.as_ref()?)?;
            let change = Datum::Number(value.checked_sub(previous)?);
            share(Some(&change), Some(&Datum::Number(previous.abs())), rules.scale)
        }),
        Calc::Change(_) | Calc::ChangeRatio(_) => {}
        Calc::Rank(_) => {
            for column in 0..grid.columns.lines.len() {
                for run in runs(grid, true, true) {
                    let cells: Vec<Option<Datum>> = run
                        .iter()
                        .map(|row| grid.cells[*row][column][from].get(before).cloned())
                        .collect();
                    let one = one_currency(cells.iter().flatten());
                    for (row, cell) in run.iter().zip(&cells) {
                        let rank = cell.as_ref().filter(|_| one).map(|cell| {
                            let larger = cells
                                .iter()
                                .flatten()
                                .filter(|other| datum::order(Some(other), Some(cell), true).is_lt())
                                .count();
                            Datum::Number(Decimal::from(larger + 1))
                        });
                        grid.cells[*row][column][place].set(before, rank);
                    }
                }
            }
        }
        Calc::RunningTotal(_) => along(grid, place, from, before, |seen| {
            seen.last()?.as_ref()?;
            total(seen.iter().flatten())
        }),
        Calc::MovingAverage(_, window) => along(grid, place, from, before, |seen| {
            seen.last()?.as_ref()?;
            let near = &seen[seen.len().saturating_sub(*window)..];
            let count = near.iter().flatten().count();
            match total(near.iter().flatten())? {
                Datum::Money(amount, currency) => Some(Datum::Money(
                    money_over(amount, i128::try_from(count).ok()?, rules.rounding)?,
                    currency,
                )),
                sum => Some(Datum::Number(rounded(
                    sum.magnitude()?.checked_div(Decimal::from(count))?,
                    rules.scale,
                ))),
            }
        }),
    }
}

fn one_currency<'d>(cells: impl Iterator<Item = &'d Datum>) -> bool {
    let mut first: Option<&String> = None;
    for cell in cells {
        if let Datum::Money(_, currency) = cell
            && **first.get_or_insert(currency) != *currency
        {
            return false;
        }
    }
    true
}

/// The sum; `None` for two currencies.
fn total<'d>(cells: impl Iterator<Item = &'d Datum>) -> Option<Datum> {
    let mut sum: Option<Datum> = None;
    for cell in cells {
        sum = Some(match sum {
            None => cell.clone(),
            Some(sum) => {
                let (a, b) = sum.both(cell)?;
                sum.with(a.checked_add(b)?)
            }
        });
    }
    sum
}

/// The lines that follow one another: the groups of each outer group, in order. With `subtotals`
/// the outer groups among themselves too.
fn runs(grid: &Grid, rows: bool, subtotals: bool) -> Vec<Vec<usize>> {
    let axis = if rows { &grid.rows } else { &grid.columns };
    let mut out: BTreeMap<&[Slot], Vec<usize>> = BTreeMap::new();
    for (place, line) in axis.lines.iter().enumerate() {
        if line.role == Role::Group || (subtotals && line.role == Role::Subtotal) {
            out.entry(&line.path[..line.path.len() - 1]).or_default().push(place);
        }
    }
    out.into_values().collect()
}

/// A running function: along the columns when there are any, else down the rows, starting again
/// for each outer group. `value` gets the cells up to and with this one.
fn along(grid: &mut Grid, place: usize, from: usize, before: bool, value: impl Fn(&[Option<Datum>]) -> Option<Datum>) {
    let by_columns = !grid.columns.headings.is_empty();
    let across = if by_columns {
        grid.rows.lines.len()
    } else {
        grid.columns.lines.len()
    };
    let at = |step: usize, line: usize| if by_columns { (line, step) } else { (step, line) };
    for run in runs(grid, !by_columns, false) {
        for line in 0..across {
            let mut seen = Vec::with_capacity(run.len());
            for step in &run {
                let (row, column) = at(*step, line);
                seen.push(grid.cells[row][column][from].get(before).cloned());
                let answer = value(&seen);
                grid.cells[row][column][place].set(before, answer);
            }
        }
    }
}

#[cfg(test)]
mod tests;
