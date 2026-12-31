//! A table before it is written: lines of rows and columns with the group each stands for, and a
//! cell per line pair and value. Every prefix of a row's or column's keys is a line too, since the
//! order of the outer groups follows their own totals (R16); what is printed is chosen at the end.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::access::Kind;
use crate::datum::{self, Datum};

/// One key's group.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Slot {
    /// A bucket: its place, so the comparison's buckets pair with the range's (K5).
    Place(u64),
    /// A value, by the database's own text.
    Raw(String),
    /// Related records the caller cannot open (R28).
    NoAccess,
    /// No value.
    Empty,
}

impl Slot {
    /// Values, then "No access", then empty (R16).
    fn class(&self) -> u8 {
        match self {
            Slot::Place(_) | Slot::Raw(_) => 0,
            Slot::NoAccess => 1,
            Slot::Empty => 2,
        }
    }
}

/// What a line of rows or columns is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    /// A group: every key has a value.
    Group,
    /// The groups of some outer keys together.
    Subtotal,
    /// The groups a limit left out.
    Other,
    /// All of them.
    Total,
}

impl Role {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Role::Group => "group",
            Role::Subtotal => "subtotal",
            Role::Other => "other",
            Role::Total => "total",
        }
    }
}

/// One line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Line {
    pub role: Role,
    pub path: Vec<Slot>,
}

/// A cell: the value and the comparison's.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Pair {
    pub now: Option<Datum>,
    pub before: Option<Datum>,
    /// The amounts are in more than one currency, so there is no one number (K3).
    pub mixed: bool,
    /// How many records (or different values) made the value, and the comparison's: what decides
    /// whether a figure may leave as a fact (kn-dev spec p11/03 R31). Set for measured values only.
    pub counted: [u64; 2],
}

impl Pair {
    pub(crate) fn get(&self, before: bool) -> Option<&Datum> {
        if before {
            self.before.as_ref()
        } else {
            self.now.as_ref()
        }
    }

    pub(crate) fn set(&mut self, before: bool, value: Option<Datum>) {
        if before {
            self.before = value;
        } else {
            self.now = value;
        }
    }
}

/// A group as a client prints it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Name {
    pub value: Value,
    /// A number range's end (`Some(Null)` for the last).
    pub to: Option<Value>,
    pub label: Option<String>,
}

/// One key of an axis.
#[derive(Clone, Debug)]
pub(crate) struct Heading {
    pub kind: Kind,
    /// A picklist's options, in order.
    pub options: Vec<String>,
    /// The order its groups were first seen in, for a blend; else empty.
    pub seen: Vec<Slot>,
    pub names: BTreeMap<Slot, Name>,
}

impl Heading {
    /// The order of two groups by the key itself.
    pub(crate) fn order(&self, a: &Slot, b: &Slot) -> Ordering {
        let place = |slot: &Slot| self.seen.iter().position(|s| s == slot).unwrap_or(usize::MAX);
        let option = |text: &str| {
            self.options
                .iter()
                .position(|o| o == text)
                .unwrap_or(self.options.len())
        };
        place(a).cmp(&place(b)).then_with(|| match (a, b) {
            (Slot::Place(a), Slot::Place(b)) => a.cmp(b),
            (Slot::Raw(a), Slot::Raw(b)) => option(a).cmp(&option(b)).then_with(|| match self.kind {
                Kind::Number => match (Datum::number(a), Datum::number(b)) {
                    (Datum::Number(a), Datum::Number(b)) => a.cmp(&b),
                    _ => a.cmp(b),
                },
                // `false` before `true`, as the database orders them; instants by time.
                _ => match (self.value(a), self.value(b)) {
                    (Some(Value::String(x)), Some(Value::String(y))) if self.kind == Kind::Datetime => {
                        datum::text_order(x, y)
                    }
                    _ => a.as_bytes().cmp(b.as_bytes()),
                },
            }),
            (a, b) => a.cmp(b),
        })
    }

    fn value(&self, raw: &str) -> Option<&Value> {
        self.names.get(&Slot::Raw(raw.to_owned())).map(|name| &name.value)
    }

    /// The group as the answer writes it.
    pub(crate) fn json(&self, slot: &Slot) -> Value {
        if *slot == Slot::NoAccess {
            return json!({"state": "noAccess"});
        }
        let name = self.names.get(slot).cloned().unwrap_or_default();
        let mut out = Map::new();
        out.insert("value".into(), name.value);
        if let Some(label) = name.label {
            out.insert("label".into(), json!(label));
        }
        if let Some(to) = name.to {
            out.insert("to".into(), to);
        }
        Value::Object(out)
    }
}

/// The rows or the columns.
#[derive(Clone, Debug, Default)]
pub(crate) struct Axis {
    pub headings: Vec<Heading>,
    pub lines: Vec<Line>,
}

impl Axis {
    /// The lines of `paths`: each group, each of its prefixes and the total.
    pub(crate) fn new(headings: Vec<Heading>, paths: impl IntoIterator<Item = Vec<Slot>>) -> Axis {
        let depth = headings.len();
        let mut all = std::collections::BTreeSet::from([Vec::new()]);
        for path in paths {
            all.extend((1..=path.len()).map(|len| path[..len].to_vec()));
        }
        let lines = all
            .into_iter()
            .map(|path| Line {
                role: match path.len() {
                    0 => Role::Total,
                    len if len == depth => Role::Group,
                    _ => Role::Subtotal,
                },
                path,
            })
            .collect();
        Axis { headings, lines }
    }

    /// The place of the line of `path`.
    pub(crate) fn find(&self, path: &[Slot]) -> Option<usize> {
        self.lines
            .iter()
            .position(|line| line.role != Role::Other && line.path == path)
    }

    /// The place of the total.
    pub(crate) fn total(&self) -> Option<usize> {
        self.find(&[])
    }

    /// The outermost groups, in line order.
    pub(crate) fn outer(&self) -> Vec<Slot> {
        self.lines
            .iter()
            .filter(|line| line.role != Role::Other && line.path.len() == 1)
            .map(|line| line.path[0].clone())
            .collect()
    }

    /// The order the lines are printed in: siblings by `order(level, a, b)` over line places, each
    /// subtotal after its groups, then "Other", then the total.
    fn arranged(&self, order: &dyn Fn(usize, usize, usize) -> Ordering) -> Vec<usize> {
        // Children by parent path, so a table of many groups is not scanned once per group.
        let mut children: BTreeMap<&[Slot], Vec<usize>> = BTreeMap::new();
        for (place, line) in self.lines.iter().enumerate() {
            if line.role != Role::Other && !line.path.is_empty() {
                children
                    .entry(&line.path[..line.path.len() - 1])
                    .or_default()
                    .push(place);
            }
        }
        fn walk(
            axis: &Axis,
            children: &BTreeMap<&[Slot], Vec<usize>>,
            parent: &[Slot],
            order: &dyn Fn(usize, usize, usize) -> Ordering,
            out: &mut Vec<usize>,
        ) {
            let Some(places) = children.get(parent) else { return };
            let level = parent.len();
            let slot = |place: usize| &axis.lines[place].path[level];
            let mut places = places.clone();
            places.sort_by(|a, b| {
                slot(*a)
                    .class()
                    .cmp(&slot(*b).class())
                    .then_with(|| order(level, *a, *b))
                    .then_with(|| axis.headings[level].order(slot(*a), slot(*b)))
            });
            for place in places {
                walk(axis, children, &axis.lines[place].path, order, out);
                out.push(place);
            }
        }
        let mut out = Vec::with_capacity(self.lines.len());
        walk(self, &children, &[], order, &mut out);
        out.extend((0..self.lines.len()).filter(|p| self.lines[*p].role == Role::Other));
        out.extend((0..self.lines.len()).filter(|p| self.lines[*p].role == Role::Total));
        out
    }

    /// The places a client sees.
    pub(crate) fn printed(&self, subtotals: bool, total: bool) -> Vec<usize> {
        let total = total || self.headings.is_empty();
        (0..self.lines.len())
            .filter(|place| match self.lines[*place].role {
                Role::Group | Role::Other => true,
                Role::Subtotal => subtotals,
                Role::Total => total,
            })
            .collect()
    }

    pub(crate) fn json(&self, printed: &[usize]) -> Vec<Value> {
        printed
            .iter()
            .map(|place| {
                let line = &self.lines[*place];
                let keys: Vec<Value> = line.path.iter().zip(&self.headings).map(|(s, h)| h.json(s)).collect();
                json!({"kind": line.role.as_str(), "keys": keys})
            })
            .collect()
    }
}

/// One order term over a grid: a key's place on the axis, or a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Term {
    Key { descending: bool },
    Value { place: usize, descending: bool },
}

/// A table.
#[derive(Clone, Debug, Default)]
pub(crate) struct Grid {
    pub rows: Axis,
    pub columns: Axis,
    /// `[row][column][value]`.
    pub cells: Vec<Vec<Vec<Pair>>>,
}

impl Grid {
    /// An empty table of `values` values.
    pub(crate) fn new(rows: Axis, columns: Axis, values: usize) -> Grid {
        let cells = vec![vec![vec![Pair::default(); values]; columns.lines.len()]; rows.lines.len()];
        Grid { rows, columns, cells }
    }

    /// Puts the lines in order: the rows by `terms(level)` over their totals, the columns by
    /// theirs.
    pub(crate) fn arrange(&mut self, rows: &dyn Fn(usize) -> Vec<Term>, columns: &dyn Fn(usize) -> Vec<Term>) {
        let (Some(total_row), Some(total_column)) = (self.rows.total(), self.columns.total()) else {
            return;
        };
        let by = |axis: &Axis,
                  terms: &[Term],
                  level: usize,
                  a: usize,
                  b: usize,
                  cell: &dyn Fn(usize, usize) -> Option<Datum>| {
            terms.iter().fold(Ordering::Equal, |so_far, term| {
                so_far.then_with(|| match term {
                    Term::Key { descending } => {
                        let slot = |place: usize| &axis.lines[place].path[level];
                        let ordering = axis.headings[level].order(slot(a), slot(b));
                        if *descending { ordering.reverse() } else { ordering }
                    }
                    Term::Value { place, descending } => {
                        datum::order(cell(a, *place).as_ref(), cell(b, *place).as_ref(), *descending)
                    }
                })
            })
        };
        let row_terms: Vec<Vec<Term>> = (0..self.rows.headings.len()).map(rows).collect();
        let row_order = self.rows.arranged(&|level, a, b| {
            by(&self.rows, &row_terms[level], level, a, b, &|row, value| {
                self.cells[row][total_column][value].now.clone()
            })
        });
        let column_terms: Vec<Vec<Term>> = (0..self.columns.headings.len()).map(columns).collect();
        let column_order = self.columns.arranged(&|level, a, b| {
            by(&self.columns, &column_terms[level], level, a, b, &|column, value| {
                self.cells[total_row][column][value].now.clone()
            })
        });
        self.keep(&row_order, &column_order);
    }

    /// Keeps these lines, in this order.
    pub(crate) fn keep(&mut self, rows: &[usize], columns: &[usize]) {
        let pick = |axis: &mut Axis, places: &[usize]| {
            axis.lines = places.iter().map(|p| axis.lines[*p].clone()).collect();
        };
        self.cells = rows
            .iter()
            .map(|row| columns.iter().map(|column| self.cells[*row][*column].clone()).collect())
            .collect();
        pick(&mut self.rows, rows);
        pick(&mut self.columns, columns);
    }

    /// Keeps the rows of these outermost groups, and the total.
    pub(crate) fn keep_outer(&mut self, chosen: &[Slot]) {
        let rows: Vec<usize> = (0..self.rows.lines.len())
            .filter(|place| {
                self.rows.lines[*place]
                    .path
                    .first()
                    .is_none_or(|slot| chosen.contains(slot))
            })
            .collect();
        let columns: Vec<usize> = (0..self.columns.lines.len()).collect();
        self.keep(&rows, &columns);
    }

    /// The cells of the printed lines.
    pub(crate) fn json(&self, rows: &[usize], columns: &[usize]) -> Vec<Vec<Vec<Value>>> {
        let datum = |value: Option<&Datum>| value.map_or(Value::Null, Datum::json);
        rows.iter()
            .map(|row| {
                columns
                    .iter()
                    .map(|column| {
                        self.cells[*row][*column]
                            .iter()
                            .map(|pair| match (&pair.now, &pair.before) {
                                (None, None) => Value::Null,
                                (now, None) => json!({"value": datum(now.as_ref())}),
                                (now, before) => {
                                    json!({"value": datum(now.as_ref()), "previous": datum(before.as_ref())})
                                }
                            })
                            .collect()
                    })
                    .collect()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
