//! Facts for a summary (kn-dev spec p11/03 R31, R32): what a model gets of a finished report in
//! place of its tables. Each is one printed figure with its group, its change and its part of the
//! whole. None stands on few records, on one record's own value or on a personal field, and a
//! personal label goes as a code. **Security path.**

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use core_query::report::{Function, Scoped};

use crate::access::{Asking, Facts, Kind};
use crate::check;
use crate::datum::{Datum, rounded};
use crate::personal;
use crate::plan::Table;
use crate::run::Outcome;
use crate::shape::{Pair, Role, Slot};
use crate::sound::{Blend, Body, Cut, Formula, Groups, Key, Plain, Sound, ValueOf, What};

/// The most characters of a label that is sent.
const LABEL: usize = 80;
/// How many of the largest groups, the smallest, and the biggest rises and falls.
const LARGEST: usize = 5;
const SMALLEST: usize = 3;
const MOVED: usize = 3;

/// What may be a fact.
#[derive(Clone, Debug)]
pub struct Rules {
    /// `reports.ai.min-group-records`.
    pub min_records: u64,
    /// `reports.ai.max-facts`.
    pub max_facts: usize,
    /// `reports.ai.leave-out-personal`.
    pub leave_out_personal: bool,
    /// The datasets the report's summary is about; every one for `None`.
    pub datasets: Option<Vec<String>>,
}

/// One part of a fact's label.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    /// What the model reads: the label, or a code for a personal one.
    pub sent: String,
    /// The key's column, as the result writes it.
    pub column: Value,
    /// The group, as the result writes it.
    pub key: Value,
}

/// What a fact is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum About {
    /// All of it.
    Total,
    /// One group.
    Group,
    /// One period.
    Period,
    /// The last whole period against the first.
    Trend,
}

/// Which way a value went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    /// More than before.
    Rose,
    /// Less.
    Fell,
    /// The same.
    Unchanged,
}

/// One fact.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fact {
    /// `f12`.
    pub code: String,
    /// The dataset's title, or its key.
    pub dataset: String,
    /// The value's column, as the result writes it.
    pub measure: Value,
    /// What it is about.
    pub kind: About,
    /// The group; none for a total.
    pub label: Vec<Part>,
    /// The first period of a trend.
    pub from: Vec<Part>,
    /// The figure.
    pub value: Value,
    /// The comparison's, or a trend's first.
    pub previous: Option<Value>,
    /// The size of the change, without a sign.
    pub change: Option<Value>,
    /// The size of the change as a part of `previous`.
    pub change_ratio: Option<Value>,
    /// Which way.
    pub direction: Option<Direction>,
    /// The part of the total.
    pub share: Option<Value>,
    /// The part of the total's change.
    pub share_of_change: Option<Value>,
    /// The largest of its siblings, those that are no fact included.
    pub highest: bool,
    /// The smallest.
    pub lowest: bool,
    /// The period has not ended.
    pub running: bool,
}

/// The facts of a run.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Gathered {
    /// The facts.
    pub facts: Vec<Fact>,
    /// Something of the report was hidden from its reader (R36).
    pub partial: bool,
}

impl Fact {
    /// What the model reads: no real label of a personal field.
    pub fn sent(&self) -> Value {
        let joined = |parts: &[Part]| {
            parts
                .iter()
                .map(|part| part.sent.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut out = Map::new();
        let mut put = |name: &str, value: Value| out.insert(name.to_owned(), value);
        put("code", json!(self.code));
        put("table", json!(self.dataset));
        put(
            "measure",
            json!(cut(self.measure["label"].as_str().unwrap_or_default())),
        );
        put("about", json!(self.kind));
        if !self.label.is_empty() {
            put("label", json!(joined(&self.label)));
        }
        if !self.from.is_empty() {
            put("from", json!(joined(&self.from)));
        }
        put("value", self.value.clone());
        for (name, value) in [
            ("previous", &self.previous),
            ("change", &self.change),
            ("changeRatio", &self.change_ratio),
            ("share", &self.share),
            ("shareOfChange", &self.share_of_change),
        ] {
            if let Some(value) = value {
                put(name, value.clone());
            }
        }
        if let Some(direction) = self.direction {
            put("direction", json!(direction));
        }
        for (name, holds) in [
            ("highest", self.highest),
            ("lowest", self.lowest),
            ("notEnded", self.running),
        ] {
            if holds {
                put(name, json!(true));
            }
        }
        Value::Object(out)
    }
}

/// `text` on one line, cut to [`LABEL`] characters.
fn cut(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    text.chars().take(LABEL).collect()
}

/// A key of a table, for its facts.
struct Heading {
    column: Value,
    personal: bool,
    /// A calendar bucket, or a date as it is.
    time: bool,
    /// The field, for one code per personal value.
    field: String,
}

/// A table ready to be told: which of its values may be facts.
struct Told<'a> {
    title: String,
    table: &'a Table,
    /// The row keys, then the column keys.
    rows: Vec<Heading>,
    columns: Vec<Heading>,
    /// Per value: `None` for one that makes no fact, else whether its parts add up.
    values: Vec<Option<bool>>,
}

/// Whether each group of `key` is one record: it is what the root is called, or unique.
fn is_a_record(root: &Scoped, key: &Key) -> bool {
    let name = &key.sql.column.field.name;
    key.cut.is_none()
        && key.sql.column.part == 0
        && (name == "id"
            || root.collection.spec.display_field.as_ref() == Some(name)
            || root
                .collection
                .field(name)
                .is_some_and(core_model::Field::has_unique_index))
}

/// Whether the groups are a list of records: one key names one record each.
fn lists_records(groups: &Groups) -> bool {
    groups.keys.iter().any(|key| is_a_record(&groups.rows.root, key))
}

impl Sound {
    /// The datasets whose rows are records, each by its key: detail lists, groups by what names one
    /// record each, and blends of such (kn-dev spec p11/05 R17, R18). It is the root's own name,
    /// number or other unique field that is caught: not a related record's, nor a field that
    /// happens to differ in every record.
    pub fn records(&self) -> Vec<String> {
        let lists = |dataset: &crate::sound::Dataset| match &dataset.body {
            Body::Records(_) => true,
            Body::Groups(groups) => groups.as_ref().is_ok_and(|groups| lists_records(groups)),
            Body::Blend(_) => false,
        };
        let blends = |dataset: &crate::sound::Dataset| match &dataset.body {
            Body::Blend(blend) => blend.of.iter().filter_map(|at| self.datasets.get(*at)).any(lists),
            _ => false,
        };
        let found = self.datasets.iter().filter(|one| lists(one) || blends(one));
        found.map(|dataset| dataset.key.clone()).collect()
    }

    /// The keys of every dataset, in order.
    pub fn keys(&self) -> Vec<String> {
        self.datasets.iter().map(|dataset| dataset.key.clone()).collect()
    }

    /// The most rows the detail list `key` says itself it has.
    pub fn own_limit(&self, key: &str) -> Option<u64> {
        let dataset = self.datasets.iter().find(|dataset| dataset.key == key)?;
        match &dataset.body {
            Body::Records(Ok(records)) => records.limit,
            _ => None,
        }
    }
}

/// Whether a function's answer is made of many records, and whether parts of it add up.
fn plain(asking: &Asking<'_>, groups: &Groups, plain: &Plain, leave_out: bool) -> Option<bool> {
    let adds = match plain.function {
        Function::Count | Function::Sum => true,
        Function::CountDistinct | Function::Avg => false,
        Function::Min | Function::Max | Function::Median | Function::Percentile(_) => return None,
    };
    let personal = |column| personal::column(asking, &groups.rows.root, &groups.rows.joins, column);
    if leave_out && plain.column.as_ref().is_some_and(personal) {
        return None;
    }
    Some(adds)
}

/// Whether `value` may be a fact, and whether parts of it add up.
fn tells(asking: &Asking<'_>, groups: &Groups, value: &ValueOf, leave_out: bool) -> Option<bool> {
    match &value.what {
        What::Plain(of) => plain(asking, groups, of, leave_out),
        What::Ratio(sides) => {
            plain(asking, groups, &sides.0, leave_out)?;
            plain(asking, groups, &sides.1, leave_out)?;
            Some(false)
        }
        What::Calc(Formula::Expression(_, names)) => {
            for (name, _) in names {
                let of = groups.values.iter().find(|other| other.shown.key == *name)?;
                tells(asking, groups, of, leave_out)?;
            }
            (!names.is_empty()).then_some(false)
        }
        What::Calc(Formula::Function(..)) | What::From(..) => None,
    }
}

/// The records behind a cell's value; a formula stands on the fewest of what it reads.
fn stood(values: &[ValueOf], cell: &[Pair], place: usize, before: usize) -> u64 {
    match values.get(place).map(|value| &value.what) {
        Some(What::Calc(Formula::Expression(_, names))) => names
            .iter()
            .map(|(name, _)| {
                let of = values.iter().position(|value| value.shown.key == *name);
                of.map_or(0, |of| stood(values, cell, of, before))
            })
            .min()
            .unwrap_or(0),
        Some(What::Calc(Formula::Function(..))) | None => 0,
        Some(_) => cell.get(place).map_or(0, |pair| pair.counted[before]),
    }
}

fn heading(asking: &Asking<'_>, groups: &Groups, key: &Key, column: &Value) -> Heading {
    let source = key.shown.source.clone().unwrap_or_default();
    Heading {
        column: column.clone(),
        personal: personal::column(asking, &groups.rows.root, &groups.rows.joins, &key.sql.column),
        time: matches!(key.cut, Some(Cut::Time(_))) || matches!(key.shown.kind, Kind::Date | Kind::Datetime),
        field: format!("{}.{}", source.0, source.1),
    }
}

/// A `groups` dataset; `None` when its groups are records.
fn groups<'a>(
    asking: &Asking<'_>,
    title: String,
    groups: &Groups,
    table: &'a Table,
    leave_out: bool,
) -> Option<Told<'a>> {
    if lists_records(groups) {
        return None;
    }
    let headings = |keys: &[Key], columns: &[Value]| {
        keys.iter()
            .zip(columns)
            .map(|(key, column)| heading(asking, groups, key, column))
            .collect()
    };
    Some(Told {
        title,
        table,
        rows: headings(groups.row_keys(), &table.row_keys),
        columns: headings(groups.column_keys(), &table.column_keys),
        values: groups
            .values
            .iter()
            .map(|value| tells(asking, groups, value, leave_out))
            .collect(),
    })
}

/// A blend: a key is personal when it is in any member, and a member that lists records stops it.
fn blend<'a>(
    asking: &Asking<'_>,
    title: String,
    blend: &Blend,
    sound: &Sound,
    table: &'a Table,
    leave_out: bool,
) -> Option<Told<'a>> {
    let member = |j: usize| -> Option<&Groups> {
        match &sound.datasets.get(*blend.of.get(j)?)?.body {
            Body::Groups(Ok(groups)) if !blend.closed[j] => Some(groups),
            _ => None,
        }
    };
    let open: Vec<(usize, &Groups)> = (0..blend.of.len()).filter_map(|j| Some((j, member(j)?))).collect();
    let (first, head) = open.first()?;
    if open.iter().any(|(_, groups)| lists_records(groups)) {
        return None;
    }
    let places = crate::blend::places(blend, *first, head.row_keys);
    let rows = head
        .row_keys()
        .iter()
        .zip(&table.row_keys)
        .enumerate()
        .map(|(level, (key, column))| {
            let mut out = heading(asking, head, key, column);
            for (j, groups) in &open {
                let other = places.get(level).and_then(|on| groups.keys.get(*on.get(*j)?));
                out.personal |= other.is_none_or(|key| heading(asking, groups, key, column).personal);
            }
            out
        })
        .collect();
    let values = blend.values.iter().map(|value| {
        let of = |value: &ValueOf| -> Option<bool> {
            let What::From(j, name) = &value.what else { return None };
            let groups = member(*j)?;
            let own = groups.values.iter().find(|value| value.shown.key == *name)?;
            // A formula's records are counted in its own dataset only.
            matches!(own.what, What::Plain(_) | What::Ratio(_))
                .then(|| tells(asking, groups, own, leave_out))
                .flatten()
        };
        match &value.what {
            What::From(..) => of(value),
            What::Calc(Formula::Expression(_, names)) => {
                for (name, _) in names {
                    of(blend.values.iter().find(|other| other.shown.key == *name)?)?;
                }
                (!names.is_empty()).then_some(false)
            }
            _ => None,
        }
    });
    Some(Told {
        title,
        table,
        rows,
        columns: Vec::new(),
        values: values.collect(),
    })
}

/// The codes of personal values: one value has one code in every table.
#[derive(Default)]
struct Codes(BTreeMap<(String, String), usize>);

impl Codes {
    fn of(&mut self, field: &str, value: &Value) -> String {
        let next = self.0.len() + 1;
        let place = *self.0.entry((field.to_owned(), value.to_string())).or_insert(next);
        format!("Group {place}")
    }
}

/// How much a fact is wanted when not all fit: the smaller, the sooner.
type Weight = (u8, usize);

/// The facts of the datasets `printed`.
pub(crate) fn gather(
    sound: &Sound,
    printed: &BTreeSet<usize>,
    outcomes: &[Option<Outcome>],
    facts: &Facts,
    rules: &Rules,
) -> Gathered {
    let asking = Asking::new(facts);
    let mut out = Gathered::default();
    let mut found: Vec<(Weight, usize, Fact)> = Vec::new();
    let mut codes = Codes::default();
    for place in printed {
        let (Some(dataset), Some(outcome)) = (
            sound.datasets.get(*place),
            outcomes.get(*place).and_then(Option::as_ref),
        ) else {
            continue;
        };
        if rules.datasets.as_ref().is_some_and(|only| !only.contains(&dataset.key)) {
            continue;
        }
        let table = match outcome {
            Outcome::Table(table) => table,
            Outcome::Refused | Outcome::NoAccess => {
                out.partial = true;
                continue;
            }
            _ => continue,
        };
        let hidden = table.hidden;
        out.partial |= hidden.rows + hidden.columns + hidden.values > 0 || table.limited;
        let title = cut(dataset.title.as_ref().unwrap_or(&dataset.key));
        let told = match &dataset.body {
            Body::Groups(Ok(own)) => groups(&asking, title, own, table, rules.leave_out_personal),
            Body::Blend(own) => blend(&asking, title, own, sound, table, rules.leave_out_personal),
            _ => None,
        };
        let Some(told) = told else { continue };
        for value in 0..told.values.len() {
            if let Some(adds) = told.values[value] {
                told.value(value, adds, facts, rules, &mut codes, &mut found);
            }
        }
    }
    // The most wanted of every table before the rest of one.
    found.sort_by_key(|(weight, order, _)| (*weight, *order));
    found.truncate(rules.max_facts);
    found.sort_by_key(|(_, order, _)| *order);
    out.facts = found
        .into_iter()
        .enumerate()
        .map(|(place, (_, _, fact))| Fact {
            code: format!("f{}", place + 1),
            ..fact
        })
        .collect();
    out
}

/// One printed figure of a series.
struct Point<'a> {
    row: usize,
    column: usize,
    pair: &'a Pair,
    /// The records behind it, now and before.
    records: [u64; 2],
    /// Its value may leave, now and before.
    stands: bool,
    has_before: bool,
}

impl Told<'_> {
    fn point(&self, row: usize, column: usize, value: usize, min: u64) -> Point<'_> {
        let cell = &self.table.grid.cells[row][column];
        let [now, before] = [0, 1].map(|before| stood(&self.table.values, cell, value, before));
        let compared = self.table.compared;
        Point {
            row,
            column,
            pair: &cell[value],
            records: [now, if compared { before } else { 0 }],
            stands: now >= min && (!compared || before == 0 || before >= min) && cell[value].now.is_some(),
            has_before: compared && before >= min,
        }
    }

    /// The label of a line pair; `None` for one with a group the reader cannot open.
    fn label(&self, row: usize, column: usize, leave_out: bool, codes: &mut Codes) -> Option<Vec<Part>> {
        let grid = &self.table.grid;
        let mut out = Vec::new();
        for (axis, line, headings) in [(&grid.rows, row, &self.rows), (&grid.columns, column, &self.columns)] {
            for ((slot, names), heading) in axis.lines[line].path.iter().zip(&axis.headings).zip(headings) {
                if *slot == Slot::NoAccess {
                    return None;
                }
                let key = names.json(slot);
                let sent = if leave_out && heading.personal {
                    codes.of(&heading.field, &key["value"])
                } else {
                    // A date has no label; the model reads its key.
                    let text = key["label"].as_str().or_else(|| key["value"].as_str());
                    let text = text.map(cut).unwrap_or_default();
                    match heading.column["bucket"].as_str() {
                        Some(unit) => format!("{text} ({unit})"),
                        None => text,
                    }
                };
                out.push(Part {
                    sent,
                    column: heading.column.clone(),
                    key,
                });
            }
        }
        Some(out)
    }

    /// Whether the period of a line has not ended.
    fn running(&self, rows: bool, line: usize, facts: &Facts) -> bool {
        let grid = &self.table.grid;
        let (axis, key) = if rows {
            (&grid.rows, 0)
        } else {
            (&grid.columns, self.rows.len())
        };
        let Some(Slot::Place(place)) = axis.lines[line].path.first() else {
            return false;
        };
        let spans = self.table.source.as_ref().and_then(|source| source.spans.get(key));
        let Some((_, end)) = spans.and_then(|spans| spans.get(place)) else {
            return false;
        };
        let end = end.text();
        match end.parse::<jiff::Timestamp>() {
            Ok(end) => end > facts.clock.now,
            Err(_) => {
                let today = facts.clock.now.to_zoned(facts.clock.zone.clone()).date();
                end.parse::<jiff::civil::Date>().is_ok_and(|end| end > today)
            }
        }
    }

    /// The facts of one value of the table.
    fn value(
        &self,
        value: usize,
        adds: bool,
        facts: &Facts,
        rules: &Rules,
        codes: &mut Codes,
        found: &mut Vec<(Weight, usize, Fact)>,
    ) {
        let grid = &self.table.grid;
        let totals = self.table.totals;
        let (Some(all_rows), Some(all_columns)) = (grid.rows.total(), grid.columns.total()) else {
            return;
        };
        let min = rules.min_records.max(1);
        let scale = facts.limits.avg_scale;
        let groups = |axis: &crate::shape::Axis| -> Vec<usize> {
            (0..axis.lines.len())
                .filter(|line| axis.lines[*line].role == Role::Group)
                .collect()
        };
        let row_shown = self.rows.is_empty() || totals.rows;
        let column_shown = self.columns.is_empty() || totals.columns;
        let whole = self.point(all_rows, all_columns, value, min);
        let mut put = |weight: Weight, fact: Fact| {
            let order = found.len();
            found.push((weight, order, fact));
        };
        let blank = |point: &Point<'_>, kind: About, label: Vec<Part>| -> Fact {
            let now = point.pair.now.as_ref();
            let before = point.pair.before.as_ref().filter(|_| point.has_before);
            let mut fact = Fact {
                code: String::new(),
                dataset: self.title.clone(),
                measure: check::column(&self.table.values[value].shown, None),
                kind,
                label,
                from: Vec::new(),
                value: now.map_or(Value::Null, Datum::json),
                previous: None,
                change: None,
                change_ratio: None,
                direction: None,
                share: None,
                share_of_change: None,
                highest: false,
                lowest: false,
                running: false,
            };
            if let (Some(now), Some(before)) = (now, before) {
                moved(&mut fact, now, before, scale);
            }
            fact
        };
        if row_shown && column_shown && whole.stands {
            put((0, 0), blank(&whole, About::Total, Vec::new()));
        }

        // The groups a reader sees by themselves: the rows' and the columns' totals where they are
        // printed, else each cell.
        let mut series: Vec<(Vec<Point<'_>>, Option<bool>)> = Vec::new();
        let time = |headings: &[Heading]| headings.len() == 1 && headings[0].time;
        if !self.rows.is_empty() && column_shown {
            let points = groups(&grid.rows)
                .into_iter()
                .map(|row| self.point(row, all_columns, value, min))
                .collect();
            series.push((points, time(&self.rows).then_some(true)));
        }
        if !self.columns.is_empty() && row_shown {
            let points = groups(&grid.columns)
                .into_iter()
                .map(|column| self.point(all_rows, column, value, min))
                .collect();
            series.push((points, time(&self.columns).then_some(false)));
        }
        if series.is_empty() {
            let columns = groups(&grid.columns);
            let points = groups(&grid.rows)
                .into_iter()
                .flat_map(|row| columns.iter().map(move |column| (row, *column)))
                .map(|(row, column)| self.point(row, column, value, min))
                .collect();
            series.push((points, None));
        }

        for (mut points, over_time) in series {
            if adds && whole.stands {
                withhold(&mut points, min);
            }
            let currencies: BTreeSet<Option<&String>> = points
                .iter()
                .filter_map(|point| match point.pair.now.as_ref()? {
                    Datum::Money(_, code) => Some(Some(code)),
                    Datum::Number(_) => Some(None),
                    Datum::Other(_) => None,
                })
                .collect();
            let one = currencies.len() == 1 && !points.iter().any(|point| point.pair.mixed);
            // A month with nothing in it is the lowest, but it is no figure to name.
            let full = !adds || points.iter().all(|point| point.pair.now.is_some());
            let size = |point: &Point<'_>| point.pair.now.as_ref().and_then(Datum::magnitude);
            let sizes = || points.iter().filter_map(size);
            let (most, least) = (sizes().max(), sizes().min());
            let only = |edge: Option<Decimal>| {
                one && points.len() > 1 && sizes().filter(|size| Some(*size) == edge).count() == 1
            };
            let (one_most, one_least) = (only(most), only(least) && full);
            // Parts of a whole: only when nothing is taken away from it.
            let whole_now = whole
                .pair
                .now
                .as_ref()
                .filter(|_| adds && one && whole.stands && least.is_some_and(|least| least >= Decimal::ZERO));
            let whole_change = match (&whole.pair.now, &whole.pair.before) {
                (Some(now), Some(before)) if adds && one && whole.stands && whole.has_before => {
                    now.both(before).and_then(|(a, b)| a.checked_sub(b))
                }
                _ => None,
            };

            let mut wanted: BTreeMap<usize, Weight> = BTreeMap::new();
            let mut want = |place: usize, weight: Weight| {
                let known = wanted.entry(place).or_insert(weight);
                *known = weight.min(*known);
            };
            let change = |point: &Point<'_>| -> Option<Decimal> {
                let (now, before) = point.pair.now.as_ref()?.both(point.pair.before.as_ref()?)?;
                now.checked_sub(before).filter(|_| point.has_before)
            };
            if let Some(rows) = over_time {
                let line = |point: &Point<'_>| if rows { point.row } else { point.column };
                let ended: Vec<usize> = (0..points.len())
                    .filter(|place| !self.running(rows, line(&points[*place]), facts))
                    .collect();
                if let (Some(first), Some(last)) = (ended.first(), ended.last())
                    && first != last
                    && points[*first].stands
                    && points[*last].stands
                    && let (Some(from), Some(label)) = (
                        self.label(
                            points[*first].row,
                            points[*first].column,
                            rules.leave_out_personal,
                            codes,
                        ),
                        self.label(points[*last].row, points[*last].column, rules.leave_out_personal, codes),
                    )
                    && let (Some(before), Some(now)) = (&points[*first].pair.now, &points[*last].pair.now)
                    && now.both(before).is_some()
                {
                    let mut fact = blank(&points[*last], About::Trend, label);
                    (fact.previous, fact.change, fact.change_ratio, fact.direction) = (None, None, None, None);
                    moved(&mut fact, now, before, scale);
                    fact.from = from;
                    put((1, 0), fact);
                    want(*first, (3, 0));
                    want(*last, (2, 0));
                }
            }
            // Each currency has its own largest.
            for currency in &currencies {
                let mut own: Vec<usize> = (0..points.len())
                    .filter(|place| {
                        points[*place].stands
                            && match points[*place].pair.now.as_ref() {
                                Some(Datum::Money(_, code)) => Some(code) == *currency,
                                Some(Datum::Number(_)) => currency.is_none(),
                                _ => false,
                            }
                    })
                    .collect();
                own.sort_by_key(|place| Reverse(size(&points[*place])));
                let most = if over_time.is_some() { 1 } else { LARGEST };
                for (rank, place) in own.iter().take(most).enumerate() {
                    want(*place, (2, rank));
                }
                let least = if over_time.is_some() { 1 } else { SMALLEST };
                for (rank, place) in own.iter().rev().take(least).enumerate() {
                    want(*place, (4, rank));
                }
                let mut rises: Vec<(Decimal, usize)> = own
                    .iter()
                    .filter_map(|place| Some((change(&points[*place])?, *place)))
                    .collect();
                rises.sort_by_key(|(change, _)| *change);
                for (rank, (change, place)) in rises.iter().rev().take(MOVED).enumerate() {
                    if *change > Decimal::ZERO {
                        want(*place, (1, rank));
                    }
                }
                for (rank, (change, place)) in rises.iter().take(MOVED).enumerate() {
                    if *change < Decimal::ZERO {
                        want(*place, (1, rank));
                    }
                }
            }
            for (place, weight) in wanted {
                let point = &points[place];
                if !point.stands {
                    continue;
                }
                let Some(label) = self.label(point.row, point.column, rules.leave_out_personal, codes) else {
                    continue;
                };
                let kind = if over_time.is_some() {
                    About::Period
                } else {
                    About::Group
                };
                let mut fact = blank(point, kind, label);
                fact.highest = one_most && size(point) == most;
                fact.lowest = one_least && size(point) == least;
                fact.running = over_time
                    .is_some_and(|rows| self.running(rows, if rows { point.row } else { point.column }, facts));
                if over_time.is_none() {
                    fact.share = whole_now
                        .zip(point.pair.now.as_ref())
                        .and_then(|(all, part)| part.both(all))
                        .and_then(|(part, all)| ratio(part, all, scale));
                    // "Half of the rise": only of a change the same way.
                    fact.share_of_change = whole_change
                        .zip(change(point))
                        .filter(|(all, part)| {
                            all.is_sign_negative() == part.is_sign_negative() && part.abs() <= all.abs()
                        })
                        .and_then(|(all, part)| ratio(part, all, scale));
                }
                put(weight, fact);
            }
        }
    }
}

/// The total less every group that is told gives the ones that are not. When those are few records,
/// now or before, the smallest group that is told is withheld with them.
fn withhold(points: &mut [Point<'_>], min: u64) {
    let few = [0, 1].into_iter().any(|side| {
        let records: u64 = points
            .iter()
            .filter(|point| !point.stands)
            .map(|point| point.records[side])
            .sum();
        (1..min).contains(&records)
    });
    if !few {
        return;
    }
    let told = points.iter_mut().filter(|point| point.stands);
    if let Some(smallest) = told.min_by_key(|point| point.records) {
        smallest.stands = false;
    }
}

/// `part / all`, for a part that is not nothing.
fn ratio(part: Decimal, all: Decimal, scale: u32) -> Option<Value> {
    if all.is_zero() || part.is_zero() {
        return None;
    }
    Some(Datum::Number(rounded(part.checked_div(all)?, scale)).json())
}

/// Says how `now` differs from `before`.
fn moved(fact: &mut Fact, now: &Datum, before: &Datum, scale: u32) {
    let Some((a, b)) = now.both(before) else { return };
    let Some(change) = a.checked_sub(b) else { return };
    fact.previous = Some(before.json());
    fact.change = Some(now.with(change.abs()).json());
    fact.change_ratio = ratio(change.abs(), b.abs(), scale).filter(|_| b > Decimal::ZERO);
    fact.direction = Some(match change {
        change if change.is_zero() => Direction::Unchanged,
        change if change.is_sign_negative() => Direction::Fell,
        _ => Direction::Rose,
    });
}

#[cfg(test)]
mod tests;
