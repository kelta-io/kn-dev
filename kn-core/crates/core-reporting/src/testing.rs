//! A second reading of every statement, in memory (kn-dev spec p11/01 R48, R51, R52): the joins,
//! filters, groups and measures written out over plain rows, for the tests to compare Postgres
//! against. It shares the list grammar's own in-memory conditions ([`core_query::eval`]) and
//! nothing with the SQL.
//!
//! [`World`] is a test's tenant: its collections, records, scopes and metrics, read from JSON, the
//! form of a conformance case (`kn-protocol/schemas/reporting/conformance/`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use core_model::package::{CORE_FILES, CORE_VERSION};
use core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;
use core_model::{Collection, CollectionSpec, Package, Prefixes, SystemCollectionRegistry};
use core_query::eval::{self, Image};
use core_query::grammar;
use core_query::metrics::{Metric, filter_params};
use core_query::report::{
    Atom, BinKind, Column, Currency, Extent, Filter, Function, Group, Groups, Key, Measure, Measured, Outer, Pick,
    Records, Relation, Row, Scoped, Top, served,
};
use core_query::{Condition, ReadScope};
use jiff::tz::TimeZone;
use rust_decimal::Decimal;
use serde_json::{Map, Value, json};

use crate::access::{Clock, Facts, Limits, Needs};
use crate::check::{Checked, check};
use crate::run::{Answer, Labels, Reads, Stopped};

pub mod property;

/// The core package's registry, built once.
pub fn registry() -> &'static SystemCollectionRegistry {
    static REGISTRY: OnceLock<SystemCollectionRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let files: Vec<(&str, &str)> = CORE_FILES
            .iter()
            .filter(|(path, _)| !path.starts_with("platform/"))
            .copied()
            .collect();
        let package = Package::parse(&files, &core_model::kernel::collections(), CORE_VERSION).unwrap();
        SystemCollectionRegistry::build(package, Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap()
    })
}

/// The system collections every world has.
pub const SYSTEM: [&str; 2] = ["users", "org-nodes"];

/// A test's tenant as one caller reads it.
#[derive(Clone, Debug)]
pub struct World {
    pub collections: BTreeMap<String, Scoped>,
    /// Every collection there is, closed ones too.
    pub all: BTreeMap<String, Arc<Collection>>,
    /// The records by collection, as record values with plain ids.
    pub rows: BTreeMap<String, Vec<Image>>,
    pub metrics: BTreeMap<String, Metric>,
    pub texts: BTreeMap<String, String>,
    pub clock: Clock,
    pub limits: Limits,
}

/// The limits of a tenant that set none.
pub fn limits() -> Limits {
    Limits {
        max_groups: 5000,
        max_records: 2000,
        max_path_depth: 2,
        max_definition_bytes: 262_144,
        avg_scale: 6,
        money_rounding: core_catalogs::money::RoundingMode::HalfEven,
        auto_buckets: 100,
        in_max: 100,
        max_walk: 32,
    }
}

impl World {
    /// The tenant `json` describes: `{collections, records?, scopes?, metrics?, texts?, clock?,
    /// limits?}`. A scope is `"none"` or `{rows?, hidden?}`, `rows` a list filter
    /// (`{"owner": {"eq": "…"}}`).
    pub fn read(json: &Value) -> World {
        let specs: Vec<CollectionSpec> = json["collections"]
            .as_array()
            .unwrap()
            .iter()
            .map(|spec| serde_json::from_value(spec.clone()).unwrap())
            .collect();
        // As a tenant's engine does, every collection knows every prefix.
        let mut prefixes = Prefixes::clone(&registry().get("users").unwrap().prefixes);
        for spec in &specs {
            prefixes.insert(&spec.name, spec.id_prefix.as_deref().unwrap());
        }
        let collections = specs
            .iter()
            .map(|spec| registry().resolve_user(spec).unwrap())
            .chain(SYSTEM.map(|name| registry().get(name).unwrap().clone()))
            .map(|mut collection| {
                collection.prefixes = Arc::new(prefixes.clone());
                collection
            })
            .collect();
        Self::over(json, collections)
    }

    /// [`Self::read`] over `collections` as they are resolved elsewhere, such as by a database's
    /// engine; `users` and `org-nodes` among them.
    pub fn over(json: &Value, collections: Vec<Collection>) -> World {
        let objects = |name: &str| json.get(name).and_then(Value::as_object).cloned().unwrap_or_default();
        let mut all: BTreeMap<String, Arc<Collection>> = collections
            .into_iter()
            .map(|collection| (collection.name().to_owned(), Arc::new(collection)))
            .collect();
        let children: Vec<Collection> = all.values().map(|c| Collection::clone(c)).collect();
        for collection in all.values_mut() {
            Arc::make_mut(collection).to_many = core_model::registry::to_many_of(collection.clone().name(), &children);
        }
        let scopes = objects("scopes");
        let collections = all
            .iter()
            .filter_map(|(name, collection)| {
                let scope = scope_of(collection, scopes.get(name))?;
                let collection = Arc::clone(collection);
                Some((name.clone(), Scoped { collection, scope }))
            })
            .collect();
        let rows = objects("records")
            .into_iter()
            .map(|(name, rows)| {
                let rows = rows
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|row| whole(&all[&name], row.as_object().unwrap()))
                    .collect();
                (name, rows)
            })
            .collect();
        let metrics = json
            .get("metrics")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|row| Metric::from_record(row.as_object().unwrap()).unwrap())
            .map(|metric| (metric.name.clone(), metric))
            .collect();
        let clock = objects("clock");
        let text = |name: &str| clock.get(name).and_then(Value::as_str).map(str::to_owned);
        let time_zone = text("timeZone").unwrap_or_else(|| "UTC".to_owned());
        let mut limits = limits();
        let given = objects("limits");
        let number = |name: &str| given.get(name).and_then(Value::as_u64);
        limits.max_groups = number("maxGroups").unwrap_or(limits.max_groups);
        limits.max_records = number("maxRecords").unwrap_or(limits.max_records);
        let users = Arc::clone(&all["users"]);
        World {
            collections,
            all,
            rows,
            metrics,
            texts: objects("texts")
                .into_iter()
                .map(|(key, text)| (key, text.as_str().unwrap().to_owned()))
                .collect(),
            clock: Clock {
                now: text("now")
                    .unwrap_or_else(|| "2026-06-15T10:00:00Z".to_owned())
                    .parse()
                    .unwrap(),
                zone: TimeZone::get(&time_zone).unwrap(),
                time_zone,
                week_start: 1,
                user: text("user").map(|id| users.prefixes.wire("users", &id)),
                org_node: text("orgNode").map(|id| users.prefixes.wire("org-nodes", &id)),
            },
            limits,
        }
    }

    /// The facts a check asked for, as core loads them.
    pub fn facts(&self, needs: &Needs, facts: &mut Facts) {
        for name in &needs.collections {
            facts
                .collections
                .insert(name.clone(), self.collections.get(name).cloned());
        }
        for name in &needs.metrics {
            facts
                .metrics
                .insert(name.clone(), self.metrics.get(name).cloned().map(Arc::new));
        }
        for key in &needs.texts {
            let text = self.texts.get(key).unwrap_or(key).clone();
            facts.texts.insert(key.clone(), text);
        }
    }

    /// Checks `definition` until nothing is missing.
    pub fn check(&self, definition: &Value) -> (Checked, Facts) {
        let mut facts = Facts {
            collections: BTreeMap::new(),
            metrics: BTreeMap::new(),
            texts: BTreeMap::new(),
            limits: self.limits,
            clock: self.clock.clone(),
        };
        loop {
            let checked = check(definition, &facts);
            if checked.needs.is_empty() {
                return (checked, facts);
            }
            self.facts(&checked.needs, &mut facts);
        }
    }

    /// The records in memory.
    pub fn memory(&self) -> Memory {
        Memory {
            rows: self.rows.clone(),
            statements: Vec::new(),
            stop_after: None,
        }
    }

    /// The result of `definition` in memory; its problems when it is not sound.
    pub fn run(&self, definition: &Value, parameters: &Value) -> Result<Value, Value> {
        self.run_on(definition, parameters, &mut self.memory())
    }

    /// [`Self::run`] on `reads`.
    pub fn run_on(&self, definition: &Value, parameters: &Value, reads: &mut Memory) -> Result<Value, Value> {
        futures::executor::block_on(self.run_with(definition, parameters, reads))
    }

    /// [`Self::run`] on any reads, such as a database's.
    pub async fn run_with<R>(&self, definition: &Value, parameters: &Value, reads: &mut R) -> Result<Value, Value>
    where
        R: Reads,
        R::Error: std::fmt::Debug,
    {
        let (checked, facts) = self.check(definition);
        let Some(sound) = checked.sound else {
            return Err(checked.problems.iter().map(crate::problem::Problem::json).collect());
        };
        let given = parameters.as_object().cloned().unwrap_or_default();
        crate::run::run(&sound, &given, None, &facts, reads)
            .await
            .map(|ran| ran.result)
            .map_err(|error| json!(format!("{error:?}")))
    }
}

/// A row with every served field, so no condition on it is undecidable.
fn whole(collection: &Collection, given: &Map<String, Value>) -> Image {
    let mut row: Image = collection
        .fields
        .iter()
        .filter(|f| !f.spec.server_only)
        .map(|f| (f.name().to_owned(), Value::Null))
        .collect();
    for (name, value) in given {
        assert!(
            name == "id" || row.contains_key(name),
            "{name} is no field of {}",
            collection.name()
        );
        row.insert(name.clone(), value.clone());
    }
    row
}

fn scope_of(collection: &Collection, scope: Option<&Value>) -> Option<ReadScope> {
    let scope = match scope {
        None => return Some(ReadScope::testing_all()),
        Some(Value::String(none)) if none == "none" => return None,
        Some(scope) => scope,
    };
    let mut out = match scope.get("rows").and_then(Value::as_object) {
        Some(rows) => ReadScope::testing_rows(grammar::filters(&filter_params(rows), collection, 100).unwrap()),
        None => ReadScope::testing_all(),
    };
    if let Some(hidden) = scope.get("hidden").and_then(Value::as_array) {
        let hidden: BTreeSet<&str> = hidden.iter().filter_map(Value::as_str).collect();
        let shown: Vec<&str> = collection
            .fields
            .iter()
            .map(core_model::Field::name)
            .filter(|name| !hidden.contains(name))
            .collect();
        out = out.testing_fields(&shown);
    }
    Some(out)
}

/// The labels a test's caller reads: the same from memory and from a database.
pub fn labels(labels: &[Labels]) -> Vec<Vec<String>> {
    labels
        .iter()
        .map(|asked| {
            asked
                .values
                .iter()
                .map(|value| match value {
                    Value::Null => "(empty)".to_owned(),
                    Value::Bool(true) => "Yes".to_owned(),
                    Value::Bool(false) => "No".to_owned(),
                    Value::String(text) => format!("[{text}]"),
                    other => other.to_string(),
                })
                .collect()
        })
        .collect()
}

/// The statements over rows in memory.
#[derive(Clone, Debug)]
pub struct Memory {
    pub rows: BTreeMap<String, Vec<Image>>,
    /// The statements run, by name.
    pub statements: Vec<&'static str>,
    /// Run out of time after this many statements.
    pub stop_after: Option<usize>,
}

/// One row of the relation: each part's record, and whether it is one the caller cannot open.
struct Joined<'r> {
    parts: Vec<Option<&'r Image>>,
    closed: Vec<bool>,
}

impl Joined<'_> {
    fn value(&self, column: &Column) -> Value {
        self.parts[column.part]
            .and_then(|image| eval::value_of(&column.field, image))
            .map_or(Value::Null, |value| value.into_owned())
    }

    /// The value of a key, a measure or a listed field: `None` for one the caller cannot open.
    fn seen(&self, column: &Column, follows: Option<usize>) -> Option<Value> {
        let part = follows.map_or(column.part, |join| join + 1);
        (!self.closed[part]).then(|| self.value(column))
    }

    fn admits(&self, relation: &Relation, filter: &Filter) -> bool {
        match filter {
            Filter::All(parts) => parts.iter().all(|f| self.admits(relation, f)),
            Filter::Any(parts) => parts.iter().any(|f| self.admits(relation, f)),
            Filter::Is { part, .. } if self.closed[*part] => false,
            Filter::Is { part, condition } => match self.parts[*part] {
                Some(image) => eval::condition(condition, image).expect("a condition memory decides"),
                None => matches!(condition, Condition::IsNull { null: true, .. }),
            },
            Filter::Grouped(key, groups) => {
                let group = atom(relation, key, self).pick();
                match groups {
                    Outer::All => true,
                    Outer::Only(picks) => picks.contains(&group),
                    Outer::Except(picks) => !picks.contains(&group),
                }
            }
        }
    }
}

fn number(value: &Value) -> Decimal {
    let text = value.as_str().map_or_else(|| value.to_string(), str::to_owned);
    text.parse()
        .or_else(|_| Decimal::from_scientific(&text))
        .expect("a number")
}

/// The order of two values that are not null.
fn compare(kind: Option<BinKind>, a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Bool(a), Value::Bool(b)) => a.cmp(b),
        (Value::Number(_), _) | (_, Value::Number(_)) => number(a).cmp(&number(b)),
        (Value::String(a), Value::String(b)) => match kind {
            Some(BinKind::Number) => number(&json!(a)).cmp(&number(&json!(b))),
            Some(BinKind::Instant) => instant(a).cmp(&instant(b)),
            _ => a.as_bytes().cmp(b.as_bytes()),
        },
        _ => a.to_string().cmp(&b.to_string()),
    }
}

fn instant(text: &str) -> jiff::Timestamp {
    text.parse().unwrap()
}

/// How a field's values compare.
fn kind_of(column: &Column) -> Option<BinKind> {
    use core_catalogs::StorageType;
    match column.field.storage {
        StorageType::Integer | StorageType::Float | StorageType::Decimal => Some(BinKind::Number),
        StorageType::Date => Some(BinKind::Date),
        StorageType::Datetime => Some(BinKind::Instant),
        _ => None,
    }
}

fn raw(column: &Column, value: &Value) -> String {
    match (kind_of(column), value) {
        (Some(BinKind::Number), value) => number(value).normalize().to_string(),
        (Some(BinKind::Instant), Value::String(text)) => instant(text).to_string(),
        (_, Value::String(text)) => text.clone(),
        (_, other) => other.to_string(),
    }
}

impl Memory {
    fn ran<E>(&mut self, name: &'static str) -> Result<(), Stopped<E>> {
        self.statements.push(name);
        match self.stop_after {
            Some(most) if self.statements.len() > most => Err(Stopped::TimedOut),
            _ => Ok(()),
        }
    }

    fn readable(&self, at: &Scoped) -> Vec<&Image> {
        self.rows
            .get(at.collection.name())
            .into_iter()
            .flatten()
            .filter(|row| eval::matches(at.scope.conditions(), row).expect("a scope memory decides"))
            .collect()
    }

    fn joined(&self, relation: &Relation) -> Vec<Joined<'_>> {
        let targets: Vec<Option<BTreeMap<&str, &Image>>> = relation
            .joins
            .iter()
            .map(|join| {
                let rows = self.readable(join.target.as_ref()?);
                Some(rows.into_iter().map(|row| (row["id"].as_str().unwrap(), row)).collect())
            })
            .collect();
        self.readable(&relation.root)
            .into_iter()
            .map(|root| {
                let mut out = Joined {
                    parts: vec![Some(root)],
                    closed: vec![false],
                };
                for (join, targets) in relation.joins.iter().zip(&targets) {
                    let reference = out.value(&Column {
                        part: join.from,
                        field: join.reference.clone(),
                    });
                    let found = reference.as_str().and_then(|id| targets.as_ref()?.get(id).copied());
                    let closed = out.closed[join.from] || (!reference.is_null() && found.is_none());
                    out.parts.push(found);
                    out.closed.push(closed);
                }
                out
            })
            .filter(|row| relation.filter.as_ref().is_none_or(|f| row.admits(relation, f)))
            .collect()
    }
}

fn atom(relation: &Relation, key: &Key, row: &Joined<'_>) -> Atom {
    let Some(value) = row.seen(&key.column, key.follows) else {
        return Atom::NoAccess;
    };
    if value.is_null() {
        return Atom::Value {
            raw: String::new(),
            value,
        };
    }
    if let Some(bins) = &key.bins {
        let place = bins
            .edges
            .iter()
            .filter(|edge| compare(Some(bins.kind), &json!(edge), &value).is_le())
            .count();
        return Atom::Value {
            raw: place.to_string(),
            value: json!(place),
        };
    }
    Atom::Value {
        raw: raw(&key.column, &value),
        value: answered(relation, &key.column, value),
    }
}

/// A value as a statement answers it: a number as text.
fn answered(relation: &Relation, column: &Column, value: Value) -> Value {
    let value = match (kind_of(column), value) {
        (Some(BinKind::Number), value) if !value.is_null() => json!(raw(column, &value)),
        (_, value) => value,
    };
    served(relation, column, value)
}

fn measured(relation: &Relation, measure: &Measure, rows: &[&Joined<'_>]) -> Measured {
    let rows: Vec<&&Joined<'_>> = rows
        .iter()
        .filter(|row| measure.filter.as_ref().is_none_or(|f| row.admits(relation, f)))
        .collect();
    let codes: BTreeSet<String> = measure
        .currency
        .iter()
        .flat_map(|code| {
            rows.iter()
                .filter_map(|row| row.value(code).as_str().map(str::to_owned))
        })
        .collect();
    let currency = match codes.len() {
        0 => Currency::Unread,
        1 => Currency::One(codes.into_iter().next().unwrap()),
        _ => Currency::Mixed,
    };
    let Some(column) = &measure.column else {
        return Measured {
            count: rows.len() as u64,
            a: Value::Null,
            b: Value::Null,
            currency,
        };
    };
    let mut values: Vec<Value> = rows
        .iter()
        .filter_map(|row| row.seen(column, measure.follows))
        .filter(|value| !value.is_null())
        .collect();
    values.sort_by(|a, b| compare(kind_of(column), a, b));
    let n = values.len();
    let at = |place: usize| values.get(place).cloned().unwrap_or(Value::Null);
    let rank = |p: usize| (p * n).div_ceil(100).saturating_sub(1);
    let sum = || {
        let sum: Decimal = values.iter().map(number).sum();
        if n == 0 {
            Value::Null
        } else {
            json!(sum.normalize().to_string())
        }
    };
    let (a, b) = match measure.function {
        Function::Count | Function::CountDistinct => (Value::Null, Value::Null),
        Function::Sum | Function::Avg => (sum(), Value::Null),
        Function::Min => (at(0), Value::Null),
        Function::Max => (at(n.saturating_sub(1)), Value::Null),
        Function::Median => (at(rank(50)), at(n.saturating_sub(1).saturating_sub(rank(50)))),
        Function::Percentile(p) => (at(rank(usize::from(p))), Value::Null),
    };
    let count = if measure.function == Function::CountDistinct {
        values.iter().map(|v| raw(column, v)).collect::<BTreeSet<_>>().len()
    } else {
        n
    };
    Measured {
        count: count as u64,
        a: answered(relation, column, a),
        b: answered(relation, column, b),
        currency,
    }
}

/// A key's place in the order of the outermost groups: values, "no access", empty.
fn key_order(key: &Key, a: &Atom, b: &Atom) -> Ordering {
    let class = |atom: &Atom| match atom {
        Atom::NoAccess => 1,
        Atom::Value { value: Value::Null, .. } => 2,
        Atom::Value { .. } => 0,
    };
    let option = |atom: &Atom| match atom {
        Atom::Value {
            value: Value::String(text),
            ..
        } => key.options.iter().position(|o| o == text).unwrap_or(key.options.len()),
        _ => 0,
    };
    let text = |atom: &Atom| match atom {
        Atom::Value { raw, value } if value.is_boolean() || !raw.is_empty() => json!(raw),
        _ => json!(""),
    };
    class(a)
        .cmp(&class(b))
        .then_with(|| option(a).cmp(&option(b)))
        .then_with(|| {
            if class(a) == 0 {
                compare(kind_of(&key.column), &text(a), &text(b))
            } else {
                Ordering::Equal
            }
        })
}

/// An order term's number, exact: an average is not rounded first.
fn magnitude(measure: &Measure, of: &Measured) -> Option<(String, Value)> {
    let (count, a) = (Decimal::from(of.count), &of.a);
    let currency = match &of.currency {
        Currency::Mixed => return None,
        Currency::One(code) => code.clone(),
        Currency::Unread => String::new(),
    };
    let text = |number: Decimal| Value::String(number.to_string());
    let value = match measure.function {
        Function::Count | Function::CountDistinct => text(count),
        _ if a.is_null() => return None,
        Function::Avg => text(number(a) / count),
        Function::Median => text(number(a) + number(&of.b)),
        _ => a.clone(),
    };
    Some((currency, value))
}

impl Reads for Memory {
    type Error = String;

    fn extent<'a>(&'a mut self, extent: &'a Extent) -> Answer<'a, Vec<Option<(String, String)>>, String> {
        Box::pin(async move {
            self.ran("extent")?;
            let rows = self.joined(&extent.relation);
            Ok(extent
                .columns
                .iter()
                .map(|column| {
                    let mut values: Vec<Value> = rows
                        .iter()
                        .filter_map(|row| row.seen(column, None))
                        .filter(|v| !v.is_null())
                        .collect();
                    values.sort_by(|a, b| compare(kind_of(column), a, b));
                    let text = |v: &Value| v.as_str().unwrap().to_owned();
                    Some((text(values.first()?), text(values.last()?)))
                })
                .collect())
        })
    }

    fn top<'a>(&'a mut self, top: &'a Top) -> Answer<'a, Vec<Pick>, String> {
        Box::pin(async move {
            self.ran("top")?;
            let rows = self.joined(&top.relation);
            let mut groups: BTreeMap<Pick, (Atom, Vec<&Joined<'_>>)> = BTreeMap::new();
            for row in &rows {
                let atom = atom(&top.relation, &top.key, row);
                groups
                    .entry(atom.pick())
                    .or_insert_with(|| (atom, Vec::new()))
                    .1
                    .push(row);
            }
            let mut out: Vec<(Atom, Vec<Measured>)> = groups
                .into_values()
                .map(|(atom, rows)| {
                    let measured = top.measures.iter().map(|m| measured(&top.relation, m, &rows)).collect();
                    (atom, measured)
                })
                .collect();
            out.sort_by(|(a, x), (b, y)| {
                let class = |atom: &Atom| match atom.pick() {
                    Pick::Raw(_) => 0,
                    Pick::NoAccess => 1,
                    Pick::Empty => 2,
                };
                let mut ordering = class(a).cmp(&class(b));
                for by in &top.order {
                    ordering = ordering.then_with(|| match by.measure {
                        None => {
                            let ordering = key_order(&top.key, a, b);
                            if by.descending { ordering.reverse() } else { ordering }
                        }
                        Some(i) => {
                            let measure = &top.measures[i];
                            match (magnitude(measure, &x[i]), magnitude(measure, &y[i])) {
                                (None, None) => Ordering::Equal,
                                (None, _) => Ordering::Greater,
                                (_, None) => Ordering::Less,
                                (Some((c, a)), Some((d, b))) => c.cmp(&d).then_with(|| {
                                    let kind = match measure.function {
                                        Function::Min | Function::Max => measure.column.as_ref().and_then(kind_of),
                                        _ => Some(BinKind::Number),
                                    };
                                    let ordering = compare(kind, &a, &b);
                                    if by.descending { ordering.reverse() } else { ordering }
                                }),
                            }
                        }
                    });
                }
                ordering.then_with(|| key_order(&top.key, a, b))
            });
            let most = usize::try_from(top.limit).unwrap();
            Ok(out.iter().take(most).map(|(atom, _)| atom.pick()).collect())
        })
    }

    fn groups<'a>(&'a mut self, groups: &'a Groups) -> Answer<'a, Vec<Group>, String> {
        Box::pin(async move {
            self.ran("groups")?;
            let rows = self.joined(&groups.relation);
            let mut out = Vec::new();
            for (set, keys) in groups.sets.iter().enumerate() {
                let mut found: BTreeMap<Vec<Pick>, (Vec<Atom>, Vec<&Joined<'_>>)> = BTreeMap::new();
                // The database answers a total of no rows too.
                if keys.is_empty() {
                    found.insert(Vec::new(), (Vec::new(), Vec::new()));
                }
                for row in &rows {
                    let outer = || groups.keys.first().map(|key| atom(&groups.relation, key, row).pick());
                    let read = match &groups.outer {
                        Outer::All => true,
                        Outer::Only(picks) => !keys.contains(&0) || outer().is_some_and(|o| picks.contains(&o)),
                        Outer::Except(picks) => outer().is_some_and(|o| !picks.contains(&o)),
                    };
                    if read {
                        let atoms: Vec<Atom> = keys
                            .iter()
                            .map(|k| atom(&groups.relation, &groups.keys[*k], row))
                            .collect();
                        let at = atoms.iter().map(Atom::pick).collect();
                        found.entry(at).or_insert_with(|| (atoms, Vec::new())).1.push(row);
                    }
                }
                out.extend(found.into_values().map(|(keys, rows)| {
                    Group {
                        set,
                        keys,
                        measured: groups
                            .measures
                            .iter()
                            .map(|m| measured(&groups.relation, m, &rows))
                            .collect(),
                    }
                }));
            }
            out.truncate(usize::try_from(groups.limit).unwrap());
            Ok(out)
        })
    }

    fn records<'a>(&'a mut self, records: &'a Records) -> Answer<'a, Vec<Row>, String> {
        Box::pin(async move {
            self.ran("records")?;
            let relation = &records.relation;
            let as_key = |i: usize| Key {
                column: records.fields[i].column.clone(),
                follows: records.fields[i].follows,
                bins: None,
                options: records.fields[i].options.clone(),
            };
            let keys: Vec<Key> = (0..records.fields.len()).map(as_key).collect();
            let code = |i: usize, row: &Joined<'_>| {
                let code = records.fields[i].currency.as_ref()?;
                row.value(code).as_str().map(str::to_owned)
            };
            let mut rows = self.joined(relation);
            rows.retain(|row| {
                records.within.iter().all(|(key, groups)| {
                    let group = atom(relation, key, row).pick();
                    match groups {
                        Outer::All => true,
                        Outer::Only(picks) => picks.contains(&group),
                        Outer::Except(picks) => !picks.contains(&group),
                    }
                })
            });
            rows.sort_by(|a, b| {
                let mut ordering = Ordering::Equal;
                for (i, descending) in &records.order {
                    let (x, y) = (atom(relation, &keys[*i], a), atom(relation, &keys[*i], b));
                    ordering = ordering.then_with(|| {
                        let same_class = std::mem::discriminant(&x.pick()) == std::mem::discriminant(&y.pick());
                        let by = key_order(&keys[*i], &x, &y);
                        if !same_class {
                            return by;
                        }
                        let (c, d) = (code(*i, a), code(*i, b));
                        let code = c.is_none().cmp(&d.is_none()).then(c.cmp(&d));
                        code.then(if *descending { by.reverse() } else { by })
                    });
                }
                let root = |row: &Joined<'_>, name: &str| row.parts[0].unwrap()[name].clone();
                let created = |row: &Joined<'_>| root(row, "createdAt").as_str().map(instant);
                // Largest first with nulls first, as the database orders a descending column.
                ordering
                    .then_with(|| match (created(a), created(b)) {
                        (None, None) => Ordering::Equal,
                        (None, _) => Ordering::Less,
                        (_, None) => Ordering::Greater,
                        (Some(a), Some(b)) => b.cmp(&a),
                    })
                    .then_with(|| root(b, "id").as_str().cmp(&root(a, "id").as_str()))
            });
            let root = &relation.root.collection;
            Ok(rows
                .iter()
                .take(usize::try_from(records.limit).unwrap())
                .map(|row| Row {
                    id: root
                        .prefixes
                        .wire(root.name(), row.parts[0].unwrap()["id"].as_str().unwrap()),
                    cells: keys
                        .iter()
                        .enumerate()
                        .map(|(i, key)| {
                            let atom = match atom(relation, key, row) {
                                Atom::Value { value, .. } => Atom::Value {
                                    raw: String::new(),
                                    value,
                                },
                                closed => closed,
                            };
                            (atom, code(i, row))
                        })
                        .collect(),
                })
                .collect())
        })
    }

    fn labels<'a>(&'a mut self, asked: &'a [Labels]) -> Answer<'a, Vec<Vec<String>>, String> {
        Box::pin(async move { Ok(labels(asked)) })
    }
}

/// The world most cases of the conformance set share.
pub const SALES: &str = include_str!("../../../schemas/reporting/conformance/worlds/sales.json");

/// [`SALES`], with `changes` over its members.
pub fn sales(changes: &Value) -> World {
    let mut json: Value = serde_json::from_str(SALES).unwrap();
    merge(&mut json, changes);
    World::read(&json)
}

/// Writes the members of `changes` into `json`, objects member by member.
pub fn merge(json: &mut Value, changes: &Value) {
    match (json, changes) {
        (Value::Object(json), Value::Object(changes)) => {
            for (name, change) in changes {
                merge(json.entry(name.clone()).or_insert(Value::Null), change);
            }
        }
        (json, changes) => *json = changes.clone(),
    }
}

/// A result's cells as text, for tests to read: the row's names, `|`, then each column's values
/// with a `/` before the comparison's.
pub fn table(dataset: &Value) -> Vec<String> {
    let text = |value: &Value| match value {
        Value::Null => "-".to_owned(),
        Value::String(text) => text.clone(),
        Value::Object(money) if money.contains_key("amount") => {
            format!(
                "{} {}",
                money["amount"].as_str().unwrap(),
                money["currency"].as_str().unwrap()
            )
        }
        other => other.to_string(),
    };
    let name = |line: &Value| {
        let keys: Vec<String> = line["keys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|key| match key.get("state") {
                Some(state) => text(state),
                None => text(&key["value"]),
            })
            .collect();
        match line["kind"].as_str().unwrap() {
            "group" => keys.join(","),
            kind if keys.is_empty() => kind.to_owned(),
            kind => format!("{kind} {}", keys.join(",")),
        }
    };
    let cells = |row: &Value| {
        let columns: Vec<String> = row
            .as_array()
            .unwrap()
            .iter()
            .map(|column| {
                let values: Vec<String> = column
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|cell| match cell.get("previous") {
                        Some(previous) => format!("{}/{}", text(&cell["value"]), text(previous)),
                        None if cell.is_null() => "-".to_owned(),
                        None => text(&cell["value"]),
                    })
                    .collect();
                values.join(" ")
            })
            .collect();
        columns.join(" | ")
    };
    if dataset["kind"] == "records" {
        let cell = |cell: &Value| cell.get("state").or(cell.get("value")).map_or_else(String::new, text);
        let row = |row: &Value| {
            row["cells"]
                .as_array()
                .unwrap()
                .iter()
                .map(cell)
                .collect::<Vec<_>>()
                .join(" ")
        };
        return dataset["rows"].as_array().unwrap().iter().map(row).collect();
    }
    let mut out = vec![
        dataset["columns"]
            .as_array()
            .unwrap()
            .iter()
            .map(name)
            .collect::<Vec<_>>()
            .join(" | "),
    ];
    for (row, line) in dataset["rows"].as_array().unwrap().iter().enumerate() {
        out.push(format!("{}: {}", name(line), cells(&dataset["cells"][row])));
    }
    out
}

/// The problems of `definition`, each as `CODE pointer`.
pub fn problems(world: &World, definition: &Value) -> Vec<String> {
    let (checked, _) = world.check(definition);
    checked
        .problems
        .iter()
        .map(|problem| {
            let json = problem.json();
            format!(
                "{} {}",
                json["code"].as_str().unwrap(),
                json["pointer"].as_str().unwrap()
            )
        })
        .collect()
}

/// A definition of one dataset, `key` and `collection` filled in.
pub fn one(dataset: &Value) -> Value {
    let mut whole = json!({"key": "d", "collection": "deals", "values": [{"key": "n", "fn": "count"}]});
    merge(&mut whole, dataset);
    if whole["kind"] == "records" {
        whole.as_object_mut().unwrap().remove("values");
    }
    json!({"schemaVersion": 1, "datasets": [whole]})
}

/// The one dataset of a result as [`table`] shows it.
pub fn shown(world: &World, dataset: &Value) -> Vec<String> {
    let result = world.run(&one(dataset), &json!({})).unwrap();
    assert_eq!(result["datasets"][0]["status"], "ok", "{result:#}");
    table(&result["datasets"][0])
}

/// The conformance set (R51), by file.
pub const CASES: [(&str, &str); 4] = [
    (
        "groups",
        include_str!("../../../schemas/reporting/conformance/groups.json"),
    ),
    (
        "records",
        include_str!("../../../schemas/reporting/conformance/records.json"),
    ),
    (
        "blends",
        include_str!("../../../schemas/reporting/conformance/blends.json"),
    ),
    (
        "access",
        include_str!("../../../schemas/reporting/conformance/access.json"),
    ),
];

/// One case of the conformance set.
#[derive(Clone, Debug)]
pub struct Case {
    /// `<file>: <name>`.
    pub name: String,
    /// The world, in JSON.
    pub world: Value,
    pub definition: Value,
    pub parameters: Value,
    pub expected: Value,
}

/// Every case of the conformance set.
pub fn conformance() -> Vec<Case> {
    let mut out = Vec::new();
    for (file, text) in CASES {
        let set: Value = serde_json::from_str(text).unwrap();
        assert_eq!(set["world"], "sales");
        for case in set["cases"].as_array().unwrap() {
            let mut world: Value = serde_json::from_str(SALES).unwrap();
            merge(&mut world, case.get("world").unwrap_or(&json!({})));
            out.push(Case {
                name: format!("{file}: {}", case["name"].as_str().unwrap()),
                world,
                definition: case["definition"].clone(),
                parameters: case.get("parameters").cloned().unwrap_or(json!({})),
                expected: case["expected"].clone(),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R51: every case, on the evaluator. `KN_UPDATE_DOCS=1` writes the answers; read them before
    /// they are committed.
    #[test]
    fn conformance() {
        let update = std::env::var_os("KN_UPDATE_DOCS").is_some();
        let mut answers = super::conformance().into_iter().map(|case| {
            let found = World::read(&case.world).run(&case.definition, &case.parameters);
            let found = found.unwrap_or_else(|problems| panic!("{}: {problems:#}", case.name));
            if !update {
                assert_eq!(found, case.expected, "{}", case.name);
            }
            found
        });
        for (file, text) in CASES {
            let mut set: Value = serde_json::from_str(text).unwrap();
            for case in set["cases"].as_array_mut().unwrap() {
                let found = answers.next().unwrap();
                case["expected"] = found;
            }
            if update {
                let path = format!(
                    "{}/../../schemas/reporting/conformance/{file}.json",
                    env!("CARGO_MANIFEST_DIR")
                );
                std::fs::write(path, format!("{}\n", serde_json::to_string_pretty(&set).unwrap())).unwrap();
            }
        }
    }
}
