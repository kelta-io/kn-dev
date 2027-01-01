//! The statements of one dataset and the table their answers make (kn-dev spec p11/01 R36–R39).
//! Each statement runs at most once: the dates' extent, the first groups, the groups, "Other", and
//! the last two again for the comparison. Everything else is done here, on grouped rows.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use core_query::Condition;
use core_query::aggregate::bounds_of;
use core_query::aggregate::buckets::{self, Bounds, Calendar, Point, Unit};
use core_query::grammar::MoneyPart;
use core_query::metrics::bucket_key;
use core_query::report::{
    Atom, BinKind, Bins, Currency, Extent, Filter, Function, Group, Groups as Statement, Key as SqlKey, Listed,
    Measure, Measured, Outer, Pick, Records as Rows, Relation, Top, TopOrder, canonical,
};
use jiff::tz::TimeZone;
use rust_decimal::Decimal;
use serde_json::{Map, Value, json};

use crate::access::{Facts, Kind};
use crate::calc::{self, Pass, Rules};
use crate::check;
use crate::datum::{Datum, rounded};
use crate::filter::{self, Bind, Leaf, Tree};
use crate::model::{Compare, DateRange, Operand, Totals};
use crate::params::Values;
use crate::run::{self, Labels, Outcome, Reads, Stopped};
use crate::shape::{Axis, Grid, Heading, Line, Name, Pair, Role, Slot, Term};
use crate::sound::{Body, By, Cut, Groups, Hidden, Key, Order, Plain, Records, Rows as Read, Shown, ValueOf, What};

/// A finished table.
#[derive(Clone, Debug)]
pub(crate) struct Table {
    pub row_keys: Vec<Value>,
    pub column_keys: Vec<Value>,
    pub values: Vec<ValueOf>,
    pub grid: Grid,
    pub totals: Totals,
    pub hidden: Hidden,
    /// R29.
    pub limited: bool,
    /// The comparison's range has no value.
    pub left_out: bool,
    pub covers_all: bool,
    /// A limit left groups out.
    pub more: bool,
    /// The comparison ran.
    pub compared: bool,
    pub currencies: BTreeMap<String, u8>,
    /// What its groups were read with; `None` for a blend, whose members have their own.
    pub source: Option<Box<Source>>,
}

/// What names the records of a cell (kn-dev spec p11/02 R30): the groups as they were read.
#[derive(Clone, Debug)]
pub(crate) struct Source {
    pub relation: Relation,
    pub keys: Vec<SqlKey>,
    /// The keys the comparison was read with: bucket n is set beside bucket n (K5).
    pub keys_before: Vec<SqlKey>,
    /// Per key, the start and end of each bucket.
    pub spans: Vec<BTreeMap<u64, (Point, Point)>>,
    /// The outermost groups a limit kept.
    pub chosen: Option<Vec<Pick>>,
}

impl Table {
    pub(crate) fn write(&self, out: &mut Map<String, Value>) {
        let rows = self.grid.rows.printed(self.totals.subtotals, self.totals.rows);
        let columns = self.grid.columns.printed(false, self.totals.columns);
        let mixed = rows
            .iter()
            .any(|r| columns.iter().any(|c| self.grid.cells[*r][*c].iter().any(|p| p.mixed)));
        let notes: Vec<&str> = [
            (self.limited, "RELATED_RECORDS_NOT_ALL_READABLE"),
            (self.left_out, "COMPARISON_LEFT_OUT"),
            (mixed, "CURRENCIES_MIXED"),
        ]
        .into_iter()
        .filter_map(|(holds, note)| holds.then_some(note))
        .collect();
        let values: Vec<Value> = self.values.iter().map(check::measured).collect();
        out.insert("rowKeys".into(), json!(self.row_keys));
        out.insert("columnKeys".into(), json!(self.column_keys));
        out.insert("values".into(), json!(values));
        out.insert("rows".into(), json!(self.grid.rows.json(&rows)));
        out.insert("columns".into(), json!(self.grid.columns.json(&columns)));
        out.insert("cells".into(), json!(self.grid.json(&rows, &columns)));
        out.insert("hidden".into(), run::hidden(self.hidden));
        out.insert("notes".into(), json!(notes));
        if self.covers_all {
            out.insert("totalsCoverAll".into(), json!(true));
        }
    }
}

/// A finished detail list.
#[derive(Clone, Debug)]
pub(crate) struct List {
    fields: Vec<Value>,
    rows: Vec<Value>,
    more: bool,
    hidden: Hidden,
    limited: bool,
}

impl List {
    pub(crate) fn write(&self, out: &mut Map<String, Value>) {
        let notes: &[&str] = if self.limited {
            &["RELATED_RECORDS_NOT_ALL_READABLE"]
        } else {
            &[]
        };
        out.insert("fields".into(), json!(self.fields));
        out.insert("rows".into(), json!(self.rows));
        out.insert("more".into(), json!(self.more));
        out.insert("hidden".into(), run::hidden(self.hidden));
        out.insert("notes".into(), json!(notes));
    }
}

/// Every filter of a dataset.
pub(crate) fn trees(body: &Body) -> Vec<&Tree> {
    match body {
        Body::Groups(Ok(groups)) => groups
            .rows
            .filter
            .iter()
            .chain(groups.values.iter().flat_map(|value| match &value.what {
                What::Plain(plain) => plain.filter.iter(),
                _ => None.iter(),
            }))
            .collect(),
        Body::Records(Ok(records)) => records.rows.filter.iter().collect(),
        _ => Vec::new(),
    }
}

/// The filter with its values. A value that fits no longer closes the dataset: a run judged every
/// parameter before, so this is never a wider answer.
fn bound(tree: Option<&Tree>, bind: Bind<'_>) -> Option<Filter> {
    tree?.bind(bind).unwrap_or(Some(Filter::Is {
        part: 0,
        condition: Condition::Nothing,
    }))
}

fn relation(rows: &Read, bind: Bind<'_>, facts: &Facts) -> Relation {
    Relation {
        root: rows.root.clone(),
        joins: rows.joins.clone(),
        filter: bound(rows.filter.as_ref(), bind),
        max_walk: facts.limits.max_walk,
    }
}

/// The dataset's one date range, when it has a value now and before (R11).
fn comparable<'t>(groups: &'t Groups, compare: Compare, bind: Bind<'_>) -> Option<&'t Leaf> {
    let leaf = groups
        .rows
        .filter
        .as_ref()?
        .top()
        .into_iter()
        .find(|leaf| leaf.op == "within")?;
    let range = match &leaf.value {
        Operand::Range(range) => range.clone(),
        Operand::Param(key) => DateRange::read(bind.values.get(key)?.as_ref()?)?,
        _ => return None,
    };
    filter::window(&range, leaf.kind == Kind::Date, bind.clock, Some(compare))?;
    Some(leaf)
}

/// A key's edges for one run.
#[derive(Clone, Debug)]
struct Cuts {
    bins: Bins,
    /// The places that are groups.
    places: Vec<u64>,
    /// The start and end of each place, for keys that cut one field twice.
    spans: Vec<(Point, Point)>,
}

fn edges_of(edges: &[String]) -> Cuts {
    Cuts {
        bins: Bins {
            kind: BinKind::Number,
            edges: edges.to_vec(),
        },
        places: (0..=edges.len() as u64).collect(),
        spans: Vec::new(),
    }
}

/// The buckets of `unit`; `None` when there are more than `max`.
fn time_cuts(bounds: Option<&Bounds>, unit: Unit, calendar: &Calendar, date: bool, max: u64) -> Option<Cuts> {
    let thresholds = match bounds {
        Some(bounds) => buckets::thresholds(bounds, unit, calendar, max)?,
        None => Vec::new(),
    };
    Some(Cuts {
        places: (1..thresholds.len() as u64).collect(),
        spans: thresholds.windows(2).map(|w| (w[0], w[1])).collect(),
        bins: Bins {
            kind: if date { BinKind::Date } else { BinKind::Instant },
            edges: thresholds.into_iter().map(Point::text).collect(),
        },
    })
}

/// The bounds a filter puts on `key`'s field.
fn bounded(filter: Option<&Filter>, key: &Key) -> Option<Bounds> {
    let mut conditions = Vec::new();
    filter::always(filter?, key.sql.column.part, &mut conditions);
    bounds_of(&conditions, &key.sql.column.field)
}

/// The names of a cut's places.
fn names(cuts: &Cuts, zone: &TimeZone) -> BTreeMap<Slot, Name> {
    if cuts.bins.kind == BinKind::Number {
        let edge = |i: usize| cuts.bins.edges.get(i).map_or(Value::Null, |e| json!(e));
        return (0..=cuts.bins.edges.len())
            .map(|i| {
                let from = i.checked_sub(1).map_or(Value::Null, edge);
                let to = edge(i);
                let label = match (from.as_str(), to.as_str()) {
                    (None, to) => format!("< {}", to.unwrap_or_default()),
                    (Some(from), None) => format!("≥ {from}"),
                    (Some(from), Some(to)) => format!("{from} – {to}"),
                };
                (
                    Slot::Place(i as u64),
                    Name {
                        value: from,
                        to: Some(to),
                        label: Some(label),
                    },
                )
            })
            .collect();
    }
    cuts.places
        .iter()
        .zip(&cuts.spans)
        .map(|(place, (start, _))| {
            let text = start.text();
            let text = bucket_key(&text, zone).unwrap_or(text);
            (
                Slot::Place(*place),
                Name {
                    value: json!(text),
                    ..Name::default()
                },
            )
        })
        .collect()
}

/// One measure of a value.
pub(crate) fn measure(plain: &Plain, bind: Bind<'_>) -> Measure {
    let mut filters = plain.own.clone();
    filters.extend(bound(plain.filter.as_ref(), bind));
    Measure {
        function: plain.function,
        column: plain.column.clone(),
        follows: plain.follows,
        filter: (!filters.is_empty()).then_some(Filter::All(filters)),
        currency: plain.currency.clone(),
    }
}

/// The value a measure gives, and whether its amounts are in more than one currency.
fn datum(plain: &Plain, measured: &Measured, rules: &Rules) -> (Option<Datum>, bool) {
    if matches!(plain.function, Function::Count | Function::CountDistinct) {
        return (Some(Datum::Number(Decimal::from(measured.count))), false);
    }
    if measured.currency == Currency::Mixed {
        return (None, true);
    }
    let field = plain.column.as_ref().map(|c| &c.field);
    let amount = field.is_some_and(|f| f.money == Some(MoneyPart::Amount));
    let value = (|| {
        let a = &measured.a;
        if a.is_null() {
            return None;
        }
        if !amount {
            return match (plain.function, a.as_str().map(Datum::number)) {
                (Function::Min | Function::Max, _) if !is_number(plain) => Some(Datum::Other(a.clone())),
                (Function::Avg, Some(Datum::Number(sum))) => {
                    let mean = sum.checked_div(Decimal::from(measured.count))?;
                    Some(Datum::Number(rounded(mean, rules.scale)))
                }
                (Function::Median, Some(Datum::Number(low))) => match Datum::number(measured.b.as_str()?) {
                    Datum::Number(high) => Some(Datum::Number(
                        low.checked_add(high)?.checked_div(Decimal::TWO)?.normalize(),
                    )),
                    _ => None,
                },
                (_, value) => value,
            };
        }
        let currency = match (&measured.currency, &plain.fixed) {
            (Currency::One(code), _) | (_, Some(code)) => code,
            _ => return None,
        };
        let exponent = plain.table.as_ref()?.exponent(currency)?;
        let minor = |value: &Value| -> Option<i128> { value.as_str()?.parse().ok() };
        let whole = |minor: i128| Datum::money(minor, exponent, currency);
        match plain.function {
            Function::Avg => whole(rules.rounding.divide(minor(a)?, i128::from(measured.count))?),
            Function::Median => whole(rules.rounding.divide(minor(a)?.checked_add(minor(&measured.b)?)?, 2)?),
            _ => whole(minor(a)?),
        }
    })();
    (value, false)
}

fn is_number(plain: &Plain) -> bool {
    use core_catalogs::StorageType::{Decimal, Float, Integer};
    plain
        .column
        .as_ref()
        .is_some_and(|c| matches!(c.field.storage, Integer | Float | Decimal))
}

/// A path of row groups and one of column groups.
type At = (Vec<Slot>, Vec<Slot>);

/// The answers of a groups statement by place.
struct Answers {
    cells: HashMap<At, Vec<Measured>>,
}

/// One dataset at work.
struct Work<'a> {
    groups: &'a Groups,
    rules: Rules,
    /// Per value, the first of its measures.
    first: Vec<usize>,
    names: Vec<BTreeMap<Slot, Name>>,
}

impl Work<'_> {
    fn measures(&self, bind: Bind<'_>) -> Vec<Measure> {
        self.groups
            .values
            .iter()
            .flat_map(|value| match &value.what {
                What::Plain(plain) => vec![measure(plain, bind)],
                What::Ratio(sides) => vec![measure(&sides.0, bind), measure(&sides.1, bind)],
                _ => Vec::new(),
            })
            .collect()
    }

    /// The group an answer's key is.
    fn slot(&mut self, key: usize, atom: Atom) -> Slot {
        match atom {
            Atom::NoAccess => Slot::NoAccess,
            Atom::Value { value: Value::Null, .. } => Slot::Empty,
            Atom::Value { raw, value } => {
                if self.groups.keys[key].cut.is_some() {
                    return value.as_u64().map_or(Slot::Empty, Slot::Place);
                }
                let slot = self.raw(key, raw);
                self.names[key].entry(slot.clone()).or_insert_with(|| Name {
                    value,
                    to: None,
                    label: None,
                });
                slot
            }
        }
    }

    /// A number may be spelled in two ways in two answers; its canonical text is one.
    fn raw(&self, key: usize, raw: String) -> Slot {
        Slot::Raw(match self.groups.keys[key].shown.kind {
            Kind::Number => canonical(&raw),
            _ => raw,
        })
    }

    /// The answers by place. A bucket outside `cuts` belongs to no group: the comparison's range
    /// may have more buckets than the range (K5).
    fn read(&mut self, statement: &Statement, answers: Vec<Group>, cuts: &[Option<Cuts>]) -> Answers {
        let mut cells = HashMap::new();
        for group in answers {
            let mut at: At = (Vec::new(), Vec::new());
            let mut fits = true;
            for (key, atom) in statement.sets[group.set].iter().zip(group.keys) {
                let slot = self.slot(*key, atom);
                if let (Slot::Place(place), Some(cuts)) = (&slot, &cuts[*key]) {
                    fits &= cuts.places.contains(place);
                }
                if *key < self.groups.row_keys {
                    &mut at.0
                } else {
                    &mut at.1
                }
                .push(slot);
            }
            if fits {
                cells.insert(at, group.measured);
            }
        }
        Answers { cells }
    }

    /// Writes `answers` into the line `row` stands for, or all lines but "Other".
    fn write(&self, grid: &mut Grid, answers: &Answers, sets: &BTreeSet<(usize, usize)>, role: Role, before: bool) {
        for row in 0..grid.rows.lines.len() {
            let line = grid.rows.lines[row].clone();
            if (line.role == Role::Other) != (role == Role::Other) {
                continue;
            }
            for column in 0..grid.columns.lines.len() {
                let path = grid.columns.lines[column].path.clone();
                if !sets.contains(&(line.path.len(), path.len())) {
                    continue;
                }
                let measured = answers.cells.get(&(line.path.clone(), path));
                for (place, value) in self.groups.values.iter().enumerate() {
                    let counted = counted(value, self.first[place], measured);
                    let (value, mixed) = self.value(value, self.first[place], measured);
                    let pair: &mut Pair = &mut grid.cells[row][column][place];
                    pair.set(before, value);
                    pair.mixed |= mixed;
                    pair.counted[usize::from(before)] = counted;
                }
            }
        }
    }

    /// A value of a cell; one with no record counts 0 and is otherwise empty.
    fn value(&self, value: &ValueOf, first: usize, measured: Option<&Vec<Measured>>) -> (Option<Datum>, bool) {
        let one = |plain: &Plain, place: usize| match measured.and_then(|m| m.get(place)) {
            Some(measured) => datum(plain, measured, &self.rules),
            None => {
                let counts = matches!(plain.function, Function::Count | Function::CountDistinct);
                (counts.then_some(Datum::Number(Decimal::ZERO)), false)
            }
        };
        match &value.what {
            What::Plain(plain) => one(plain, first),
            What::Ratio(sides) => {
                let ((n, a), (d, b)) = (one(&sides.0, first), one(&sides.1, first + 1));
                let ratio = n.zip(d).and_then(|(n, d)| {
                    let (n, d) = n.both(&d)?;
                    let ratio = if d.is_zero() { None } else { n.checked_div(d) }?;
                    Some(Datum::Number(rounded(ratio, self.rules.scale)))
                });
                (ratio, a || b)
            }
            _ => (None, false),
        }
    }
}

/// The records behind a measured value; a ratio stands on the fewer of its two sides.
fn counted(value: &ValueOf, first: usize, measured: Option<&Vec<Measured>>) -> u64 {
    let of = |place: usize| measured.and_then(|m| m.get(place)).map_or(0, |m| m.count);
    match value.what {
        What::Plain(_) => of(first),
        What::Ratio(_) => of(first).min(of(first + 1)),
        _ => 0,
    }
}

/// The paths of `keys` groups: those that occur, and every bucket beside every other key that
/// occurs. `None` when there are more than `max`.
fn filled(
    keys: &[Key],
    cuts: &[Option<Cuts>],
    occurring: &BTreeSet<Vec<Slot>>,
    max: u64,
) -> Option<BTreeSet<Vec<Slot>>> {
    let too_many = |out: &BTreeSet<Vec<Slot>>| out.len() as u64 > max;
    if cuts.iter().all(Option::is_none) {
        return (!too_many(occurring)).then(|| occurring.clone());
    }
    /// Whether two buckets of one field share a moment: a week and the month it is in.
    fn meet(keys: &[Key], cuts: &[Option<Cuts>], path: &[Slot], next: u64) -> bool {
        let level = path.len();
        let span = |key: usize, place: u64| {
            let cuts = cuts[key].as_ref()?;
            let at = cuts.places.iter().position(|p| *p == place)?;
            cuts.spans.get(at).copied()
        };
        path.iter().enumerate().all(|(key, slot)| {
            let Slot::Place(place) = slot else { return true };
            if keys[key].sql.column != keys[level].sql.column {
                return true;
            }
            match (span(key, *place), span(level, next)) {
                (Some(a), Some(b)) => a.0 < b.1 && b.0 < a.1,
                _ => true,
            }
        })
    }
    fn grow(
        keys: &[Key],
        cuts: &[Option<Cuts>],
        others: &[Slot],
        path: &mut Vec<Slot>,
        out: &mut BTreeSet<Vec<Slot>>,
        max: u64,
    ) -> bool {
        let level = path.len();
        if level == keys.len() {
            out.insert(path.clone());
            return out.len() as u64 <= max;
        }
        match &cuts[level] {
            Some(own) => own.places.iter().all(|place| {
                if !meet(keys, cuts, path, *place) {
                    return true;
                }
                path.push(Slot::Place(*place));
                let fits = grow(keys, cuts, others, path, out, max);
                path.pop();
                fits
            }),
            None => {
                let Some((next, rest)) = others.split_first() else {
                    return true;
                };
                path.push(next.clone());
                let fits = grow(keys, cuts, rest, path, out, max);
                path.pop();
                fits
            }
        }
    }
    let mut beside: BTreeSet<Vec<Slot>> = occurring
        .iter()
        .map(|path| {
            path.iter()
                .zip(cuts)
                .filter(|(_, cuts)| cuts.is_none())
                .map(|(slot, _)| slot.clone())
                .collect()
        })
        .collect();
    if cuts.iter().all(Option::is_some) {
        beside.insert(Vec::new());
    }
    let mut out = occurring.clone();
    for others in &beside {
        if !grow(keys, cuts, others, &mut Vec::new(), &mut out, max) {
            return None;
        }
    }
    (!too_many(&out)).then_some(out)
}

/// The grouping sets as (row keys, column keys): the groups, the totals that order them and are
/// printed, and with `subtotals` the outer groups under every column.
fn sets(rows: usize, columns: usize, subtotals: bool) -> BTreeSet<(usize, usize)> {
    let mut out = BTreeSet::from([(rows, columns)]);
    out.extend((0..=rows).map(|r| (r, 0)));
    out.extend((0..=columns).map(|c| (0, c)));
    if subtotals {
        out.extend((1..rows).map(|r| (r, columns)));
    }
    out
}

fn term(order: &Order) -> Term {
    match order.by {
        By::Key(_) => Term::Key {
            descending: order.descending,
        },
        By::Value(place) => Term::Value {
            place,
            descending: order.descending,
        },
    }
}

/// Only the records of one cell of another table: of the range, and of the comparison's (kn-dev
/// spec p11/03 R39).
#[derive(Clone, Debug, Default)]
pub(crate) struct Narrowed {
    pub now: Vec<Filter>,
    pub before: Vec<Filter>,
}

impl Narrowed {
    fn within(relation: &mut Relation, filters: &[Filter]) {
        if !filters.is_empty() {
            let all = relation.filter.take().into_iter().chain(filters.iter().cloned());
            relation.filter = Some(Filter::All(all.collect()));
        }
    }
}

/// Runs a `groups` dataset.
pub(crate) async fn groups<R: Reads>(
    groups: &Groups,
    narrowed: &Narrowed,
    values: &Values,
    facts: &Facts,
    reads: &mut R,
) -> Result<Outcome, Stopped<R::Error>> {
    let max = facts.limits.max_groups;
    let bind = Bind {
        values,
        clock: &facts.clock,
        in_max: facts.limits.in_max,
        compare: None,
    };
    let mut now = relation(&groups.rows, bind, facts);
    Narrowed::within(&mut now, &narrowed.now);
    let compared = groups
        .compare
        .and_then(|compare| Some((compare, comparable(groups, compare, bind)?)));
    let before = compared.map(|(compare, leaf)| {
        let bind = Bind {
            compare: Some(compare),
            ..bind
        };
        let mut before = relation(&groups.rows, bind, facts);
        Narrowed::within(&mut before, &narrowed.before);
        (before, leaf)
    });

    // 1. The dates to cut that no range bounds.
    let is_date = |key: &Key| key.shown.kind == Kind::Date;
    let calendar = |key: &Key| Calendar {
        // A date has no zone: it is the same day everywhere.
        zone: if is_date(key) {
            TimeZone::UTC
        } else {
            facts.clock.zone.clone()
        },
        week_start: facts.clock.week_start,
    };
    let mut bounds: Vec<Option<Bounds>> = groups
        .keys
        .iter()
        .map(|key| {
            matches!(key.cut, Some(Cut::Time(_)))
                .then(|| bounded(now.filter.as_ref(), key))
                .flatten()
        })
        .collect();
    let open: Vec<usize> = (0..groups.keys.len())
        .filter(|k| matches!(groups.keys[*k].cut, Some(Cut::Time(_))) && bounds[*k].is_none())
        .collect();
    if !open.is_empty() {
        let extent = Extent {
            relation: now.clone(),
            columns: open.iter().map(|k| groups.keys[*k].sql.column.clone()).collect(),
        };
        for (key, found) in open.iter().zip(reads.extent(&extent).await?) {
            let date = is_date(&groups.keys[*key]);
            bounds[*key] = found.and_then(|(low, high)| {
                Some(Bounds {
                    lower: filter::point(&low, date)?,
                    upper: filter::point(&high, date)?,
                    upper_inclusive: true,
                })
            });
        }
    }
    let mut units: Vec<Option<Cut>> = Vec::new();
    let mut cuts: Vec<Option<Cuts>> = Vec::new();
    for (key, bounds) in groups.keys.iter().zip(&bounds) {
        let (unit, own) = match &key.cut {
            None => (None, None),
            Some(Cut::Edges(edges)) => (key.cut.clone(), Some(edges_of(edges))),
            Some(Cut::Time(unit)) => {
                let calendar = calendar(key);
                let unit = unit.unwrap_or_else(|| {
                    bounds
                        .as_ref()
                        .map_or(Unit::Day, |b| buckets::auto(b, &calendar, facts.limits.auto_buckets))
                });
                let Some(own) = time_cuts(bounds.as_ref(), unit, &calendar, is_date(key), max) else {
                    return Ok(Outcome::TooLarge(max));
                };
                (Some(Cut::Time(Some(unit))), Some(own))
            }
        };
        units.push(unit);
        cuts.push(own);
    }
    // The comparison's buckets of the compared field; any other key keeps the range's.
    let mut cuts_before = cuts.clone();
    if let Some((relation, leaf)) = &before {
        for (k, key) in groups.keys.iter().enumerate() {
            let same = key.sql.column.part == leaf.part && key.sql.column.field.name == leaf.field.name;
            if let (true, Some(Cut::Time(Some(unit)))) = (same, &units[k]) {
                let bounds = bounded(relation.filter.as_ref(), key);
                match time_cuts(bounds.as_ref(), *unit, &calendar(key), is_date(key), max) {
                    Some(own) => cuts_before[k] = Some(own),
                    None => return Ok(Outcome::TooLarge(max)),
                }
            }
        }
    }

    let mut currencies = BTreeMap::new();
    for table in groups.values.iter().flat_map(|v| match &v.what {
        What::Plain(plain) => vec![&plain.table],
        What::Ratio(sides) => vec![&sides.0.table, &sides.1.table],
        _ => Vec::new(),
    }) {
        currencies.extend(
            table
                .iter()
                .flat_map(|t| t.iter())
                .map(|(code, c)| (code.clone(), c.exponent)),
        );
    }
    let mut first = Vec::new();
    let mut count = 0;
    for value in &groups.values {
        first.push(count);
        count += match value.what {
            What::Plain(_) => 1,
            What::Ratio(..) => 2,
            _ => 0,
        };
    }
    let mut work = Work {
        groups,
        rules: Rules::new(facts, currencies.clone()),
        first,
        names: cuts
            .iter()
            .map(|cuts| {
                cuts.as_ref()
                    .map_or_else(BTreeMap::new, |c| names(c, &facts.clock.zone))
            })
            .collect(),
    };
    let measures = work.measures(bind);
    let sql_keys = |cuts: &[Option<Cuts>]| -> Vec<SqlKey> {
        groups
            .keys
            .iter()
            .zip(cuts)
            .map(|(key, cuts)| SqlKey {
                bins: cuts.as_ref().map(|c| c.bins.clone()),
                ..key.sql.clone()
            })
            .collect()
    };

    // 2. The first groups, when the database can choose them (R37).
    let (n, m) = (groups.row_keys, groups.keys.len() - groups.row_keys);
    let outer_terms = groups
        .row_keys()
        .first()
        .map(|key| check::terms(&groups.sort, &groups.values, key, 0))
        .unwrap_or_default();
    let limit = groups.limit.filter(|_| n > 0);
    let mut chosen: Option<Vec<Pick>> = None;
    let mut more = false;
    if let (Some(limit), Some(key)) = (limit, groups.row_keys().first()) {
        let mut order = Vec::new();
        let mut read = Vec::new();
        let chooses = key.cut.is_none()
            && outer_terms.iter().all(|term| match term.by {
                By::Key(_) => {
                    order.push(TopOrder {
                        measure: None,
                        descending: term.descending,
                    });
                    true
                }
                By::Value(place) => {
                    let plain = matches!(groups.values[place].what, What::Plain(_));
                    if plain {
                        order.push(TopOrder {
                            measure: Some(read.len()),
                            descending: term.descending,
                        });
                        read.push(measures[work.first[place]].clone());
                    }
                    plain
                }
            });
        if chooses {
            let top = Top {
                relation: now.clone(),
                key: key.sql.clone(),
                measures: read,
                order,
                limit: limit.rows + 1,
            };
            let mut picks = reads.top(&top).await?;
            more = picks.len() as u64 > limit.rows;
            picks.truncate(usize::try_from(limit.rows).unwrap_or(usize::MAX));
            chosen = Some(picks);
        }
    }

    // 3. The groups, and the comparison's.
    let shape = sets(n, m, groups.totals.subtotals);
    let as_keys = |shape: &BTreeSet<(usize, usize)>| -> Vec<Vec<usize>> {
        shape.iter().map(|(r, c)| (0..*r).chain(n..n + c).collect()).collect()
    };
    let statement = |relation: &Relation, cuts: &[Option<Cuts>], measures: Vec<Measure>, outer: Outer, shape| {
        let sets = as_keys(shape);
        Statement {
            relation: relation.clone(),
            keys: sql_keys(cuts),
            measures,
            limit: max.saturating_add(1).saturating_mul(sets.len() as u64),
            sets,
            outer,
        }
    };
    let full = n + m;
    let too_large = |statement: &Statement, answers: &[Group]| {
        answers.len() as u64 >= statement.limit
            || (full > 0 && answers.iter().filter(|g| statement.sets[g.set].len() == full).count() as u64 > max)
    };
    let outer = chosen.clone().map_or(Outer::All, Outer::Only);
    let current = statement(&now, &cuts, measures.clone(), outer.clone(), &shape);
    let answers = reads.groups(&current).await?;
    if too_large(&current, &answers) {
        return Ok(Outcome::TooLarge(max));
    }
    let answers = work.read(&current, answers, &cuts);
    let answers_before = match &before {
        None => None,
        Some((relation, _)) => {
            let compare = Bind {
                compare: groups.compare,
                ..bind
            };
            let statement = statement(relation, &cuts_before, work.measures(compare), outer, &shape);
            let answers = reads.groups(&statement).await?;
            if too_large(&statement, &answers) {
                return Ok(Outcome::TooLarge(max));
            }
            Some(work.read(&statement, answers, &cuts))
        }
    };

    // 4. The table.
    let paths = |rows: bool| -> BTreeSet<Vec<Slot>> {
        let of = |answers: &Answers| -> BTreeSet<Vec<Slot>> {
            answers
                .cells
                .keys()
                .map(|at| if rows { &at.0 } else { &at.1 })
                .filter(|path| path.len() == if rows { n } else { m })
                .cloned()
                .collect()
        };
        let mut out = of(&answers);
        let outer: BTreeSet<Option<Slot>> = out.iter().map(|path| path.first().cloned()).collect();
        // A group with records only in the comparison's range is a row too, but not one of the
        // first n of the range.
        out.extend(
            answers_before
                .iter()
                .flat_map(of)
                .filter(|path| !rows || limit.is_none() || outer.contains(&path.first().cloned())),
        );
        out
    };
    let (row_cuts, column_cuts) = cuts.split_at(n);
    let (Some(rows), Some(columns)) = (
        filled(groups.row_keys(), row_cuts, &paths(true), max),
        filled(groups.column_keys(), column_cuts, &paths(false), max),
    ) else {
        return Ok(Outcome::TooLarge(max));
    };
    if (rows.len() as u64).saturating_mul((columns.len() as u64).max(1)) > max {
        return Ok(Outcome::TooLarge(max));
    }
    let heading = |key: usize| Heading {
        kind: groups.keys[key].shown.kind,
        options: groups.keys[key].sql.options.clone(),
        seen: Vec::new(),
        names: work.names[key].clone(),
    };
    let mut grid = Grid::new(
        Axis::new((0..n).map(heading).collect(), rows),
        Axis::new((n..full).map(heading).collect(), columns),
        groups.values.len(),
    );
    work.write(&mut grid, &answers, &shape, Role::Group, false);
    if let Some(answers) = &answers_before {
        work.write(&mut grid, answers, &shape, Role::Group, true);
    }
    let has_before = answers_before.is_some();
    calc::fill(&mut grid, &groups.values, &work.rules, Pass::BeforeOrder, has_before);
    let row_terms = |level: usize| -> Vec<Term> {
        check::terms(&groups.sort, &groups.values, &groups.keys[level], level)
            .iter()
            .map(term)
            .collect()
    };
    let column_terms = |level: usize| -> Vec<Term> {
        check::terms(&[], &groups.values, &groups.keys[n + level], level)
            .iter()
            .map(term)
            .collect()
    };
    grid.arrange(&row_terms, &column_terms);

    // 5. The limit, and "Other".
    if let (Some(limit), None) = (limit, &chosen) {
        let mut outer = grid.rows.outer();
        // The order of a group's own line is the order of the groups.
        more = outer.len() as u64 > limit.rows;
        outer.truncate(usize::try_from(limit.rows).unwrap_or(usize::MAX));
        grid.keep_outer(&outer);
        chosen = Some(outer.iter().map(pick).collect());
    }
    let spans = |cuts: &[Option<Cuts>]| {
        cuts.iter()
            .map(|cuts| {
                cuts.iter()
                    .flat_map(|cuts| cuts.places.iter().copied().zip(cuts.spans.iter().copied()))
                    .collect()
            })
            .collect()
    };
    let source = Source {
        relation: now.clone(),
        keys: sql_keys(&cuts),
        keys_before: sql_keys(&cuts_before),
        spans: spans(&cuts),
        chosen: chosen.clone(),
    };
    let other = more && limit.is_some_and(|limit| limit.other);
    if other {
        let rest = BTreeSet::from([(0, m), (0, 0)]);
        let picks = chosen.unwrap_or_default();
        add_line(&mut grid, groups.values.len());
        let mut runs = vec![(&now, &cuts, measures, false)];
        if let Some((relation, _)) = &before {
            let compare = Bind {
                compare: groups.compare,
                ..bind
            };
            runs.push((relation, &cuts_before, work.measures(compare), true));
        }
        for (relation, own, measures, is_before) in runs {
            let statement = statement(relation, own, measures, Outer::Except(picks.clone()), &rest);
            let answers = reads.groups(&statement).await?;
            let answers = work.read(&statement, answers, &cuts);
            work.write(&mut grid, &answers, &rest, Role::Other, is_before);
        }
    }
    calc::fill(&mut grid, &groups.values, &work.rules, Pass::Final, has_before);

    label(&mut grid, groups, reads).await?;
    let columns_of = |range: std::ops::Range<usize>| -> Vec<Value> {
        range
            .map(|k| check::column(&groups.keys[k].shown, check::bucket(units[k].as_ref())))
            .collect()
    };
    Ok(Outcome::Table(Box::new(Table {
        row_keys: columns_of(0..n),
        column_keys: columns_of(n..full),
        values: groups.values.clone(),
        grid,
        totals: groups.totals,
        hidden: groups.hidden,
        limited: groups.rows.limited,
        left_out: groups.compare.is_some() && !has_before,
        covers_all: more && !other && groups.totals.rows,
        more,
        compared: has_before,
        currencies,
        source: Some(Box::new(source)),
    })))
}

/// The group's name in a statement.
pub(crate) fn pick(slot: &Slot) -> Pick {
    match slot {
        Slot::Place(place) => Pick::Raw(place.to_string()),
        Slot::Raw(raw) => Pick::Raw(raw.clone()),
        Slot::NoAccess => Pick::NoAccess,
        Slot::Empty => Pick::Empty,
    }
}

/// Adds the line of the groups left out, before the total.
fn add_line(grid: &mut Grid, values: usize) {
    let place = grid.rows.total().unwrap_or(grid.rows.lines.len());
    grid.rows.lines.insert(
        place,
        Line {
            role: Role::Other,
            path: Vec::new(),
        },
    );
    let cells = vec![vec![Pair::default(); values]; grid.columns.lines.len()];
    grid.cells.insert(place, cells);
}

/// Whether a value's label is the host's to give: an option, a record, yes and no.
fn asks(kind: Kind) -> bool {
    matches!(kind, Kind::Picklist | Kind::Reference | Kind::Boolean)
}

/// A key's text as its label. A date has none: how one reads is its reader's (R35).
fn plain_label(kind: Kind, value: &Value) -> Option<String> {
    match value {
        _ if matches!(kind, Kind::Date | Kind::Datetime) => None,
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

/// Reads the labels of the groups that are left (R35).
async fn label<R: Reads>(grid: &mut Grid, groups: &Groups, reads: &mut R) -> Result<(), Stopped<R::Error>> {
    let mut wanted = Vec::new();
    let mut places = Vec::new();
    for (key, of) in groups.keys.iter().enumerate() {
        let (axis, level) = if key < groups.row_keys {
            (&mut grid.rows, key)
        } else {
            (&mut grid.columns, key - groups.row_keys)
        };
        let used: BTreeSet<Slot> = axis
            .lines
            .iter()
            .filter_map(|line| line.path.get(level).cloned())
            .collect();
        let heading = &mut axis.headings[level];
        if used.contains(&Slot::Empty) {
            heading.names.insert(Slot::Empty, Name::default());
        }
        heading.names.retain(|slot, _| used.contains(slot));
        let mut slots = Vec::new();
        let mut values = Vec::new();
        for (slot, name) in &mut heading.names {
            if name.value.is_null() && *slot == Slot::Empty || (name.label.is_none() && asks(of.shown.kind)) {
                slots.push(slot.clone());
                values.push(name.value.clone());
            } else if name.label.is_none() {
                name.label = plain_label(of.shown.kind, &name.value);
            }
        }
        if let (false, Some((collection, field))) = (values.is_empty(), &of.shown.source) {
            wanted.push(Labels {
                collection: collection.clone(),
                field: field.clone(),
                values,
            });
            places.push((key, slots));
        }
    }
    if wanted.is_empty() {
        return Ok(());
    }
    for ((key, slots), labels) in places.into_iter().zip(reads.labels(&wanted).await?) {
        let heading = if key < groups.row_keys {
            &mut grid.rows.headings[key]
        } else {
            &mut grid.columns.headings[key - groups.row_keys]
        };
        for (slot, label) in slots.into_iter().zip(labels) {
            if let Some(name) = heading.names.get_mut(&slot) {
                name.label = Some(label);
            }
        }
    }
    Ok(())
}

/// Runs a `records` dataset.
pub(crate) async fn records<R: Reads>(
    records: &Records,
    values: &Values,
    facts: &Facts,
    reads: &mut R,
) -> Result<Outcome, Stopped<R::Error>> {
    let bind = Bind {
        values,
        clock: &facts.clock,
        in_max: facts.limits.in_max,
        compare: None,
    };
    let detail = Detail {
        relation: relation(&records.rows, bind, facts),
        within: Vec::new(),
        fields: &records.fields,
        order: records.order.clone(),
        limit: records.limit,
        hidden: records.hidden,
        limited: records.rows.limited,
    };
    detail.read(facts, reads).await.map(Outcome::List)
}

/// A detail list to read: a `records` dataset, or the records of a cell.
pub(crate) struct Detail<'a> {
    pub relation: Relation,
    pub within: Vec<(SqlKey, Outer)>,
    pub fields: &'a [(Shown, Listed, Option<crate::sound::Money>)],
    pub order: Vec<(usize, bool)>,
    pub limit: Option<u64>,
    pub hidden: Hidden,
    pub limited: bool,
}

impl Detail<'_> {
    /// The list with no row: a cell that is no longer there.
    pub(crate) fn empty(&self) -> List {
        self.list(Vec::new(), false)
    }

    fn list(&self, rows: Vec<Value>, more: bool) -> List {
        List {
            fields: self
                .fields
                .iter()
                .map(|(shown, _, _)| check::column(shown, None))
                .collect(),
            rows,
            more,
            hidden: self.hidden,
            limited: self.limited,
        }
    }

    /// Reads the list.
    pub(crate) async fn read<R: Reads>(self, facts: &Facts, reads: &mut R) -> Result<List, Stopped<R::Error>> {
        let most = self
            .limit
            .unwrap_or(facts.limits.max_records)
            .min(facts.limits.max_records);
        let statement = Rows {
            relation: self.relation.clone(),
            within: self.within.clone(),
            fields: self
                .fields
                .iter()
                .map(|(_, listed, _)| listed.clone())
                .collect::<Vec<Listed>>(),
            order: self.order.clone(),
            limit: most.saturating_add(1),
        };
        let mut rows = reads.records(&statement).await?;
        let more = rows.len() as u64 > most;
        rows.truncate(usize::try_from(most).unwrap_or(usize::MAX));

        // Each cell as `Ok(value)`, `Err` for a record the caller cannot open.
        let mut cells: Vec<Vec<Result<Name, ()>>> = Vec::with_capacity(rows.len());
        for row in &rows {
            let mut out = Vec::with_capacity(row.cells.len());
            for ((atom, code), (_, _, money)) in row.cells.iter().zip(self.fields) {
                out.push(match atom {
                    Atom::NoAccess => Err(()),
                    Atom::Value { value, .. } => Ok(Name {
                        value: match money {
                            Some(money) => {
                                amount(value, code.as_ref().or(money.fixed.as_ref()), money).unwrap_or(Value::Null)
                            }
                            None => value.clone(),
                        },
                        ..Name::default()
                    }),
                });
            }
            cells.push(out);
        }
        let mut wanted = Vec::new();
        let mut places = Vec::new();
        for (i, (shown, _, _)) in self.fields.iter().enumerate() {
            let Some((collection, field)) = shown.source.as_ref().filter(|_| asks(shown.kind)) else {
                continue;
            };
            let mut values: Vec<Value> = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for name in cells.iter().filter_map(|row| row[i].as_ref().ok()) {
                if !name.value.is_null() && seen.insert(name.value.to_string()) {
                    values.push(name.value.clone());
                }
            }
            if !values.is_empty() {
                places.push((i, values.clone()));
                wanted.push(Labels {
                    collection: collection.clone(),
                    field: field.clone(),
                    values,
                });
            }
        }
        if !wanted.is_empty() {
            for ((i, values), labels) in places.into_iter().zip(reads.labels(&wanted).await?) {
                let labels: HashMap<String, String> = values.iter().map(Value::to_string).zip(labels).collect();
                for name in cells.iter_mut().filter_map(|row| row[i].as_mut().ok()) {
                    name.label = labels.get(&name.value.to_string()).cloned();
                }
            }
        }
        let rows = rows
            .iter()
            .zip(cells)
            .map(|(row, cells)| {
                let cells: Vec<Value> = cells
                    .into_iter()
                    .map(|cell| match cell {
                        Err(()) => json!({"state": "noAccess"}),
                        Ok(name) => match name.label {
                            Some(label) => json!({"value": name.value, "label": label}),
                            None => json!({"value": name.value}),
                        },
                    })
                    .collect();
                json!({"id": row.id, "cells": cells})
            })
            .collect();
        Ok(self.list(rows, more))
    }
}

/// A stored amount as `{amount, currency}`.
fn amount(value: &Value, code: Option<&String>, money: &crate::sound::Money) -> Option<Value> {
    let minor: i128 = value.as_str()?.parse().ok()?;
    let code = code?;
    Some(Datum::money(minor, money.table.exponent(code)?, code)?.json())
}

#[cfg(test)]
mod tests;
