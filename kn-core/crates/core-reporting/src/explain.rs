//! What a definition does, in the reader's words (kn-dev spec p11/03 R23): made from the
//! definition itself, never by a model, so what a person approves is what runs. A part the reader
//! cannot see is left out here as it is on the page.

use std::collections::BTreeMap;

use core_catalogs::filter::Operator;
use core_query::metrics;
use core_query::report::{Function, Scoped};
use serde_json::{Value, json};

use crate::access::{self, Asking, Facts, Found, Kind, Needs};
use crate::check;
use crate::filter;
use crate::model::{
    self, Body, Bucket, Calc, Compare, Condition, DateRange, Definition, Filter, Groups, Key, Label, Limit, Operand,
    Records, Sort, ValueDef, What,
};
use crate::problem::filled;
use crate::run::Labels;

/// The most characters of one row.
const ROW: usize = 400;

/// The labels read so far, by collection, field and value.
#[derive(Clone, Debug, Default)]
pub struct Known(BTreeMap<(String, String, String), String>);

impl Known {
    /// Takes the answers of `asked`, one list per entry.
    pub fn take(&mut self, asked: Vec<Labels>, labels: Vec<Vec<String>>) {
        for (asked, labels) in asked.into_iter().zip(labels) {
            for (value, label) in asked.values.iter().zip(labels) {
                let key = (asked.collection.clone(), asked.field.clone(), value.to_string());
                self.0.insert(key, label);
            }
        }
    }
}

/// The reading, and what is left to read for it: it counts once both are empty.
#[derive(Clone, Debug)]
pub struct Reading {
    /// `reading` of `report-draft.v1`.
    pub datasets: Vec<Value>,
    /// Texts, collections and metrics.
    pub needs: Needs,
    /// Labels of values in filters.
    pub labels: Vec<Labels>,
}

/// The reading of `definition` for the caller of `facts`.
pub fn explain(definition: &Value, facts: &Facts, known: &Known) -> Reading {
    let (read, _) = model::read(definition);
    let mut teller = Teller {
        asking: Asking::new(facts),
        read: &read,
        known,
        wanted: Vec::new(),
    };
    let datasets = read
        .datasets
        .iter()
        .map(|dataset| {
            let at = dataset.pointer.as_str();
            let rows = match &dataset.body {
                Body::Groups(groups) => teller.groups(at, groups),
                Body::Records(records) => teller.records(at, records),
                Body::Blend(blend) => teller.blend(at, blend),
            };
            let rows: Vec<Value> = rows
                .into_iter()
                .map(|(kind, text, pointer)| {
                    json!({"kind": kind, "text": text.chars().take(ROW).collect::<String>(), "pointer": pointer})
                })
                .collect();
            json!({"dataset": dataset.key, "title": dataset.title.as_ref().unwrap_or(&dataset.key), "rows": rows})
        })
        .collect();
    let labels = std::mem::take(&mut teller.wanted);
    Reading {
        datasets,
        needs: teller.asking.needs(),
        labels,
    }
}

/// The kind, the words, and the pointer of the entry they speak of (kn-dev spec p11/04 R12).
type Rows = Vec<(&'static str, String, String)>;

struct Teller<'a> {
    asking: Asking<'a>,
    read: &'a Definition,
    known: &'a Known,
    wanted: Vec<Labels>,
}

impl<'a> Teller<'a> {
    fn say(&self, name: &str, names: &[(&str, &str)]) -> String {
        filled(&self.asking.text(&format!("core.reports.reading.{name}")), names)
    }

    fn label(&self, label: &Label) -> String {
        match label {
            Label::Text(text) => text.clone(),
            Label::Message(key) => self.asking.text(key),
        }
    }

    fn found(&self, root: &Scoped, path: &str) -> Option<Found> {
        access::resolve(&self.asking, root, path).ok()
    }

    fn named(root: &Scoped) -> String {
        root.collection.spec.display_name.clone()
    }

    fn join(&self, word: &str, parts: Vec<String>) -> String {
        parts.join(&self.say(word, &[]))
    }

    /// The label of one value of `found`; it asks for one it does not know.
    fn value(&mut self, found: &Found, value: &Value) -> String {
        match (found.kind, value) {
            (_, Value::Bool(yes)) => self.say(if *yes { "yes" } else { "no" }, &[]),
            (Kind::Picklist | Kind::Reference, value) => {
                let collection = found.collection.name().to_owned();
                let field = found.field.name.clone();
                let key = (collection.clone(), field.clone(), value.to_string());
                if let Some(label) = self.known.0.get(&key) {
                    return label.clone();
                }
                self.wanted.push(Labels {
                    collection,
                    field,
                    values: vec![value.clone()],
                });
                self.say("unnamed", &[])
            }
            (_, Value::String(text)) => text.clone(),
            (_, other) => other.to_string(),
        }
    }

    fn range(&self, range: &DateRange) -> String {
        match range {
            DateRange::Preset(key) => {
                let label = metrics::range::preset(key).and_then(|preset| preset.get("label")?.as_str());
                label.map_or_else(|| key.clone(), |label| self.asking.text(label))
            }
            DateRange::Custom { from, to } => self.say("range", &[("from", from), ("to", to)]),
        }
    }

    fn operand(&mut self, found: &Found, value: &Operand) -> String {
        match value {
            Operand::One(value) => self.value(found, value),
            Operand::Many(values) => {
                let parts: Vec<String> = values.iter().map(|value| self.value(found, value)).collect();
                parts.join(", ")
            }
            Operand::Range(range) => self.range(range),
            Operand::Param(key) => {
                let parameter = self.read.parameters.iter().find(|parameter| parameter.key == *key);
                let label = parameter.map_or_else(|| key.clone(), |parameter| self.label(&parameter.label));
                self.say("parameter", &[("parameter", &label)])
            }
            Operand::Relative(value) => match value.get("$user").and_then(Value::as_str) {
                Some("orgNode") => self.say("myNode", &[]),
                Some(_) => self.say("me", &[]),
                None => {
                    let date = filter::relative_text(value, found.kind == Kind::Date, &self.asking.facts.clock);
                    self.say("moving", &[("date", &date.flatten().unwrap_or_default())])
                }
            },
        }
    }

    fn condition(&mut self, root: &Scoped, condition: &Condition) -> Option<String> {
        let found = self.found(root, &condition.field)?;
        let value = self.operand(&found, &condition.value);
        let time = matches!(found.kind, Kind::Date | Kind::Datetime);
        let name = match (Operator::parse(&condition.op), &condition.value) {
            (Some(Operator::IsNull), Operand::One(Value::Bool(false))) => "op.filled",
            (Some(Operator::IsNull), _) => "op.empty",
            (Some(Operator::Eq | Operator::IEq), Operand::Param(_)) if self.takes_a_list(&condition.value) => "op.in",
            (Some(Operator::Eq | Operator::IEq), _) => "op.eq",
            (Some(Operator::Neq), _) => "op.neq",
            (Some(Operator::Gt), _) if time => "op.after",
            (Some(Operator::Gte), _) if time => "op.from",
            (Some(Operator::Lt), _) if time => "op.before",
            (Some(Operator::Lte), _) if time => "op.until",
            (Some(Operator::Gt), _) => "op.gt",
            (Some(Operator::Gte), _) => "op.gte",
            (Some(Operator::Lt), _) => "op.lt",
            (Some(Operator::Lte), _) => "op.lte",
            (Some(Operator::In), _) => "op.in",
            (Some(Operator::Contains | Operator::IContains), _) => "op.contains",
            (Some(Operator::Starts | Operator::IStarts), _) => "op.starts",
            (Some(Operator::Ends | Operator::IEnds), _) => "op.ends",
            (Some(Operator::ContainsAny), _) => "op.containsAny",
            (Some(Operator::ContainsAll), _) => "op.containsAll",
            (Some(Operator::AncestorsOf), _) => "op.ancestorsOf",
            (Some(Operator::DescendantOf), _) => "op.descendantOf",
            (None, _) => "op.within",
        };
        Some(self.say(name, &[("field", &found.label), ("value", &value)]))
    }

    fn takes_a_list(&self, value: &Operand) -> bool {
        let Operand::Param(key) = value else { return false };
        let own = self.read.parameters.iter().find(|parameter| parameter.key == *key);
        own.is_some_and(|parameter| parameter.multiple)
    }

    fn filter(&mut self, root: &Scoped, filter: &Filter, inside: bool) -> Option<String> {
        let (word, parts) = match filter {
            Filter::Condition(condition) => return self.condition(root, condition),
            Filter::All(parts) => ("and", parts),
            Filter::Any(parts) => ("or", parts),
        };
        let parts: Vec<String> = parts.iter().filter_map(|part| self.filter(root, part, true)).collect();
        let many = parts.len() > 1;
        let text = self.join(word, parts);
        match (text.is_empty(), many && inside) {
            (true, _) => None,
            (false, true) => Some(format!("({text})")),
            (false, false) => Some(text),
        }
    }

    /// A dataset's own filter: a range of dates is its period, every other part a row of its own.
    fn conditions(&mut self, at: &str, root: &Scoped, filter: Option<&Filter>, rows: &mut Rows) {
        let parts: Vec<(String, &Filter)> = match filter {
            None => return,
            Some(Filter::All(parts)) => parts
                .iter()
                .enumerate()
                .map(|(i, part)| (format!("{at}/filter/all/{i}"), part))
                .collect(),
            Some(other) => vec![(format!("{at}/filter"), other)],
        };
        for (pointer, part) in parts {
            let period = match part {
                Filter::Condition(condition) if Operator::parse(&condition.op).is_none() => Some(condition),
                _ => None,
            };
            if let Some(condition) = period {
                if let Some(found) = self.found(root, &condition.field) {
                    let range = self.operand(&found, &condition.value);
                    rows.push((
                        "period",
                        self.say("period", &[("field", &found.label), ("range", &range)]),
                        pointer,
                    ));
                }
            } else if let Some(text) = self.filter(root, part, false) {
                rows.push(("filter", text, pointer));
            }
        }
    }

    /// What a key is called: its own label, or its field's.
    fn key(&self, root: &Scoped, key: &Key) -> Option<String> {
        let found = self.found(root, &key.field)?;
        Some(key.label.as_ref().map_or(found.label, |label| self.label(label)))
    }

    fn split(&self, root: &Scoped, key: &Key) -> Option<String> {
        let found = self.found(root, &key.field)?;
        let field = found.label.as_str();
        Some(match &key.bucket {
            None => field.to_owned(),
            Some(Bucket::Auto) => self.say("auto", &[("field", field)]),
            Some(Bucket::Edges(_)) => self.say("edges", &[("field", field)]),
            Some(Bucket::Unit(unit)) => {
                let unit = self.say(&format!("unit.{}", unit.name()), &[]);
                self.say("unit", &[("field", field), ("unit", &unit)])
            }
        })
    }

    /// What a value measures; `None` when its field is hidden.
    fn measure(&mut self, root: Option<&Scoped>, value: &ValueDef, all: &[ValueDef]) -> Option<String> {
        let text = match &value.what {
            What::Function {
                function,
                field,
                filter,
            } => {
                let root = root?;
                let name = format!("fn.{}", check::name_of(*function));
                let number = match function {
                    Function::Percentile(number) => number.to_string(),
                    _ => String::new(),
                };
                let field = match field {
                    Some(path) => self.found(root, path)?.label,
                    None => String::new(),
                };
                let collection = Self::named(root);
                let text = self.say(
                    &name,
                    &[("field", &field), ("collection", &collection), ("number", &number)],
                );
                match filter {
                    Some(filter) => {
                        let filter = self.filter(root, filter, false)?;
                        self.say("only", &[("measure", &text), ("filter", &filter)])
                    }
                    None => text,
                }
            }
            What::Metric(name) => {
                let metric = access::metric(&self.asking, name)?;
                let label = metric.display_name.clone();
                self.say("metric", &[("label", &label)])
            }
            What::Calc(Calc::Expression(expression)) => self.say("calc.expression", &[("expression", expression)]),
            What::Calc(calc) => {
                let of = calc
                    .operand()
                    .and_then(|key| all.iter().find(|other| other.key == *key))?;
                let of = self.called(root, of, all)?;
                let number = match calc {
                    Calc::MovingAverage(_, over) => over.to_string(),
                    _ => String::new(),
                };
                self.say(&format!("calc.{}", calc.name()), &[("value", &of), ("number", &number)])
            }
            What::From { dataset, value } => {
                let member = self.read.datasets.iter().find(|other| other.key == *dataset)?;
                let Body::Groups(groups) = &member.body else {
                    return None;
                };
                let root = self.asking.collection(&groups.collection)?;
                let own = groups.values.iter().find(|other| other.key == *value)?;
                let text = self.called(Some(root), own, &groups.values)?;
                let title = member.title.as_ref().unwrap_or(&member.key);
                self.say("from", &[("value", &text), ("dataset", title)])
            }
        };
        Some(text)
    }

    /// A value's own label, else what it measures.
    fn called(&mut self, root: Option<&Scoped>, value: &ValueDef, all: &[ValueDef]) -> Option<String> {
        match &value.label {
            Some(label) => Some(self.label(label)),
            None => self.measure(root, value, all),
        }
    }

    fn measures(&mut self, root: Option<&Scoped>, values: &[ValueDef], rows: &mut Rows) {
        for value in values {
            let Some(text) = self.measure(root, value, values) else {
                continue;
            };
            // A name says what it is called; the reading also says what it is.
            let text = match &value.label {
                Some(label) => {
                    let label = self.label(label);
                    self.say("named", &[("label", &label), ("measure", &text)])
                }
                None => text,
            };
            rows.push(("measure", text, value.pointer.clone()));
        }
    }

    fn order(
        &mut self,
        at: &str,
        sort: &[Sort],
        names: &BTreeMap<String, String>,
        limit: Option<Limit>,
        rows: &mut Rows,
    ) {
        for term in sort {
            if let Some(name) = names.get(&term.by) {
                let way = if term.descending {
                    "largestFirst"
                } else {
                    "smallestFirst"
                };
                rows.push(("order", self.say(way, &[("field", name)]), term.pointer.clone()));
            }
        }
        if let Some(limit) = limit {
            let way = if limit.other { "firstOther" } else { "first" };
            let text = self.say(way, &[("number", &limit.rows.to_string())]);
            rows.push(("order", text, format!("{at}/limit")));
        }
    }

    fn groups(&mut self, at: &str, groups: &Groups) -> Rows {
        let mut rows = Rows::new();
        let Some(root) = self.asking.collection(&groups.collection) else {
            return rows;
        };
        self.measures(Some(root), &groups.values, &mut rows);
        for key in &groups.rows {
            rows.extend(self.split(root, key).map(|text| ("split", text, key.pointer.clone())));
        }
        for key in &groups.columns {
            if let Some(field) = self.split(root, key) {
                rows.push(("split", self.say("across", &[("field", &field)]), key.pointer.clone()));
            }
        }
        self.conditions(at, root, groups.filter.as_ref(), &mut rows);
        if let Some(compare) = groups.compare {
            let name = match compare {
                Compare::Previous => "compare.previous",
                Compare::PreviousYear => "compare.previousYear",
            };
            rows.push(("comparison", self.say(name, &[]), format!("{at}/compare")));
        }
        let mut names = BTreeMap::new();
        for key in groups.rows.iter().chain(&groups.columns) {
            names.extend(self.key(root, key).map(|name| (key.key.clone(), name)));
        }
        for value in &groups.values {
            names.extend(
                self.called(Some(root), value, &groups.values)
                    .map(|name| (value.key.clone(), name)),
            );
        }
        self.order(at, &groups.sort, &names, groups.limit, &mut rows);
        rows
    }

    fn records(&mut self, at: &str, records: &Records) -> Rows {
        let mut rows = Rows::new();
        let Some(root) = self.asking.collection(&records.collection) else {
            return rows;
        };
        let names: BTreeMap<String, String> = records
            .fields
            .iter()
            .filter_map(|key| Some((key.key.clone(), self.key(root, key)?)))
            .collect();
        let fields: Vec<&str> = records
            .fields
            .iter()
            .filter_map(|key| names.get(&key.key).map(String::as_str))
            .collect();
        let fields = fields.join(", ");
        rows.push((
            "columns",
            self.say("records", &[("collection", &Self::named(root)), ("fields", &fields)]),
            format!("{at}/fields"),
        ));
        self.conditions(at, root, records.filter.as_ref(), &mut rows);
        let limit = records.limit.map(|rows| Limit { rows, other: false });
        self.order(at, &records.sort, &names, limit, &mut rows);
        rows
    }

    fn blend(&mut self, at: &str, blend: &model::Blend) -> Rows {
        let mut rows = Rows::new();
        self.measures(None, &blend.values, &mut rows);
        let member = |key: &String| self.read.datasets.iter().find(|other| other.key == *key);
        let titles: Vec<String> = blend
            .of
            .iter()
            .filter_map(member)
            .map(|dataset| dataset.title.clone().unwrap_or_else(|| dataset.key.clone()))
            .collect();
        let first = blend.of.first().and_then(member);
        let Some(Body::Groups(groups)) = first.map(|dataset| &dataset.body) else {
            return rows;
        };
        let Some(root) = self.asking.collection(&groups.collection) else {
            return rows;
        };
        let fields: Vec<String> = blend
            .on
            .iter()
            .filter_map(|on| groups.rows.iter().find(|key| Some(&key.key) == on.first()))
            .filter_map(|key| self.key(root, key))
            .collect();
        let (datasets, field) = (titles.join(", "), fields.join(", "));
        let first = titles.first().cloned().unwrap_or_default();
        let name = if blend.first_only { "joinFirst" } else { "join" };
        let names = [("datasets", datasets.as_str()), ("field", &field), ("first", &first)];
        rows.push(("join", self.say(name, &names), format!("{at}/of")));
        rows
    }
}

#[cfg(test)]
mod tests;
