//! What moved a figure (kn-dev spec p11/03 R38, R39): the records of one cell, now and in the
//! period beside it, grouped again by one field after the other. Each is a dataset of the engine,
//! so every rule on access, hidden fields and limits holds. **Security path.**

use std::cmp::Reverse;
use std::collections::BTreeSet;

use core_query::metrics::Metric;
use core_query::report::{Column, Filter, Function};
use rust_decimal::Decimal;
use serde_json::{Map, Value, json};

use crate::access::{self, Asking, Facts, Kind, Needs, Parts};
use crate::check;
use crate::datum::{Datum, rounded};
use crate::drill::{self, Cell, Wanted};
use crate::model::{self, Totals};
use crate::params;
use crate::plan::{self, Narrowed};
use crate::run::{self, Outcome, Reads, RunError, Stopped};
use crate::shape::{Pair, Role};
use crate::sound::{Body, Cut, Groups, Hidden, Key, Rows, Sound, ValueOf, What};

/// The figure asked about.
#[derive(Clone, Copy, Debug)]
pub struct Asked<'a> {
    /// The dataset's key.
    pub dataset: &'a str,
    /// The value's key.
    pub value: &'a str,
    /// An entry of the result's `rows`; the total for `None`.
    pub row: Option<&'a Value>,
    /// An entry of `columns`; all of them for `None`.
    pub column: Option<&'a Value>,
    /// The fields to split by; those that fit for `None`.
    pub by: Option<&'a [String]>,
    /// The most fields chosen when none is named.
    pub fields: usize,
    /// The most groups of a field.
    pub top: usize,
}

/// Why nothing can be said about a figure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The member of the request that names nothing of the report.
    Cell(&'static str),
    /// A calculation; the values it is made from, by key.
    Calc(Vec<String>),
    /// Nothing to compare with.
    NoComparison,
    /// The place in `by` of a field the caller cannot group by.
    By(usize),
}

/// A question that can be answered.
#[derive(Clone, Debug)]
pub struct Ready {
    /// The dataset asked about.
    place: usize,
    /// The value in the dataset its records are in.
    value: ValueOf,
    good_direction: Option<Value>,
    /// Per field its path and the dataset grouped by it.
    fields: Vec<(String, Groups)>,
}

/// `definition` with `compare` on the dataset `dataset`, or on those it blends. The rest of a report
/// compares as before, so it costs nothing more.
pub fn compared(definition: &Value, dataset: &str, compare: &str) -> Value {
    let mut out = definition.clone();
    let named = |own: &Value, key: &str| own["key"] == key;
    let Some(datasets) = out.get_mut("datasets").and_then(Value::as_array_mut) else {
        return out;
    };
    let mut wanted = vec![dataset.to_owned()];
    if let Some(blend) = datasets
        .iter()
        .find(|own| named(own, dataset) && own["kind"] == "blend")
    {
        let members = blend["of"].as_array().into_iter().flatten();
        wanted = members.filter_map(Value::as_str).map(str::to_owned).collect();
    }
    for own in datasets {
        if let Some(own) = own.as_object_mut()
            && own
                .get("key")
                .and_then(Value::as_str)
                .is_some_and(|key| wanted.iter().any(|name| name == key))
        {
            own.insert("compare".into(), json!(compare));
        }
    }
    out
}

/// Whether the parts of a value add up to it.
fn adds(value: &ValueOf) -> bool {
    matches!(&value.what, What::Plain(plain) if matches!(plain.function, Function::Count | Function::Sum))
}

/// The dataset of the records behind `asked`, and its value there.
fn origin<'s>(sound: &'s Sound, asked: Asked<'_>) -> Result<(usize, usize, &'s Groups, &'s ValueOf), Refusal> {
    let place = sound.datasets.iter().position(|own| own.key == asked.dataset);
    let place = place.ok_or(Refusal::Cell("dataset"))?;
    let value_of = |values: &'s [ValueOf], key: &str| values.iter().find(|value| value.shown.key == key);
    let groups_of = |place: usize| match &sound.datasets.get(place)?.body {
        Body::Groups(Ok(groups)) => Some(&**groups),
        _ => None,
    };
    let (member, groups, value) = match &sound.datasets[place].body {
        Body::Records(_) => return Err(Refusal::Cell("dataset")),
        Body::Groups(_) => {
            let groups = groups_of(place).ok_or(Refusal::Cell("dataset"))?;
            (
                place,
                groups,
                value_of(&groups.values, asked.value).ok_or(Refusal::Cell("value"))?,
            )
        }
        Body::Blend(blend) => {
            let value = value_of(&blend.values, asked.value).ok_or(Refusal::Cell("value"))?;
            match &value.what {
                What::From(j, name) => {
                    let member = *blend.of.get(*j).ok_or(Refusal::Cell("value"))?;
                    let groups = groups_of(member)
                        .filter(|_| !blend.closed[*j])
                        .ok_or(Refusal::Cell("value"))?;
                    (
                        member,
                        groups,
                        value_of(&groups.values, name).ok_or(Refusal::Cell("value"))?,
                    )
                }
                What::Calc(formula) => return Err(calc(&blend.values, &formula.reads())),
                _ => return Err(Refusal::Cell("value")),
            }
        }
    };
    match &value.what {
        What::Calc(formula) => Err(calc(&groups.values, &formula.reads())),
        What::From(..) => Err(Refusal::Cell("value")),
        _ => Ok((place, member, groups, value)),
    }
}

fn calc(values: &[ValueOf], reads: &[usize]) -> Refusal {
    let keys = reads.iter().filter_map(|place| values.get(*place));
    Refusal::Calc(keys.map(|value| value.shown.key.clone()).collect())
}

/// Makes the question of `asked` over `definition` and what [`crate::check`] made of it. As with the
/// check, the answer counts once the needs are empty.
pub fn ready(definition: &Value, sound: &Sound, asked: Asked<'_>, facts: &Facts) -> (Result<Ready, Refusal>, Needs) {
    let asking = Asking::new(facts);
    let made = make(&asking, definition, sound, asked);
    (made, asking.needs())
}

fn make(asking: &Asking<'_>, definition: &Value, sound: &Sound, asked: Asked<'_>) -> Result<Ready, Refusal> {
    let (place, member, groups, value) = origin(sound, asked)?;
    if groups.compare.is_none() {
        return Err(Refusal::NoComparison);
    }
    let (read, _) = model::read(definition);
    let own = read.datasets.iter().find(|own| own.key == sound.datasets[member].key);
    let metric = own.and_then(|own| {
        let model::Body::Groups(own) = &own.body else {
            return None;
        };
        let own = own.values.iter().find(|own| own.key == value.shown.key)?;
        let model::What::Metric(name) = &own.what else {
            return None;
        };
        access::metric(asking, name)
    });

    let mut parts = Parts(groups.rows.joins.clone());
    let root = &groups.rows.root;
    let mut fields: Vec<(String, Key)> = Vec::new();
    let mut key_of = |path: &str| -> Option<Key> {
        let found = access::resolve(asking, root, path)
            .ok()
            .filter(access::Found::groupable)?;
        // A date alone would be a group per day of a year.
        let cut = matches!(found.kind, Kind::Date | Kind::Datetime).then_some(Cut::Time(None));
        Some(check::sound_key(
            asking,
            &mut parts,
            &found,
            check::shown("by", &found),
            cut,
        ))
    };
    if let Some(by) = asked.by {
        for (at, path) in by.iter().enumerate() {
            fields.push((path.clone(), key_of(path).ok_or(Refusal::By(at))?));
        }
    } else {
        // The keys the figure is not already one group of.
        let model_keys = own.map(|own| match &own.body {
            model::Body::Groups(own) => own.rows.iter().chain(&own.columns).collect::<Vec<_>>(),
            _ => Vec::new(),
        });
        let path_of = |key: &Key| {
            let own = model_keys.iter().flatten().find(|own| own.key == key.shown.key);
            own.map(|own| own.field.clone())
        };
        let held = held(groups, asked, member == place);
        let is_held = |column: &Column| held.iter().any(|place| groups.keys[*place].sql.column == *column);
        for (at, key) in groups.keys.iter().enumerate() {
            if let Some(path) = path_of(key).filter(|_| !held.contains(&at) && !is_held(&key.sql.column)) {
                fields.push((path, key.clone()));
            }
        }
        let dimensions = metric
            .iter()
            .flat_map(|metric| metric.dimensions.iter().map(|own| own.field.clone()));
        let others = root.collection.fields.iter().filter(|field| {
            field.companion_of.is_none() && !field.audit && field.name() != core_model::tree::ORG_NODE_FIELD
        });
        let others = others.map(|field| field.name().to_owned());
        let fits = |key: &Key, declared: bool| {
            declared || matches!(key.shown.kind, Kind::Picklist | Kind::Boolean | Kind::Reference)
        };
        for (path, declared) in dimensions
            .map(|path| (path, true))
            .chain(others.map(|path| (path, false)))
        {
            if fields.len() >= asked.fields {
                break;
            }
            let Some(key) = key_of(&path).filter(|key| fits(key, declared) && !is_held(&key.sql.column)) else {
                continue;
            };
            if !fields.iter().any(|(_, known)| known.sql.column == key.sql.column) {
                fields.push((path, key));
            }
        }
        fields.truncate(asked.fields);
    }
    let fields = fields
        .into_iter()
        .map(|(path, key)| {
            let by = Groups {
                rows: Rows {
                    joins: parts.0.clone(),
                    ..groups.rows.clone()
                },
                keys: vec![key],
                row_keys: 1,
                values: vec![value.clone()],
                sort: Vec::new(),
                limit: None,
                totals: Totals::default(),
                hidden: Hidden::default(),
                ..groups.clone()
            };
            (path, by)
        })
        .collect();
    Ok(Ready {
        place,
        value: value.clone(),
        good_direction: metric.and_then(|metric: &std::sync::Arc<Metric>| {
            let way = json!(metric.good_direction);
            way.is_string().then_some(way)
        }),
        fields,
    })
}

/// The keys the cell is one group of. A blend's rows are matched in its own order, so there none is
/// left out; a field that is held gives one group, which does no harm.
fn held(groups: &Groups, asked: Asked<'_>, own: bool) -> BTreeSet<usize> {
    let keys = |line: Option<&Value>| line.and_then(|line| line["keys"].as_array()).map_or(0, Vec::len);
    if !own {
        return BTreeSet::new();
    }
    let rows = keys(asked.row).min(groups.row_keys);
    let columns = keys(asked.column).min(groups.keys.len() - groups.row_keys);
    (0..rows).chain(groups.row_keys..groups.row_keys + columns).collect()
}

/// A value now and before.
struct Moved {
    now: Option<Datum>,
    before: Option<Datum>,
    delta: Option<Datum>,
}

impl Moved {
    /// A sum over no records is empty; beside one over some it is nothing, not unknown.
    fn of(pair: &Pair, adds: bool) -> Moved {
        let nothing = |other: &Option<Datum>| {
            other
                .as_ref()
                .filter(|_| adds && !pair.mixed)
                .map(|d| d.with(Decimal::ZERO))
        };
        let delta = (|| {
            let now = pair.now.clone().or_else(|| nothing(&pair.before))?;
            let before = pair.before.clone().or_else(|| nothing(&pair.now))?;
            let (a, b) = now.both(&before)?;
            Some(now.with(a.checked_sub(b)?))
        })();
        Moved {
            now: pair.now.clone(),
            before: pair.before.clone(),
            delta,
        }
    }

    fn size(&self) -> Option<Decimal> {
        self.delta.as_ref()?.magnitude()
    }

    fn json(&self, scale: u32) -> Map<String, Value> {
        let datum = |datum: &Option<Datum>| datum.as_ref().map_or(Value::Null, Datum::json);
        let ratio = (|| {
            let before = self.before.as_ref()?.magnitude()?;
            Some(rounded(self.size()?.checked_div(before.abs())?, scale))
        })();
        let mut out = Map::new();
        out.insert("value".into(), datum(&self.now));
        out.insert("previous".into(), datum(&self.before));
        out.insert("delta".into(), datum(&self.delta));
        out.insert(
            "deltaRatio".into(),
            json!(ratio.map(|ratio| ratio.normalize().to_string())),
        );
        out
    }
}

/// The attributes of the answer to `ready`, and whether the time ended before the work.
pub async fn drivers<R: Reads>(
    sound: &Sound,
    ready: &Ready,
    asked: Asked<'_>,
    given: &Map<String, Value>,
    facts: &Facts,
    reads: &mut R,
) -> Result<(Value, bool), RunError<R::Error>> {
    let values = params::chosen(&sound.parameters, given).map_err(RunError::Parameters)?;
    let dataset = &sound.datasets[ready.place];
    let (outcomes, mut timed_out) = run::outcomes(sound, &BTreeSet::from([ready.place]), &values, facts, reads).await?;
    let mut answer = json!({
        "ranAt": facts.clock.now.to_string(),
        "timeZone": facts.clock.time_zone,
        "dataset": dataset.key,
        "value": check::column(&ready.value.shown, None),
        "total": {"value": null, "previous": null, "delta": null, "deltaRatio": null},
        "dimensions": [],
    });
    if let Some(way) = &ready.good_direction {
        answer["goodDirection"] = way.clone();
    }
    let table = match &outcomes[ready.place] {
        Some(Outcome::Table(table)) => &**table,
        Some(Outcome::TimedOut) => return Ok((answer, true)),
        _ => return Err(RunError::Cell("dataset")),
    };
    let total = json!({"kind": "total", "keys": []});
    let row = Wanted::read(asked.row.unwrap_or(&total), &table.grid.rows).ok_or(RunError::Cell("row"))?;
    let lines = |axis: &crate::shape::Axis| (0..axis.lines.len()).collect::<Vec<_>>();
    let cell = match &dataset.body {
        Body::Blend(blend) => {
            let place = table.values.iter().position(|value| value.shown.key == asked.value);
            let column = asked.column.is_none_or(|column| column["kind"] == "total");
            let place = place.filter(|_| column).ok_or(RunError::Cell("column"))?;
            drill::member(blend, &outcomes, sound, &row, Some((table, place)))
        }
        Body::Groups(Ok(groups)) => {
            let column = Wanted::read(asked.column.unwrap_or(&total), &table.grid.columns);
            let column = column.and_then(|column| column.find(&table.grid.columns, &lines(&table.grid.columns)));
            Some(Cell {
                groups,
                table,
                row: row
                    .find(&table.grid.rows, &lines(&table.grid.rows))
                    .ok_or(RunError::Cell("row"))?,
                column: column.ok_or(RunError::Cell("column"))?,
                value: None,
            })
        }
        _ => None,
    };
    let cell = cell.ok_or(RunError::Cell("row"))?;
    let source = cell.table.source.as_deref().ok_or(RunError::Cell("dataset"))?;
    let place = cell
        .table
        .values
        .iter()
        .position(|value| value.shown.key == ready.value.shown.key);
    let place = place.ok_or(RunError::Cell("value"))?;
    if !cell.table.compared {
        return Err(RunError::Cell("compare"));
    }
    let adds = adds(&ready.value);
    let scale = facts.limits.avg_scale;
    let whole = Moved::of(&cell.table.grid.cells[cell.row][cell.column][place], adds);
    answer["total"] = Value::Object(whole.json(scale));

    let narrow = |keys: &[core_query::report::Key]| -> Vec<Filter> {
        let within = cell.within(source, keys).into_iter();
        within
            .map(|(key, groups)| Filter::Grouped(Box::new(key), groups))
            .collect()
    };
    let narrowed = Narrowed {
        now: narrow(&source.keys),
        before: narrow(&source.keys_before),
    };
    let mut dimensions = Vec::new();
    for (path, by) in &ready.fields {
        let outcome = if timed_out {
            Outcome::TimedOut
        } else {
            match plan::groups(by, &narrowed, &values, facts, reads).await {
                Ok(outcome) => outcome,
                Err(Stopped::TimedOut) => {
                    timed_out = true;
                    Outcome::TimedOut
                }
                Err(Stopped::Failed(error)) => return Err(RunError::Failed(error)),
            }
        };
        let mut column = check::column(&by.keys[0].shown, check::bucket(by.keys[0].cut.as_ref()));
        let mut found = Vec::new();
        let status = match &outcome {
            Outcome::Table(table) => {
                column = table.row_keys[0].clone();
                let axis = &table.grid.rows;
                let all = table.grid.columns.total().unwrap_or_default();
                for (line, own) in axis.lines.iter().enumerate().filter(|(_, own)| own.role == Role::Group) {
                    let pair = &table.grid.cells[line][all][0];
                    let empty = pair.counted == [0, 0];
                    if !empty {
                        found.push((axis.headings[0].json(&own.path[0]), Moved::of(pair, adds)));
                    }
                }
                "ok"
            }
            Outcome::TimedOut => "timedOut",
            _ => "tooLarge",
        };
        // The largest change first, one that cannot be told last; else the order of the groups.
        found.sort_by_key(|(_, moved)| Reverse(moved.size().map(|size| size.abs())));
        let more = found.len() > asked.top;
        found.truncate(asked.top);
        let whole = whole.size().filter(|whole| adds && !whole.is_zero());
        let values: Vec<Value> = found
            .into_iter()
            .map(|(key, moved)| {
                let share = whole.and_then(|whole| moved.size()?.checked_div(whole));
                let mut out = moved.json(scale);
                out.insert("key".into(), key);
                out.insert(
                    "share".into(),
                    json!(share.map(|share| rounded(share, scale).normalize().to_string())),
                );
                Value::Object(out)
            })
            .collect();
        dimensions.push(json!({
            "field": path, "column": column, "status": status, "more": more, "values": values,
        }));
    }
    answer["dimensions"] = json!(dimensions);
    Ok((answer, timed_out))
}

#[cfg(test)]
mod tests;
