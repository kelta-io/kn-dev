//! The records behind one figure (kn-dev spec p11/02 R30, R31). The dataset is read again in the
//! same snapshot, so a group is named as its own statement names it, and the records are those the
//! figure counted: the dataset's filter, the cell's groups and the value's own filter, each as this
//! caller.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use core_query::report::{Filter, Outer};
use serde_json::{Map, Value, json};

use crate::access::Facts;
use crate::blend;
use crate::check;
use crate::filter::Bind;
use crate::params;
use crate::plan::{Detail, Source, Table, measure, pick};
use crate::run::{self, Outcome, Reads, RunError, Stopped};
use crate::shape::{Axis, Line, Role, Slot};
use crate::sound::{Blend, Body, Formula, Groups, Sound, ValueOf, What};

/// One cell, as the request names it: `row` and `column` are entries of the result's.
#[derive(Clone, Copy, Debug)]
pub struct Asked<'a> {
    /// The dataset's key.
    pub dataset: &'a str,
    /// The row.
    pub row: &'a Value,
    /// The column; `None` for the whole row.
    pub column: Option<&'a Value>,
    /// The value's key.
    pub value: Option<&'a str>,
}

/// The records behind a cell.
#[derive(Clone, Debug, PartialEq)]
pub struct Drilled {
    /// `{value, cell}`, or `null`.
    pub figure: Value,
    /// A dataset of kind `records`.
    pub records: Value,
    /// `{collection, query}`, or `null`.
    pub list: Value,
    /// Whether the time ended before the work.
    pub timed_out: bool,
}

/// Reads the records behind `asked`.
pub async fn drill<R: Reads>(
    sound: &Sound,
    given: &Map<String, Value>,
    asked: Asked<'_>,
    facts: &Facts,
    reads: &mut R,
) -> Result<Drilled, RunError<R::Error>> {
    let values = params::chosen(&sound.parameters, given).map_err(RunError::Parameters)?;
    let place = sound
        .datasets
        .iter()
        .position(|dataset| dataset.key == asked.dataset)
        .filter(|place| !matches!(sound.datasets[*place].body, Body::Records(_)))
        .ok_or(RunError::Cell("dataset"))?;
    let dataset = &sound.datasets[place];
    let (outcomes, mut timed_out) = run::outcomes(sound, &BTreeSet::from([place]), &values, facts, reads).await?;
    let stopped = |outcome: &Outcome, timed_out| Drilled {
        figure: Value::Null,
        records: run::written_as(dataset, "records", outcome),
        list: Value::Null,
        timed_out,
    };
    let table = match &outcomes[place] {
        Some(Outcome::Table(table)) => &**table,
        Some(outcome) => return Ok(stopped(outcome, timed_out)),
        None => return Err(RunError::Cell("dataset")),
    };
    let value = asked
        .value
        .map(|key| {
            let found = table.values.iter().position(|value| value.shown.key == key);
            found.ok_or(RunError::Cell("value"))
        })
        .transpose()?;
    let row = Wanted::read(asked.row, &table.grid.rows).ok_or(RunError::Cell("row"))?;
    let column = asked
        .column
        .map(|column| Wanted::read(column, &table.grid.columns).ok_or(RunError::Cell("column")))
        .transpose()?;

    // The figure, from the lines the result prints.
    let at_row = row.find(
        &table.grid.rows,
        &table.grid.rows.printed(table.totals.subtotals, table.totals.rows),
    );
    let at_column = match &column {
        None => table.grid.columns.total(),
        Some(column) => column.find(
            &table.grid.columns,
            &table.grid.columns.printed(false, table.totals.columns),
        ),
    };
    let cell = at_row.zip(at_column);
    let figure = cell.zip(value).map(|((row, column), value)| {
        json!({
            "value": check::column(&table.values[value].shown, None),
            "cell": table.grid.json(&[row], &[column])[0][0][value],
        })
    });

    // The dataset whose records these are, and the lines and the value there.
    let own = match &dataset.body {
        Body::Blend(blended) => member(blended, &outcomes, sound, &row, value.map(|v| (table, v))),
        Body::Groups(Ok(groups)) => cell.map(|(row, column)| Cell {
            groups,
            table,
            row,
            column,
            value: value.map(|value| &groups.values[value]),
        }),
        _ => None,
    };
    let groups = match (&own, &dataset.body) {
        (Some(own), _) => own.groups,
        (None, Body::Groups(Ok(groups))) => groups,
        (None, Body::Blend(blended)) => match open_member(blended, &outcomes, sound) {
            Some((_, groups, _)) => groups,
            None => return Ok(stopped(&Outcome::NoAccess, timed_out)),
        },
        _ => return Ok(stopped(&Outcome::NoAccess, timed_out)),
    };
    let bind = Bind {
        values: &values,
        clock: &facts.clock,
        in_max: facts.limits.in_max,
        compare: None,
    };
    let source = own.as_ref().and_then(|own| Some((own, own.table.source.as_deref()?)));
    let mut relation = match source {
        Some((_, source)) => source.relation.clone(),
        None => core_query::report::Relation {
            root: groups.rows.root.clone(),
            joins: Vec::new(),
            filter: None,
            max_walk: facts.limits.max_walk,
        },
    };
    relation.joins.clone_from(&groups.drill.joins);
    let mut detail = Detail {
        relation,
        within: Vec::new(),
        fields: &groups.drill.fields,
        order: Vec::new(),
        limit: None,
        hidden: groups.drill.hidden,
        limited: groups.rows.limited,
    };
    let mut list = Value::Null;
    let outcome = match source {
        None => Outcome::List(detail.empty()),
        Some((own, source)) => {
            let filters = [
                detail.relation.filter.take(),
                own.value.and_then(|value| filter_of(&groups.values, value, bind)),
            ];
            let filters: Vec<Filter> = filters.into_iter().flatten().collect();
            detail.relation.filter = (!filters.is_empty()).then_some(Filter::All(filters));
            detail.within = own.within(source, &source.keys);
            if let Some(query) = own.query(source, bind) {
                list = json!({"collection": groups.rows.root.collection.name(), "query": query});
            }
            match detail.read(facts, reads).await {
                Ok(read) => Outcome::List(read),
                Err(Stopped::TimedOut) => {
                    timed_out = true;
                    Outcome::TimedOut
                }
                Err(Stopped::Failed(error)) => return Err(RunError::Failed(error)),
            }
        }
    };
    if timed_out {
        return Ok(stopped(&outcome, true));
    }
    Ok(Drilled {
        figure: figure.unwrap_or(Value::Null),
        records: run::written_as(dataset, "records", &outcome),
        list,
        timed_out,
    })
}

/// A line as the request names it.
pub(crate) struct Wanted<'a> {
    pub role: Role,
    pub keys: Vec<&'a Value>,
}

impl<'a> Wanted<'a> {
    /// `{kind, keys}`; `None` when `axis` can have no such line.
    pub(crate) fn read(asked: &'a Value, axis: &Axis) -> Option<Wanted<'a>> {
        let role = [Role::Group, Role::Subtotal, Role::Other, Role::Total]
            .into_iter()
            .find(|role| asked.get("kind").and_then(Value::as_str) == Some(role.as_str()))?;
        let keys: Vec<&Value> = asked.get("keys")?.as_array()?.iter().collect();
        let depth = axis.headings.len();
        let fits = match role {
            Role::Group => keys.len() == depth && depth > 0,
            Role::Subtotal => (1..depth).contains(&keys.len()),
            Role::Other | Role::Total => keys.is_empty(),
        };
        fits.then_some(Wanted { role, keys })
    }

    /// The place of the line among `places`.
    pub(crate) fn find(&self, axis: &Axis, places: &[usize]) -> Option<usize> {
        places.iter().copied().find(|place| {
            let line = &axis.lines[*place];
            line.role == self.role
                && line.path.len() == self.keys.len()
                && line
                    .path
                    .iter()
                    .zip(&axis.headings)
                    .zip(&self.keys)
                    .all(|((slot, heading), key)| {
                        let own = heading.json(slot);
                        ["state", "value", "to"]
                            .iter()
                            .all(|name| own.get(name) == key.get(name))
                    })
        })
    }
}

/// A cell of a dataset of groups.
pub(crate) struct Cell<'a> {
    pub groups: &'a Groups,
    pub table: &'a Table,
    pub row: usize,
    pub column: usize,
    pub value: Option<&'a ValueOf>,
}

type Member<'a> = (usize, &'a Groups, &'a Table);

/// Member `j` of a blend, when the caller sees it and it was read.
fn member_at<'a>(blend: &Blend, j: usize, outcomes: &'a [Option<Outcome>], sound: &'a Sound) -> Option<Member<'a>> {
    let place = *blend.of.get(j).filter(|_| !blend.closed[j])?;
    match (&sound.datasets.get(place)?.body, outcomes.get(place)?) {
        (Body::Groups(Ok(groups)), Some(Outcome::Table(table))) => Some((j, groups, table)),
        _ => None,
    }
}

fn open_member<'a>(blend: &Blend, outcomes: &'a [Option<Outcome>], sound: &'a Sound) -> Option<Member<'a>> {
    (0..blend.of.len()).find_map(|j| member_at(blend, j, outcomes, sound))
}

/// The cell of the member a blend's figure comes from: the value's own, else the first the caller
/// sees. `None` when that member has no such group.
pub(crate) fn member<'a>(
    blend: &Blend,
    outcomes: &'a [Option<Outcome>],
    sound: &'a Sound,
    row: &Wanted<'_>,
    value: Option<(&Table, usize)>,
) -> Option<Cell<'a>> {
    let from = value.and_then(|(table, value)| origin(&table.values, value));
    let (first, head, _) = open_member(blend, outcomes, sound)?;
    let (j, groups, table) = match &from {
        Some((j, _)) => member_at(blend, *j, outcomes, sound)?,
        None => open_member(blend, outcomes, sound)?,
    };
    let mut keys = row.keys.clone();
    for (on, key) in blend::places(blend, first, head.row_keys).iter().zip(&row.keys) {
        *keys.get_mut(*on.get(j)?)? = key;
    }
    let all: Vec<usize> = (0..table.grid.rows.lines.len()).collect();
    let row = Wanted { role: row.role, keys }.find(&table.grid.rows, &all)?;
    Some(Cell {
        groups,
        table,
        row,
        column: table.grid.columns.total()?,
        value: from.and_then(|(_, name)| groups.values.iter().find(|value| value.shown.key == name)),
    })
}

/// The member and value a blend's value comes from, through what a calculation reads.
fn origin(values: &[ValueOf], place: usize) -> Option<(usize, String)> {
    match &values.get(place)?.what {
        What::From(member, name) => Some((*member, name.clone())),
        What::Calc(Formula::Function(_, read)) => origin(values, *read),
        _ => None,
    }
}

/// The value whose records a figure counts: a share, a rank or a change is of another value; a
/// formula reads several, so its records are the cell's.
fn counted<'v>(values: &'v [ValueOf], value: &'v ValueOf) -> Option<&'v ValueOf> {
    match &value.what {
        What::Calc(Formula::Function(_, read)) => counted(values, values.get(*read)?),
        What::Calc(Formula::Expression(..)) | What::From(..) => None,
        _ => Some(value),
    }
}

/// The value's own filter.
fn filter_of(values: &[ValueOf], value: &ValueOf, bind: Bind<'_>) -> Option<Filter> {
    match &counted(values, value)?.what {
        What::Plain(plain) => measure(plain, bind).filter,
        // A record is behind a ratio when either side counted it.
        What::Ratio(sides) => {
            let (top, bottom) = (measure(&sides.0, bind).filter?, measure(&sides.1, bind).filter?);
            Some(Filter::Any(vec![top, bottom]))
        }
        _ => None,
    }
}

impl Cell<'_> {
    fn lines(&self) -> (&Line, &Line) {
        let grid = &self.table.grid;
        (&grid.rows.lines[self.row], &grid.columns.lines[self.column])
    }

    /// The groups of the cell, by key.
    fn slots(&self) -> Vec<(usize, &Slot)> {
        let (row, column) = self.lines();
        let columns = column
            .path
            .iter()
            .enumerate()
            .map(|(c, slot)| (self.groups.row_keys + c, slot));
        row.path.iter().enumerate().chain(columns).collect()
    }

    /// The groups of the cell, each key as `keys` cut it: the range's or the comparison's.
    pub(crate) fn within(
        &self,
        source: &Source,
        keys: &[core_query::report::Key],
    ) -> Vec<(core_query::report::Key, Outer)> {
        let mut out: Vec<(core_query::report::Key, Outer)> = self
            .slots()
            .into_iter()
            .filter_map(|(key, slot)| Some((keys.get(key)?.clone(), Outer::Only(vec![pick(slot)]))))
            .collect();
        if self.lines().0.role == Role::Other
            && let Some(key) = keys.first()
        {
            let chosen = source.chosen.clone().unwrap_or_default();
            out.push((key.clone(), Outer::Except(chosen)));
        }
        out
    }

    /// The same records as parameters of `GET /api/{collection}`; `None` when a list cannot say
    /// them (R31).
    fn query(&self, source: &Source, bind: Bind<'_>) -> Option<BTreeMap<String, String>> {
        if self.lines().0.role == Role::Other {
            return None;
        }
        let mut out = BTreeMap::new();
        if let Some(tree) = &self.groups.rows.filter {
            add(&mut out, tree.texts(bind)?)?;
        }
        if let Some(value) = self.value.and_then(|value| counted(&self.groups.values, value)) {
            match &value.what {
                What::Plain(plain) => {
                    add(&mut out, plain.texts.clone())?;
                    if let Some(tree) = &plain.filter {
                        add(&mut out, tree.texts(bind)?)?;
                    }
                }
                _ => {
                    if filter_of(&self.groups.values, value, bind).is_some() {
                        return None;
                    }
                }
            }
        }
        let headings: Vec<&crate::shape::Heading> = self
            .table
            .grid
            .rows
            .headings
            .iter()
            .chain(&self.table.grid.columns.headings)
            .collect();
        for (key, slot) in self.slots() {
            let column = &source.keys.get(key)?.column;
            if column.part != 0 {
                return None;
            }
            let name = |op: &str| format!("filter[{}][{op}]", column.field.name);
            let group = headings.get(key)?.json(slot);
            let text = |value: Option<&Value>| match value {
                Some(Value::String(text)) => Some(text.clone()),
                Some(Value::Bool(flag)) => Some(flag.to_string()),
                _ => None,
            };
            let texts = match slot {
                Slot::NoAccess => return None,
                Slot::Empty => vec![(name("isnull"), "true".to_owned())],
                Slot::Raw(_) => vec![(name("eq"), text(group.get("value"))?)],
                Slot::Place(place) => match source.spans.get(key)?.get(place) {
                    Some((from, to)) => vec![(name("gte"), from.text()), (name("lt"), to.text())],
                    None => {
                        let edges = [("gte", group.get("value")), ("lt", group.get("to"))];
                        edges
                            .into_iter()
                            .filter_map(|(op, edge)| Some((name(op), text(edge)?)))
                            .collect()
                    }
                },
            };
            add(&mut out, texts)?;
        }
        Some(out)
    }
}

/// Adds conditions. A list takes each operator of a field once: two bounds are one tighter one,
/// two different values are nothing a list can say.
fn add(out: &mut BTreeMap<String, String>, texts: Vec<(String, String)>) -> Option<()> {
    for (name, text) in texts {
        let text = match out.get(&name) {
            Some(known) if *known != text => {
                let keep = match order(known, &text)? {
                    Ordering::Less => name.ends_with("[lt]"),
                    _ => name.ends_with("[gte]"),
                };
                if !name.ends_with("[lt]") && !name.ends_with("[gte]") {
                    return None;
                }
                if keep { known.clone() } else { text }
            }
            _ => text,
        };
        out.insert(name, text);
    }
    Some(())
}

/// The order of two bounds of one field: both instants, both dates or both numbers.
fn order(a: &str, b: &str) -> Option<Ordering> {
    let instants = |text: &str| text.parse::<jiff::Timestamp>().ok();
    let dates = |text: &str| text.parse::<jiff::civil::Date>().ok().filter(|_| text.len() == 10);
    let numbers = |text: &str| text.parse::<rust_decimal::Decimal>().ok();
    if let (Some(a), Some(b)) = (instants(a), instants(b)) {
        return Some(a.cmp(&b));
    }
    if let (Some(a), Some(b)) = (dates(a), dates(b)) {
        return Some(a.cmp(&b));
    }
    Some(numbers(a)?.cmp(&numbers(b)?))
}

#[cfg(test)]
mod tests;
