//! The one checker (kn-dev spec p11/01 R19–R23): whether a definition is sound, for one caller.
//! Every caller of a definition asks this and nothing else (R20), and only [`check`] makes the
//! [`Sound`] that [`crate::run`] takes.
//!
//! It is pure. A name it does not find in its [`Facts`] is in [`Checked::needs`]; the host loads
//! those as the caller and checks again, until none is left.
//!
//! What the caller cannot see is a warning, not an error, since the report runs without it
//! (R30–R32); and it is one warning whether it is hidden or does not exist (R21).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_formula::{Engine, FieldSchema, FieldType, ValueType};
use core_query::Operator;
use core_query::grammar::{self, MoneyPart, base_name, query_field};
use core_query::metrics::{self, MeasureDef, Metric, filter_params};
use core_query::report::{Column, Function, Key as SqlKey, Listed, Scoped};
use serde_json::{Map, Value, json};

use crate::access::{self, Asking, Facts, Fault, Found, Kind, Needs, Parts};
use crate::filter::{self, Bind, Leaf, Tree, Unfit};
use crate::model::{self, Body, Bucket, Calc, Definition, Filter, Key, Label, Operand, ParameterType, ValueDef};
use crate::params::{self, Values};
use crate::problem::{Problem, Severity};
use crate::sound::{self, By, Cut, Formula, Hidden, Order, Plain, Shown, Sound, Stop, ValueOf, What};

/// What a check answers.
#[derive(Clone, Debug)]
pub struct Checked {
    /// The problems, in the definition's order.
    pub problems: Vec<Problem>,
    /// The definition, ready to run; `None` with an error.
    pub sound: Option<Sound>,
    /// Each dataset that could be read: its keys and values with their types (R19).
    pub datasets: Vec<Value>,
    /// The parameters only conditions on what the caller cannot see use (kn-dev spec p11/02 R25):
    /// their label and default say what those ask, so nobody is shown them.
    pub withheld: BTreeSet<String>,
    /// What the facts lacked. With any, the rest is not an answer yet.
    pub needs: Needs,
}

impl Checked {
    /// Whether no problem is an error.
    pub fn valid(&self) -> bool {
        !self.problems.iter().any(|p| p.severity == Severity::Error)
    }
}

/// Checks `definition` as the caller of `facts`.
pub fn check(definition: &Value, facts: &Facts) -> Checked {
    let limit = facts.limits.max_definition_bytes;
    if definition.to_string().len() > limit {
        return Checked {
            problems: vec![Problem::new(
                "",
                "REPORT_DEFINITION_TOO_LARGE",
                &[("limit", &limit.to_string())],
            )],
            sound: None,
            datasets: Vec::new(),
            withheld: asked(definition),
            needs: Needs::default(),
        };
    }
    let (read, problems) = model::read(definition);
    let asking = Asking::new(facts);
    let mut checker = Checker {
        asking: &asking,
        samples: read
            .parameters
            .iter()
            .map(|p| (p.key.clone(), params::sample(p)))
            .collect(),
        definition: &read,
        problems,
        seen: BTreeSet::new(),
    };
    checker.parameters();
    let datasets = checker.datasets();
    let withheld: BTreeSet<String> = asked(definition).difference(&checker.seen).cloned().collect();
    let mut problems = checker.problems;
    problems.extend(crate::layout::check(&read));
    problems.sort_by_key(|problem| place(definition, &problem.pointer));
    let shapes = datasets.iter().flatten().filter_map(|d| shape(d, &datasets)).collect();
    let sound = (!problems.iter().any(|p| p.severity == Severity::Error)).then(|| Sound {
        parameters: read
            .parameters
            .iter()
            .filter(|parameter| !withheld.contains(&parameter.key))
            .cloned()
            .collect(),
        datasets: datasets.into_iter().flatten().collect(),
    });
    Checked {
        problems,
        sound,
        datasets: shapes,
        withheld,
        needs: asking.needs(),
    }
}

/// The keys of the parameters the conditions of `definition` take their value from.
fn asked(definition: &Value) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut left = vec![definition];
    while let Some(value) = left.pop() {
        match value {
            Value::Object(members) => {
                out.extend(members.get("param").and_then(Value::as_str).map(str::to_owned));
                left.extend(members.values());
            }
            Value::Array(items) => left.extend(items),
            _ => {}
        }
    }
    out
}

/// Where a pointer stands: list items in order, members by name.
fn place(definition: &Value, pointer: &str) -> Vec<(usize, String)> {
    let mut at = Some(definition);
    pointer
        .split('/')
        .skip(1)
        .map(|token| {
            let list = at.is_some_and(Value::is_array);
            let index = token.parse::<usize>().ok().filter(|_| list);
            at = at.and_then(|value| match index {
                Some(i) => value.get(i),
                None => value.get(token.replace("~1", "/").replace("~0", "~")),
            });
            (
                index.unwrap_or(0),
                if index.is_some() {
                    String::new()
                } else {
                    token.to_owned()
                },
            )
        })
        .collect()
}

/// Why a name gives nothing.
enum Gone {
    /// The caller cannot see it: said, and taken out.
    Hidden,
    /// An error: said.
    Broken,
}

struct Checker<'a> {
    asking: &'a Asking<'a>,
    samples: Values,
    definition: &'a Definition,
    problems: Vec<Problem>,
    /// The parameters a condition on a field the caller sees uses.
    seen: BTreeSet<String>,
}

/// One dataset while it is checked.
struct Table<'a> {
    root: &'a Scoped,
    parts: Parts,
    /// The currency each amount's path is pinned to by the dataset's own filter; `None` when a
    /// parameter gives it.
    pins: BTreeMap<String, Option<String>>,
}

/// The function's name in a definition.
pub(crate) fn name_of(function: Function) -> &'static str {
    match function {
        Function::Count => "count",
        Function::CountDistinct => "countDistinct",
        Function::Sum => "sum",
        Function::Avg => "avg",
        Function::Min => "min",
        Function::Max => "max",
        Function::Median => "median",
        Function::Percentile(_) => "percentile",
    }
}

/// The field `found` as a client prints it, under its own label.
pub(crate) fn shown(key: &str, found: &Found) -> Shown {
    let node = found.field.name == core_model::tree::ORG_NODE_FIELD;
    Shown {
        key: key.to_owned(),
        label: found.label.clone(),
        kind: found.kind,
        format: None,
        target: found
            .target
            .clone()
            .or_else(|| found.definition()?.target().filter(|_| node).map(str::to_owned)),
        source: Some((found.collection.name().to_owned(), found.field.name.clone())),
    }
}

/// The key that groups by `found`, its references followed in `parts`.
pub(crate) fn sound_key(
    asking: &Asking<'_>,
    parts: &mut Parts,
    found: &Found,
    shown: Shown,
    cut: Option<Cut>,
) -> sound::Key {
    let column = parts.column(asking, found);
    let follows = parts.itself(asking, found, column.part);
    sound::Key {
        shown,
        sql: SqlKey {
            column,
            follows,
            bins: None,
            options: found.options(),
        },
        cut,
    }
}

impl Checker<'_> {
    fn report(&mut self, pointer: impl Into<String>, code: &'static str, names: &[(&str, &str)]) {
        self.problems.push(Problem::new(pointer, code, names));
    }

    fn label(&self, label: Option<&Label>, own: &str) -> String {
        match label {
            Some(Label::Text(text)) => text.clone(),
            Some(Label::Message(key)) => self.asking.text(key),
            None => own.to_owned(),
        }
    }

    /// The field `path` of `root`, its fault said at `pointer`.
    fn field(&mut self, root: &Scoped, path: &str, pointer: &str) -> Result<Found, Gone> {
        let fault = match access::resolve(self.asking, root, path) {
            Ok(found) => return Ok(found),
            Err(fault) => fault,
        };
        let depth = self.asking.facts.limits.max_path_depth.to_string();
        match fault {
            Fault::Unavailable => {
                self.report(pointer, "REPORT_FIELD_UNAVAILABLE", &[("name", path)]);
                return Err(Gone::Hidden);
            }
            Fault::Invalid => self.report(pointer, "REPORT_PATH_INVALID", &[("name", path)]),
            Fault::TooLong => self.report(pointer, "REPORT_PATH_TOO_LONG", &[("name", path), ("limit", &depth)]),
            Fault::ToMany(child) => self.report(pointer, "REPORT_PATH_TO_MANY", &[("name", &child)]),
            Fault::Computed => self.report(pointer, "REPORT_FIELD_COMPUTED", &[("name", path)]),
            Fault::Protected => self.report(pointer, "REPORT_FIELD_PROTECTED", &[("name", path)]),
        }
        Err(Gone::Broken)
    }

    fn parameters(&mut self) {
        for parameter in &self.definition.parameters {
            if let Label::Message(key) = &parameter.label {
                self.asking.text(key);
            }
            if let Some((collection, field)) = &parameter.field {
                let pointer = format!("{}/field", parameter.pointer);
                match self.asking.collection(collection) {
                    None => self.report(
                        format!("{pointer}/collection"),
                        "REPORT_COLLECTION_UNAVAILABLE",
                        &[("name", collection)],
                    ),
                    Some(at) => {
                        let pointer = format!("{pointer}/field");
                        if let Ok(found) = self.field(at, field, &pointer)
                            && found.kind != Kind::Picklist
                        {
                            self.report(pointer, "REPORT_MEMBER_INVALID", &[("expected", "a picklist field")]);
                        }
                    }
                }
            }
            if let Some(collection) = &parameter.collection
                && self.asking.collection(collection).is_none()
            {
                self.report(
                    format!("{}/collection", parameter.pointer),
                    "REPORT_COLLECTION_UNAVAILABLE",
                    &[("name", collection)],
                );
            }
        }
    }

    /// The datasets, `None` for one with an error. Blends come after the datasets they read.
    fn datasets(&mut self) -> Vec<Option<sound::Dataset>> {
        let definition = self.definition;
        let mut out: Vec<Option<sound::Dataset>> = Vec::new();
        for dataset in &definition.datasets {
            let before = self.errors();
            let body = match &dataset.body {
                Body::Groups(groups) => self.groups(dataset, groups).map(sound::Body::Groups),
                Body::Records(records) => self.records(dataset, records).map(sound::Body::Records),
                Body::Blend(_) => None,
            };
            out.push(body.filter(|_| self.errors() == before).map(|body| sound::Dataset {
                key: dataset.key.clone(),
                title: dataset.title.clone(),
                body,
            }));
        }
        for (place, dataset) in definition.datasets.iter().enumerate() {
            if let Body::Blend(blend) = &dataset.body {
                let before = self.errors();
                let blend = self.blend(dataset, blend, &out);
                out[place] = blend.filter(|_| self.errors() == before).map(|blend| sound::Dataset {
                    key: dataset.key.clone(),
                    title: dataset.title.clone(),
                    body: sound::Body::Blend(blend),
                });
            }
        }
        out
    }

    fn errors(&self) -> usize {
        self.problems.iter().filter(|p| p.severity == Severity::Error).count()
    }

    /// The root of a dataset: `Err(NoAccess)` when the caller cannot read it, `None` with an
    /// error.
    fn root(&mut self, pointer: &str, collection: &str) -> Option<Result<&'_ Scoped, Stop>>
    where
        Self: Sized,
    {
        let pointer = format!("{pointer}/collection");
        match self.asking.collection(collection) {
            None => {
                self.report(pointer, "REPORT_COLLECTION_UNAVAILABLE", &[("name", collection)]);
                Some(Err(Stop::NoAccess))
            }
            Some(at) if !access::may_start(&at.collection) => {
                self.report(
                    pointer,
                    "REPORT_COLLECTION_NOT_SUPPORTED",
                    &[("name", &at.collection.spec.display_name)],
                );
                None
            }
            Some(at) => Some(Ok(at)),
        }
    }

    // --- filters -------------------------------------------------------------------------------

    /// The currencies the conditions directly in the outer `all` pin.
    fn pins(&self, filter: Option<&Filter>) -> BTreeMap<String, Option<String>> {
        let Some(Filter::All(parts)) = filter else {
            return BTreeMap::new();
        };
        parts
            .iter()
            .filter_map(|part| match part {
                Filter::Condition(c) if c.op == "eq" => {
                    let path = c.field.strip_suffix(".currency")?;
                    match &c.value {
                        Operand::One(Value::String(code)) => Some((path.to_owned(), Some(code.clone()))),
                        Operand::Param(_) => Some((path.to_owned(), None)),
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect()
    }

    /// A filter with its names resolved. `Err(Hidden)` when it names a field the caller cannot
    /// read (R31).
    fn tree(
        &mut self,
        table: &mut Table<'_>,
        filter: &Filter,
        pins: &BTreeMap<String, Option<String>>,
    ) -> Result<Tree, Gone> {
        let list = |checker: &mut Self, table: &mut Table<'_>, parts: &[Filter]| -> Result<Vec<Tree>, Gone> {
            // Every part is checked, so every problem is said; the first loss is the answer.
            let mut out = Vec::new();
            let mut gone = None;
            for part in parts {
                match checker.tree(table, part, pins) {
                    Ok(tree) => out.push(tree),
                    Err(Gone::Broken) => gone = Some(Gone::Broken),
                    Err(Gone::Hidden) => gone = gone.or(Some(Gone::Hidden)),
                }
            }
            gone.map_or(Ok(out), Err)
        };
        match filter {
            Filter::All(parts) => list(self, table, parts).map(Tree::All),
            Filter::Any(parts) => list(self, table, parts).map(Tree::Any),
            Filter::Condition(condition) => self.leaf(table, condition, pins).map(|leaf| Tree::Leaf(Box::new(leaf))),
        }
    }

    fn leaf(
        &mut self,
        table: &mut Table<'_>,
        condition: &model::Condition,
        pins: &BTreeMap<String, Option<String>>,
    ) -> Result<Leaf, Gone> {
        let at = |member: &str| format!("{}/{member}", condition.pointer);
        let found = self.field(table.root, &condition.field, &at("field"))?;
        if let Operand::Param(key) = &condition.value {
            self.seen.insert(key.clone());
        }
        let names = [("op", condition.op.as_str()), ("name", found.label.as_str())];
        let walks = Operator::parse(&condition.op).is_some_and(Operator::is_hierarchy);
        if walks && !found.steps.is_empty() {
            self.report(at("op"), "REPORT_OPERATOR_PATH", &names);
            return Err(Gone::Broken);
        }
        if !filter::admits(&found, &condition.op) {
            self.report(at("op"), "REPORT_OPERATOR_INVALID", &names);
            return Err(Gone::Broken);
        }
        let base = condition.field.strip_suffix(".amount").unwrap_or(&condition.field);
        let leaf = Leaf {
            part: table.parts.column(self.asking, &found).part,
            collection: Arc::clone(&found.collection),
            field: found.field.clone(),
            kind: found.kind,
            op: condition.op.clone(),
            value: condition.value.clone(),
            pinned: pins.get(base).cloned().flatten(),
        };
        if let Operand::Param(key) = &condition.value {
            let Some(parameter) = self.definition.parameters.iter().find(|p| p.key == *key) else {
                if !self.definition.broken_parameters.contains(key) {
                    self.report(
                        at("value/param"),
                        "REPORT_KEY_UNKNOWN",
                        &[("thing", "parameter"), ("name", key)],
                    );
                }
                return Err(Gone::Broken);
            };
            if !filter::takes(&leaf, parameter) {
                self.report(
                    at("value"),
                    "REPORT_PARAMETER_TYPE",
                    &[("param", key), ("name", &found.label)],
                );
                return Err(Gone::Broken);
            }
        }
        let bind = Bind {
            values: &self.samples,
            clock: &self.asking.facts.clock,
            in_max: self.asking.facts.limits.in_max,
            compare: None,
        };
        // An option a picklist lost, or a text no parameter can sample, is no fault of the type.
        match leaf.bind(bind) {
            Err(Unfit::Currency) => {
                self.report(at("field"), "REPORT_CURRENCY_OPEN", &[("name", &found.label)]);
                Err(Gone::Broken)
            }
            Err(Unfit::Value) if !self.unsampled(&condition.value) => {
                self.report(at("value"), "REPORT_VALUE_INVALID", &[("name", &found.label)]);
                Err(Gone::Broken)
            }
            _ => Ok(leaf),
        }
    }

    /// Whether the sample of a text parameter says nothing about the field's own form.
    fn unsampled(&self, value: &Operand) -> bool {
        let Operand::Param(key) = value else { return false };
        self.definition.parameters.iter().any(|p| {
            p.key == *key && p.default.is_none() && matches!(p.kind, ParameterType::Text | ParameterType::Choice)
        })
    }

    // --- keys and values -----------------------------------------------------------------------

    fn shown(&self, key: &str, label: Option<&Label>, format: Option<&Value>, found: &Found) -> Shown {
        Shown {
            label: self.label(label, &found.label),
            format: format.cloned(),
            ..shown(key, found)
        }
    }

    /// Row and column keys (R5). The hidden ones are counted and left out.
    fn keys(&mut self, table: &mut Table<'_>, keys: &[Key], hidden: &mut u64) -> Vec<(sound::Key, String)> {
        let mut out = Vec::new();
        for key in keys {
            let at = |member: &str| format!("{}/{member}", key.pointer);
            let found = match self.field(table.root, &key.field, &at("field")) {
                Ok(found) => found,
                Err(Gone::Hidden) => {
                    *hidden += 1;
                    continue;
                }
                Err(Gone::Broken) => continue,
            };
            if !found.groupable() {
                self.report(at("field"), "REPORT_FIELD_NOT_GROUPABLE", &[("name", &found.label)]);
                continue;
            }
            let cut = match (&key.bucket, found.kind) {
                (None, _) => None,
                (Some(Bucket::Auto), Kind::Date | Kind::Datetime) => Some(Cut::Time(None)),
                (Some(Bucket::Unit(unit)), Kind::Datetime) => Some(Cut::Time(Some(*unit))),
                (Some(Bucket::Unit(unit)), Kind::Date) if unit.applies_to_date() => Some(Cut::Time(Some(*unit))),
                (Some(Bucket::Edges(edges)), Kind::Number) => Some(Cut::Edges(edges.clone())),
                _ => {
                    self.report(at("bucket"), "REPORT_BUCKET_INVALID", &[("name", &found.label)]);
                    continue;
                }
            };
            let shown = self.shown(&key.key, key.label.as_ref(), key.format.as_ref(), &found);
            let made = sound_key(self.asking, &mut table.parts, &found, shown, cut);
            out.push((made, key.field.clone()));
        }
        out
    }

    /// A function of the records (R6), and what its result is.
    #[allow(clippy::too_many_arguments)]
    fn function(
        &mut self,
        table: &mut Table<'_>,
        keys: &[String],
        pointer: &str,
        function: Function,
        path: Option<&str>,
        filter: Option<&Filter>,
    ) -> Result<(Plain, Option<Found>), Gone> {
        let found = path
            .map(|path| self.field(table.root, path, &format!("{pointer}/field")))
            .transpose();
        // A value's own filter is checked whatever became of its field, so both are said.
        let mut pins = table.pins.clone();
        pins.extend(self.pins(filter));
        let own = filter.map(|filter| self.tree(table, filter, &pins)).transpose();
        let (found, own) = match (found, own) {
            (Err(Gone::Broken), _) | (_, Err(Gone::Broken)) => return Err(Gone::Broken),
            (Err(Gone::Hidden), _) | (_, Err(Gone::Hidden)) => return Err(Gone::Hidden),
            (Ok(found), Ok(own)) => (found, own),
        };
        let mut plain = Plain {
            function,
            column: None,
            follows: None,
            filter: own,
            own: Vec::new(),
            texts: Vec::new(),
            fixed: None,
            currency: None,
            table: None,
        };
        let Some(mut found) = found else {
            return Ok((plain, None));
        };
        let path = path.unwrap_or_default();
        let base = path.strip_suffix(".amount").unwrap_or(path);
        let whole = found.kind == Kind::Money && found.field.money.is_none();
        if whole && let Some(amount) = found.sibling(&format!("{}.amount", found.field.name)) {
            found = amount;
        }
        let single = !found.field.config.many && found.field.codec.is_none();
        let fits = match function {
            Function::Count => true,
            Function::CountDistinct => found.groupable(),
            Function::Min | Function::Max => {
                single && found.kind != Kind::Reference && Operator::Gt.applies_to(found.field.storage)
            }
            _ => single && matches!(found.kind, Kind::Number | Kind::Money),
        };
        if !fits {
            self.report(
                format!("{pointer}/field"),
                "REPORT_FUNCTION_TYPE",
                &[("fn", name_of(function)), ("name", &found.label)],
            );
            return Err(Gone::Broken);
        }
        if found.kind == Kind::Money {
            let currency = format!("{base}.currency");
            plain.fixed = found.fixed_currency();
            plain.table = found.definition().map(core_model::Field::currency_table);
            if plain.fixed.is_none() {
                if !pins.contains_key(base) && !keys.contains(&currency) {
                    let problem = Problem::new(
                        format!("{pointer}/field"),
                        "REPORT_CURRENCY_OPEN",
                        &[("name", &found.label)],
                    );
                    self.problems.push(problem.fixable("currencyPath", currency));
                    return Err(Gone::Broken);
                }
                let own = base_name(&found.collection, &found.field.name).to_owned();
                plain.currency = found
                    .sibling(&format!("{own}.currency"))
                    .map(|code| table.parts.column(self.asking, &code));
            }
        }
        let column = table.parts.column(self.asking, &found);
        plain.follows = (function == Function::CountDistinct)
            .then(|| table.parts.itself(self.asking, &found, column.part))
            .flatten();
        plain.column = Some(column);
        Ok((plain, Some(found)))
    }

    /// A metric as a value (R8). `keys` are the dataset's key paths, `ranges` the paths of its
    /// date ranges.
    fn metric(
        &mut self,
        table: &mut Table<'_>,
        keys: &[(&str, String)],
        ranges: &[String],
        pointer: &str,
        name: &str,
    ) -> Result<(What, Kind, Arc<Metric>), Gone> {
        let pointer = format!("{pointer}/metric");
        let Some(metric) = access::metric(self.asking, name) else {
            self.report(pointer, "REPORT_METRIC_UNAVAILABLE", &[("name", name)]);
            return Err(Gone::Hidden);
        };
        let shown = metric.display_name.as_str();
        if metric.collection != table.root.collection.name() {
            self.report(pointer, "REPORT_METRIC_COLLECTION", &[("name", shown)]);
            return Err(Gone::Broken);
        }
        if let Some(time) = &metric.time_field
            && !ranges.is_empty()
            && !ranges.contains(time)
        {
            let label = field_label(table.root, time);
            self.report(
                pointer.clone(),
                "METRIC_TIME_FIELD_DIFFERS",
                &[("name", shown), ("field", &label)],
            );
        }
        self.undeclared_dimensions(&pointer, metric, keys);
        let sides: Vec<(Plain, Kind)> = metric
            .measure
            .sides()
            .into_iter()
            .map(|side| self.side(table, keys, &pointer, metric, side))
            .collect::<Result<_, _>>()?;
        let mut sides = sides.into_iter();
        let (what, kind) = match (&metric.measure, sides.next(), sides.next()) {
            (MeasureDef::Ratio { .. }, Some((n, _)), Some((d, _))) => (What::Ratio(Box::new((n, d))), Kind::Number),
            (_, Some((plain, kind)), _) => (What::Plain(Box::new(plain)), kind),
            _ => return Err(Gone::Hidden),
        };
        Ok((what, kind, Arc::clone(metric)))
    }

    /// §5 Q1: a report may split a metric by a field the metric does not declare. This is the one
    /// place that says so; to refuse such a split instead, give the code the severity `error` in
    /// `report-problems.json`.
    fn undeclared_dimensions(&mut self, pointer: &str, metric: &Metric, keys: &[(&str, String)]) {
        for (label, path) in keys {
            let declared = metric.time_field.as_ref() == Some(path) || metric.dimension(path).is_some();
            if !declared {
                self.report(
                    pointer,
                    "METRIC_DIMENSION_NOT_DECLARED",
                    &[("name", &metric.display_name), ("field", label)],
                );
            }
        }
    }

    fn side(
        &mut self,
        table: &Table<'_>,
        keys: &[(&str, String)],
        pointer: &str,
        metric: &Metric,
        side: &metrics::Simple,
    ) -> Result<(Plain, Kind), Gone> {
        let collection = &table.root.collection;
        let unavailable = |checker: &mut Self| {
            checker.report(pointer, "REPORT_METRIC_UNAVAILABLE", &[("name", &metric.name)]);
            Gone::Hidden
        };
        let mut params = Vec::new();
        for (base, code) in &table.pins {
            if let Some(code) = code.as_ref().filter(|_| !base.contains('.')) {
                params.push((format!("filter[{base}.currency][eq]"), code.clone()));
            }
        }
        for filter in metric.filter.iter().chain(side.filter.iter()) {
            params.extend(filter_params(filter));
        }
        let Ok(conditions) = grammar::filters(&params, collection, self.asking.facts.limits.in_max) else {
            return Err(unavailable(self));
        };
        let function = match side.kind {
            metrics::Kind::Count => Function::Count,
            metrics::Kind::Sum => Function::Sum,
            metrics::Kind::Avg => Function::Avg,
            metrics::Kind::Min => Function::Min,
            metrics::Kind::Max => Function::Max,
        };
        let mut plain = Plain {
            function,
            column: None,
            follows: None,
            filter: None,
            own: conditions
                .into_iter()
                .map(|condition| core_query::report::Filter::Is { part: 0, condition })
                .collect(),
            texts: params.clone(),
            fixed: None,
            currency: None,
            table: None,
        };
        let Some(name) = &side.field else {
            return Ok((plain, Kind::Number));
        };
        let found = access::resolve(self.asking, table.root, name).map_err(|_| unavailable(self))?;
        if found.field.money == Some(MoneyPart::Amount) {
            let base = base_name(collection, name).to_owned();
            let currency = format!("{base}.currency");
            plain.fixed = found.fixed_currency();
            plain.table = found.definition().map(core_model::Field::currency_table);
            if plain.fixed.is_none() {
                let closed = grammar::request_pins(&params, collection).contains_key(&base)
                    || table.pins.contains_key(&base)
                    || keys.iter().any(|(_, path)| *path == currency);
                if !closed {
                    let problem = Problem::new(pointer, "REPORT_CURRENCY_OPEN", &[("name", &found.label)]);
                    self.problems.push(problem.fixable("currencyPath", currency));
                    return Err(Gone::Broken);
                }
                plain.currency = query_field(collection, &currency).map(|field| Column { part: 0, field });
            }
        }
        plain.column = Some(Column {
            part: 0,
            field: found.field.clone(),
        });
        Ok((plain, found.kind))
    }

    // --- groups --------------------------------------------------------------------------------

    fn groups(&mut self, dataset: &model::Dataset, groups: &model::Groups) -> Option<Result<Box<sound::Groups>, Stop>> {
        let asking = self.asking;
        let root = match asking.collection(&groups.collection) {
            Some(at) if access::may_start(&at.collection) => at,
            _ => return self.root(&dataset.pointer, &groups.collection)?.err().map(Err),
        };
        let mut table = Table {
            root,
            parts: Parts::default(),
            pins: self.pins(groups.filter.as_ref()),
        };
        let mut hidden = Hidden::default();
        let mut refused = false;
        let rows = self.keys(&mut table, &groups.rows, &mut hidden.rows);
        let columns = self.keys(&mut table, &groups.columns, &mut hidden.columns);
        let outer_hidden =
            groups.rows.first().map(|k| k.key.as_str()) != rows.first().map(|(k, _)| k.shown.key.as_str());
        let row_keys = rows.len();
        let keys: Vec<(sound::Key, String)> = rows.into_iter().chain(columns).collect();
        let pins = table.pins.clone();
        let filter = match groups
            .filter
            .as_ref()
            .map(|f| self.tree(&mut table, f, &pins))
            .transpose()
        {
            Ok(filter) => filter,
            Err(gone) => {
                refused |= matches!(gone, Gone::Hidden);
                None
            }
        };
        self.compare(dataset, groups);
        let values = self.values(&mut table, groups, &keys, &mut hidden);
        let (sort, sort_hidden) = self.sort(dataset, groups, &keys[..row_keys], &values);
        refused |= sort_hidden;
        if groups.limit.is_some() {
            let pointer = format!("{}/limit", dataset.pointer);
            // Which groups are kept follows the outermost key and, with no order of its own, the
            // first value.
            let decided = groups.sort.iter().any(|s| {
                groups.rows[0..groups.rows.len().min(1)].iter().any(|k| k.key == s.by)
                    || groups.values.iter().any(|v| v.key == s.by)
            });
            let first_hidden = !decided
                && groups.values.first().map(|v| v.key.as_str()) != values.first().map(|v| v.shown.key.as_str())
                && keys[..row_keys].first().is_some_and(|(key, _)| ordered_by_value(key));
            refused |= !groups.rows.is_empty() && (outer_hidden || first_hidden);
            if groups.rows.is_empty() {
                self.report(pointer, "REPORT_LIMIT_ROWS", &[]);
            } else if let Some((key, _)) = keys[..row_keys].first()
                && terms(&sort, &values, key, 0).iter().any(|order| match order.by {
                    By::Value(place) => !matches!(values[place].what, What::Plain(_)),
                    By::Key(_) => false,
                })
            {
                self.report(pointer, "REPORT_LIMIT_BY_CALC", &[]);
            }
        }
        self.totals(dataset, groups);
        if refused {
            return Some(Err(Stop::Refused));
        }
        let limited = limited(&table.parts, filter.as_ref(), &values);
        let drill = self.drill(&table, groups);
        Some(Ok(Box::new(sound::Groups {
            rows: sound::Rows {
                root: root.clone(),
                joins: table.parts.0,
                filter,
                limited,
            },
            keys: keys.into_iter().map(|(key, _)| key).collect(),
            row_keys,
            values,
            compare: groups.compare,
            sort,
            limit: groups.limit,
            totals: groups.totals,
            hidden,
            drill,
        })))
    }

    /// The columns of the records behind a figure: the named ones, or the display field, the key
    /// fields and the measured fields. What nobody named and the caller cannot see is not said.
    fn drill(&mut self, table: &Table<'_>, groups: &model::Groups) -> sound::Drill {
        let mut parts = table.parts.clone();
        let mut hidden = Hidden::default();
        let own: Vec<(String, String)> = match &groups.drill {
            Some(fields) => fields.clone(),
            None => {
                let display = table.root.collection.spec.display_field.clone();
                let keys = groups.rows.iter().chain(&groups.columns).map(|key| key.field.clone());
                let measured = groups.values.iter().filter_map(|value| match &value.what {
                    model::What::Function { field, .. } => field.clone(),
                    _ => None,
                });
                let mut paths: Vec<String> = Vec::new();
                for path in display.into_iter().chain(keys).chain(measured) {
                    // An amount is listed whole, with its currency.
                    let whole = [".amount", ".currency"].iter().find_map(|end| path.strip_suffix(end));
                    let path = whole.map_or(path.clone(), str::to_owned);
                    if !paths.contains(&path) && self.listed(table.root, &path) {
                        paths.push(path);
                    }
                }
                paths.truncate(30);
                paths.into_iter().map(|path| (String::new(), path)).collect()
            }
        };
        let mut keys = BTreeSet::new();
        let mut fields = Vec::new();
        for (i, (pointer, path)) in own.iter().enumerate() {
            let named: String = path.chars().map(|c| if c == '.' { '_' } else { c }).take(36).collect();
            let named = if named.starts_with(|c: char| c.is_ascii_lowercase()) && !keys.contains(&named) {
                named
            } else {
                format!("f{i}")
            };
            keys.insert(named.clone());
            fields.extend(self.list_field(
                table.root,
                &mut parts,
                (&named, path, pointer),
                (None, None),
                &mut hidden,
            ));
        }
        sound::Drill {
            joins: parts.0,
            fields,
            hidden,
        }
    }

    /// Whether the caller can have `path` as a column.
    fn listed(&self, root: &Scoped, path: &str) -> bool {
        access::resolve(self.asking, root, path).is_ok_and(|found| found.kind == Kind::Money || found.groupable())
    }

    /// One column of a detail list; `None` when it is hidden (counted) or wrong (said).
    fn list_field(
        &mut self,
        root: &Scoped,
        parts: &mut Parts,
        (key, path, pointer): (&str, &str, &str),
        (label, format): (Option<&Label>, Option<&Value>),
        hidden: &mut Hidden,
    ) -> Option<(Shown, Listed, Option<sound::Money>)> {
        let asking = self.asking;
        let found = match self.field(root, path, pointer) {
            Ok(found) => found,
            Err(Gone::Hidden) => {
                hidden.values += 1;
                return None;
            }
            Err(Gone::Broken) => return None,
        };
        let money = found.kind == Kind::Money;
        if !(money || found.groupable()) {
            self.report(pointer, "REPORT_FIELD_NOT_LISTABLE", &[("name", &found.label)]);
            return None;
        }
        let base = base_name(&found.collection, &found.field.name).to_owned();
        let shown = self.shown(key, label, format, &found);
        let read = if money {
            found.sibling(&format!("{base}.amount"))
        } else {
            None
        }
        .unwrap_or_else(|| found.clone());
        let column = parts.column(asking, &read);
        let fixed = found.fixed_currency();
        let currency = (money && fixed.is_none())
            .then(|| found.sibling(&format!("{base}.currency")))
            .flatten()
            .map(|code| parts.column(asking, &code));
        let follows = parts.itself(asking, &found, column.part);
        let written = found.definition().filter(|_| money).map(|f| sound::Money {
            fixed,
            table: f.currency_table(),
        });
        Some((
            shown,
            Listed {
                column,
                follows,
                currency,
                options: found.options(),
            },
            written,
        ))
    }

    /// R11: one date range, directly in the outer `all`.
    fn compare(&mut self, dataset: &model::Dataset, groups: &model::Groups) {
        fn count(filter: &Filter) -> usize {
            match filter {
                Filter::All(parts) | Filter::Any(parts) => parts.iter().map(count).sum(),
                Filter::Condition(condition) => usize::from(condition.op == "within"),
            }
        }
        if groups.compare.is_none() {
            return;
        }
        let own = groups.filter.as_ref().map_or(0, count);
        let of_values: usize = groups
            .values
            .iter()
            .map(|value| match &value.what {
                model::What::Function {
                    filter: Some(filter), ..
                } => count(filter),
                _ => 0,
            })
            .sum();
        if own != 1 || of_values != 0 || ranges(groups.filter.as_ref()).len() != 1 {
            let mut problem = Problem::new(format!("{}/compare", dataset.pointer), "REPORT_COMPARE_RANGE", &[]);
            if own + of_values == 0
                && let Some(root) = self.asking.collection(&groups.collection)
                && let Some(date) = crate::sources::default_date(self.asking, root)
            {
                problem = problem.fixable("dateField", date);
            }
            self.problems.push(problem);
        }
    }

    /// The values the caller can see, calculations last to be decided (R6, R12, R30).
    fn values(
        &mut self,
        table: &mut Table<'_>,
        groups: &model::Groups,
        keys: &[(sound::Key, String)],
        hidden: &mut Hidden,
    ) -> Vec<ValueOf> {
        let paths: Vec<String> = keys.iter().map(|(_, path)| path.clone()).collect();
        let labelled: Vec<(&str, String)> = keys
            .iter()
            .map(|(key, path)| (key.shown.label.as_str(), path.clone()))
            .collect();
        let ranges = ranges(groups.filter.as_ref());
        let mut found: BTreeMap<&str, Decided> = BTreeMap::new();
        for value in &groups.values {
            let decided = match &value.what {
                model::What::Function {
                    function,
                    field,
                    filter,
                } => self
                    .function(
                        table,
                        &paths,
                        &value.pointer,
                        *function,
                        field.as_deref(),
                        filter.as_ref(),
                    )
                    .map(|(plain, source)| {
                        let kind = match (function, &source) {
                            (Function::Count | Function::CountDistinct, _) | (_, None) => Kind::Number,
                            (_, Some(source)) => source.kind,
                        };
                        let label = source.as_ref().map_or(value.key.as_str(), |s| s.label.as_str());
                        let shown = Shown {
                            key: value.key.clone(),
                            label: self.label(value.label.as_ref(), label),
                            kind,
                            format: value.format.clone(),
                            target: None,
                            source: None,
                        };
                        let what = What::Plain(Box::new(plain));
                        ValueOf {
                            shown,
                            additive: what.additive(),
                            what,
                        }
                    }),
                model::What::Metric(name) => {
                    self.metric(table, &labelled, &ranges, &value.pointer, name)
                        .map(|(what, kind, metric)| ValueOf {
                            shown: Shown {
                                key: value.key.clone(),
                                label: self.label(value.label.as_ref(), &metric.display_name),
                                kind,
                                format: Some(value.format.clone().unwrap_or_else(|| metric.format())),
                                target: None,
                                source: None,
                            },
                            additive: what.additive(),
                            what,
                        })
                }
                model::What::Calc(_) => continue,
                model::What::From { .. } => Err(Gone::Broken),
            };
            found.insert(
                &value.key,
                match decided {
                    Ok(value) => Decided::Value(Box::new(value)),
                    Err(Gone::Hidden) => Decided::Hidden,
                    Err(Gone::Broken) => Decided::Broken,
                },
            );
        }
        self.calcs(&groups.values, groups.compare.is_some(), found, hidden)
    }

    /// Decides the calculations over `found`, and lists what is left in the definition's order.
    fn calcs<'v>(
        &mut self,
        values: &'v [ValueDef],
        compared: bool,
        mut found: BTreeMap<&'v str, Decided>,
        hidden: &mut Hidden,
    ) -> Vec<ValueOf> {
        let engine = Engine::default();
        let limits = core_formula::Limits::default();
        let calcs: Vec<(&ValueDef, &Calc)> = values
            .iter()
            .filter_map(|value| match &value.what {
                model::What::Calc(calc) => Some((value, calc)),
                _ => None,
            })
            .collect();
        let known: BTreeSet<&str> = values.iter().map(|v| v.key.as_str()).collect();
        // What each calculation reads, by name.
        let mut reads: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for (value, calc) in &calcs {
            let pointer = format!("{}/calc", value.pointer);
            let names = match calc {
                Calc::Expression(expression) => match engine.extract_field_refs(expression, limits) {
                    Ok(names) => names,
                    Err(problem) => {
                        self.report(
                            format!("{pointer}/expression"),
                            "REPORT_CALC_INVALID",
                            &[("problem", &problem.message)],
                        );
                        found.insert(&value.key, Decided::Broken);
                        continue;
                    }
                },
                calc => calc.operand().map(str::to_owned).into_iter().collect(),
            };
            let member = if matches!(calc, Calc::Expression(_)) {
                "expression"
            } else {
                "value"
            };
            let mut sound = true;
            for name in names.iter().filter(|name| !known.contains(name.as_str())) {
                self.report(
                    format!("{pointer}/{member}"),
                    "REPORT_KEY_UNKNOWN",
                    &[("thing", "value"), ("name", name)],
                );
                sound = false;
            }
            if matches!(calc, Calc::Change(_) | Calc::ChangeRatio(_)) && !compared {
                self.report(format!("{pointer}/fn"), "REPORT_CALC_COMPARE", &[("fn", calc.name())]);
                sound = false;
            }
            if !sound {
                found.insert(&value.key, Decided::Broken);
            }
            reads.insert(&value.key, names);
        }
        loop {
            let ready: Vec<(&ValueDef, &Calc)> = calcs
                .iter()
                .filter(|(value, _)| {
                    !found.contains_key(value.key.as_str())
                        && reads
                            .get(value.key.as_str())
                            .is_some_and(|names| names.iter().all(|n| found.contains_key(n.as_str())))
                })
                .copied()
                .collect();
            if ready.is_empty() {
                break;
            }
            for (value, calc) in ready {
                let names = reads.get(value.key.as_str()).cloned().unwrap_or_default();
                let decided = if names
                    .iter()
                    .any(|n| matches!(found.get(n.as_str()), Some(Decided::Broken)))
                {
                    Decided::Broken
                } else if names
                    .iter()
                    .any(|n| matches!(found.get(n.as_str()), Some(Decided::Hidden)))
                {
                    Decided::Hidden
                } else {
                    self.calc(&engine, limits, value, calc, &names, values, &found)
                };
                found.insert(&value.key, decided);
            }
        }
        for (value, _) in calcs.iter().filter(|(v, _)| !found.contains_key(v.key.as_str())) {
            self.report(format!("{}/calc", value.pointer), "REPORT_CALC_CYCLE", &[]);
        }
        // The places of what is left; a value that stays reads only values that stay.
        let mut places: BTreeMap<String, usize> = BTreeMap::new();
        for value in values {
            match found.get(value.key.as_str()) {
                Some(Decided::Value(_)) => {
                    let place = places.len();
                    places.insert(value.key.clone(), place);
                }
                Some(Decided::Hidden) => hidden.values += 1,
                _ => {}
            }
        }
        values
            .iter()
            .filter_map(|value| match found.remove(value.key.as_str()) {
                Some(Decided::Value(mut decided)) => {
                    if let What::Calc(formula) = &mut decided.what {
                        let names = reads.get(value.key.as_str())?;
                        let place = |name: &String| places.get(name).copied();
                        match formula {
                            Formula::Expression(_, read) => {
                                *read = names
                                    .iter()
                                    .map(|name| Some((name.clone(), place(name)?)))
                                    .collect::<Option<_>>()?;
                            }
                            Formula::Function(_, read) => *read = place(names.first()?)?,
                        }
                    }
                    Some(*decided)
                }
                _ => None,
            })
            .collect()
    }

    /// One calculation whose operands are decided and visible.
    #[allow(clippy::too_many_arguments)]
    fn calc(
        &mut self,
        engine: &Engine,
        limits: core_formula::Limits,
        value: &ValueDef,
        calc: &Calc,
        names: &[String],
        values: &[ValueDef],
        found: &BTreeMap<&str, Decided>,
    ) -> Decided {
        let kind_of = |name: &str| match found.get(name) {
            Some(Decided::Value(value)) => value.shown.kind,
            _ => Kind::Other,
        };
        let label = |name: &str| match found.get(name) {
            Some(Decided::Value(value)) => value.shown.label.clone(),
            _ => name.to_owned(),
        };
        let pointer = format!("{}/calc", value.pointer);
        let (kind, formula) = if let Calc::Expression(expression) = calc {
            let schema: FieldSchema = values
                .iter()
                .filter_map(|v| {
                    let Some(Decided::Value(decided)) = found.get(v.key.as_str()) else {
                        return None;
                    };
                    Some((
                        v.key.clone(),
                        FieldType {
                            value_type: match decided.shown.kind {
                                Kind::Number => ValueType::Number,
                                Kind::Money => ValueType::Money,
                                Kind::Boolean => ValueType::Boolean,
                                Kind::Date => ValueType::Date,
                                Kind::Datetime => ValueType::Datetime,
                                _ => ValueType::Text,
                            },
                            nullable: true,
                        },
                    ))
                })
                .collect();
            let compiled = match engine.compile(expression, Some(&schema), limits) {
                Ok(compiled) => compiled,
                Err(problem) => {
                    self.report(
                        format!("{pointer}/expression"),
                        "REPORT_CALC_INVALID",
                        &[("problem", &problem.message)],
                    );
                    return Decided::Broken;
                }
            };
            let kind = match compiled.inferred_type() {
                ValueType::Number => Kind::Number,
                ValueType::Money => Kind::Money,
                ValueType::Boolean => Kind::Boolean,
                ValueType::Date => Kind::Date,
                ValueType::Datetime => Kind::Datetime,
                ValueType::Text => Kind::Text,
                _ => {
                    self.report(
                        format!("{pointer}/expression"),
                        "REPORT_CALC_INVALID",
                        &[("problem", "it gives no single value")],
                    );
                    return Decided::Broken;
                }
            };
            (kind, Formula::Expression(compiled, Vec::new()))
        } else {
            let operand = names.first().map(String::as_str).unwrap_or_default();
            let kind = kind_of(operand);
            if !matches!(kind, Kind::Number | Kind::Money) {
                let problem = format!("\"{}\" is not a number", label(operand));
                self.report(
                    format!("{pointer}/value"),
                    "REPORT_CALC_INVALID",
                    &[("problem", &problem)],
                );
                return Decided::Broken;
            }
            let kind = match calc {
                Calc::ShareOf(..) | Calc::ChangeRatio(_) | Calc::Rank(_) => Kind::Number,
                _ => kind,
            };
            (kind, Formula::Function(calc.clone(), 0))
        };
        let format = value
            .format
            .clone()
            .or_else(|| matches!(calc, Calc::ShareOf(..) | Calc::ChangeRatio(_)).then(|| json!({"kind": "percent"})));
        Decided::Value(Box::new(ValueOf {
            additive: false,
            shown: Shown {
                key: value.key.clone(),
                label: self.label(value.label.as_ref(), &value.key),
                kind,
                format,
                target: None,
                source: None,
            },
            what: What::Calc(formula),
        }))
    }

    /// The order (R16), and whether it names something the caller cannot read.
    fn sort(
        &mut self,
        dataset: &model::Dataset,
        groups: &model::Groups,
        rows: &[(sound::Key, String)],
        values: &[ValueOf],
    ) -> (Vec<Order>, bool) {
        let mut out = Vec::new();
        let mut hidden = false;
        for sort in &groups.sort {
            let known = groups.rows.iter().any(|k| k.key == sort.by) || groups.values.iter().any(|v| v.key == sort.by);
            if !known {
                self.report(
                    sort.pointer.clone(),
                    "REPORT_KEY_UNKNOWN",
                    &[("thing", "row key or value"), ("name", &sort.by)],
                );
                continue;
            }
            let by = rows
                .iter()
                .position(|(k, _)| k.shown.key == sort.by)
                .map(By::Key)
                .or_else(|| values.iter().position(|v| v.shown.key == sort.by).map(By::Value));
            match by {
                None => hidden = true,
                Some(By::Value(place)) if sound::follows_order(values, place) => self.report(
                    sort.pointer.clone(),
                    "REPORT_CALC_INVALID",
                    &[("problem", "it follows the order, so the order cannot follow it")],
                ),
                Some(by) => out.push(Order {
                    by,
                    descending: sort.descending,
                }),
            }
        }
        let _ = dataset;
        (out, hidden)
    }

    fn totals(&mut self, dataset: &model::Dataset, groups: &model::Groups) {
        let pointer = format!("{}/totals", dataset.pointer);
        for (asked, fits, name, expected) in [
            (groups.totals.rows, !groups.rows.is_empty(), "rows", "a row key"),
            (
                groups.totals.columns,
                !groups.columns.is_empty(),
                "columns",
                "a column key",
            ),
            (
                groups.totals.subtotals,
                groups.rows.len() > 1,
                "subtotals",
                "two row keys",
            ),
        ] {
            if asked && !fits {
                self.report(
                    pointer.clone(),
                    "REPORT_TOTALS_INVALID",
                    &[("name", name), ("expected", expected)],
                );
            }
        }
    }

    // --- records -------------------------------------------------------------------------------

    fn records(
        &mut self,
        dataset: &model::Dataset,
        records: &model::Records,
    ) -> Option<Result<Box<sound::Records>, Stop>> {
        let asking = self.asking;
        let root = match asking.collection(&records.collection) {
            Some(at) if access::may_start(&at.collection) => at,
            _ => return self.root(&dataset.pointer, &records.collection)?.err().map(Err),
        };
        let mut table = Table {
            root,
            parts: Parts::default(),
            pins: self.pins(records.filter.as_ref()),
        };
        let mut hidden = Hidden::default();
        let mut refused = false;
        let mut fields = Vec::new();
        for field in &records.fields {
            fields.extend(self.list_field(
                root,
                &mut table.parts,
                (&field.key, &field.field, &format!("{}/field", field.pointer)),
                (field.label.as_ref(), field.format.as_ref()),
                &mut hidden,
            ));
        }
        let pins = table.pins.clone();
        let filter = match records
            .filter
            .as_ref()
            .map(|f| self.tree(&mut table, f, &pins))
            .transpose()
        {
            Ok(filter) => filter,
            Err(gone) => {
                refused |= matches!(gone, Gone::Hidden);
                None
            }
        };
        let mut order = Vec::new();
        for sort in &records.sort {
            if !records.fields.iter().any(|f| f.key == sort.by) {
                self.report(
                    sort.pointer.clone(),
                    "REPORT_KEY_UNKNOWN",
                    &[("thing", "field"), ("name", &sort.by)],
                );
                continue;
            }
            match fields.iter().position(|(shown, _, _)| shown.key == sort.by) {
                Some(place) => order.push((place, sort.descending)),
                None => refused = true,
            }
        }
        if refused {
            return Some(Err(Stop::Refused));
        }
        let limited = limited(&table.parts, filter.as_ref(), &[]);
        Some(Ok(Box::new(sound::Records {
            rows: sound::Rows {
                root: root.clone(),
                joins: table.parts.0,
                filter,
                limited,
            },
            fields,
            order,
            limit: records.limit,
            hidden,
        })))
    }

    // --- blends --------------------------------------------------------------------------------

    fn blend(
        &mut self,
        dataset: &model::Dataset,
        blend: &model::Blend,
        checked: &[Option<sound::Dataset>],
    ) -> Option<sound::Blend> {
        let definition = self.definition;
        let mut of = Vec::new();
        let mut members: Vec<&model::Groups> = Vec::new();
        let mut whole = true;
        for (i, key) in blend.of.iter().enumerate() {
            let pointer = format!("{}/of/{i}", dataset.pointer);
            let Some(place) = definition.datasets.iter().position(|d| d.key == *key) else {
                if !definition.broken_datasets.contains(key) {
                    self.report(pointer, "REPORT_KEY_UNKNOWN", &[("thing", "dataset"), ("name", key)]);
                }
                whole = false;
                continue;
            };
            match &definition.datasets[place].body {
                Body::Groups(groups)
                    if !groups.rows.is_empty()
                        && groups.columns.is_empty()
                        && !groups.limit.is_some_and(|limit| limit.other) =>
                {
                    of.push(place);
                    members.push(groups);
                }
                _ => {
                    self.report(pointer, "REPORT_BLEND_MEMBER", &[("name", key)]);
                    whole = false;
                }
            }
        }
        if !whole {
            return None;
        }
        // The keys as defined; and as this caller sees them, for the types.
        let mut on = Vec::new();
        for (i, names) in blend.on.iter().enumerate() {
            let pointer = format!("{}/on/{i}", dataset.pointer);
            let mut places = Vec::new();
            for (j, (name, member)) in names.iter().zip(&members).enumerate() {
                match member.rows.iter().position(|key| key.key == *name) {
                    Some(place) => places.push(place),
                    None => self.report(
                        format!("{pointer}/{j}"),
                        "REPORT_KEY_UNKNOWN",
                        &[("thing", "row key"), ("name", name)],
                    ),
                }
            }
            if places.len() != members.len() {
                whole = false;
                continue;
            }
            let mut first: Option<&sound::Key> = None;
            let fits = places.iter().enumerate().all(|(j, place)| {
                let bucket = &members[j].rows[*place].bucket;
                // The unit "auto" picks depends on each dataset's own dates.
                if *bucket == Some(Bucket::Auto) || *bucket != members[0].rows[places[0]].bucket {
                    return false;
                }
                let Some(key) = seen(checked, of[j])
                    .and_then(|g| g.row_keys().iter().find(|k| k.shown.key == members[j].rows[*place].key))
                else {
                    return true;
                };
                let same = first
                    .is_none_or(|first| first.shown.kind == key.shown.kind && first.shown.target == key.shown.target);
                first = first.or(Some(key));
                same
            });
            if !fits {
                self.report(pointer, "REPORT_BLEND_KEYS", &[]);
                whole = false;
            }
            on.push(places);
        }
        let matched = |j: usize| -> BTreeSet<usize> { on.iter().filter_map(|places| places.get(j).copied()).collect() };
        if whole && (0..members.len()).any(|j| on.len() != members[j].rows.len() || matched(j).len() != on.len()) {
            self.report(format!("{}/on", dataset.pointer), "REPORT_BLEND_KEYS", &[]);
            whole = false;
        }
        let mut hidden = Hidden::default();
        // A member is closed when its rows, or the keys that match them, are not the caller's.
        let closed: Vec<bool> = of
            .iter()
            .map(|place| seen(checked, *place).is_none_or(|g| g.hidden.rows > 0))
            .collect();
        let mut found: BTreeMap<&str, Decided> = BTreeMap::new();
        for value in &blend.values {
            let model::What::From {
                dataset: key,
                value: name,
            } = &value.what
            else {
                continue;
            };
            let pointer = format!("{}/from", value.pointer);
            let Some(member) = blend.of.iter().position(|k| k == key) else {
                self.report(
                    format!("{pointer}/dataset"),
                    "REPORT_KEY_UNKNOWN",
                    &[("thing", "dataset in \"of\""), ("name", key)],
                );
                found.insert(&value.key, Decided::Broken);
                continue;
            };
            if !members[member].values.iter().any(|v| v.key == *name) {
                self.report(
                    format!("{pointer}/value"),
                    "REPORT_KEY_UNKNOWN",
                    &[("thing", "value"), ("name", name)],
                );
                found.insert(&value.key, Decided::Broken);
                continue;
            }
            let source = seen(checked, of[member])
                .filter(|_| !closed[member])
                .and_then(|g| g.values.iter().find(|v| v.shown.key == *name));
            let decided = match source {
                None => Decided::Hidden,
                Some(source) => Decided::Value(Box::new(ValueOf {
                    shown: Shown {
                        key: value.key.clone(),
                        label: self.label(value.label.as_ref(), &source.shown.label),
                        format: value.format.clone().or_else(|| source.shown.format.clone()),
                        ..source.shown.clone()
                    },
                    what: What::From(member, name.clone()),
                    additive: source.additive,
                })),
            };
            found.insert(&value.key, decided);
        }
        let compared = members.iter().any(|member| member.compare.is_some());
        let values = self.calcs(&blend.values, compared, found, &mut hidden);
        whole.then_some(sound::Blend {
            of,
            on,
            first_only: blend.first_only,
            values,
            hidden,
            closed,
        })
    }
}

/// What became of a value.
enum Decided {
    Value(Box<ValueOf>),
    Hidden,
    Broken,
}

/// The groups dataset at `place`, when the caller sees it.
fn seen(checked: &[Option<sound::Dataset>], place: usize) -> Option<&sound::Groups> {
    match &checked.get(place)?.as_ref()?.body {
        sound::Body::Groups(Ok(groups)) => Some(groups),
        _ => None,
    }
}

fn field_label(root: &Scoped, name: &str) -> String {
    root.collection
        .field(name)
        .map_or_else(|| name.to_owned(), |field| field.spec.label().to_owned())
}

/// The fields of the date ranges directly in the outer `all`.
fn ranges(filter: Option<&Filter>) -> Vec<String> {
    match filter {
        Some(Filter::All(parts)) => parts
            .iter()
            .filter_map(|part| match part {
                Filter::Condition(condition) if condition.op == "within" => Some(condition.field.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether a key's groups are ordered by the first value when no order is given (R16).
pub(crate) fn ordered_by_value(key: &sound::Key) -> bool {
    key.cut.is_none() && key.shown.kind != Kind::Picklist
}

/// The order terms of the groups of `key`, the `level`-th key of its axis: the given ones that
/// apply to it, else the default (R16).
pub(crate) fn terms(sort: &[Order], values: &[ValueOf], key: &sound::Key, level: usize) -> Vec<Order> {
    let given: Vec<Order> = sort
        .iter()
        .filter(|order| match order.by {
            By::Key(place) => place == level,
            By::Value(_) => true,
        })
        .copied()
        .collect();
    if !given.is_empty() || !ordered_by_value(key) {
        return given;
    }
    (0..values.len())
        .find(|place| !sound::follows_order(values, *place))
        .map(|place| Order {
            by: By::Value(place),
            descending: true,
        })
        .into_iter()
        .collect()
}

/// R29: whether a filter reads related records of which the caller sees only some.
fn limited(parts: &Parts, filter: Option<&Tree>, values: &[ValueOf]) -> bool {
    let own = values.iter().filter_map(|value| match &value.what {
        What::Plain(plain) => plain.filter.as_ref(),
        _ => None,
    });
    let mut leaves = Vec::new();
    filter.into_iter().chain(own).for_each(|tree| tree.leaves(&mut leaves));
    leaves.iter().any(|leaf| parts.limited(leaf.part))
}

/// A column of the answer.
pub(crate) fn column(shown: &Shown, bucket: Option<Value>) -> Value {
    let mut out = Map::new();
    out.insert("key".into(), json!(shown.key));
    out.insert("label".into(), json!(shown.label));
    out.insert("type".into(), json!(shown.kind.as_str()));
    if let Some(format) = &shown.format {
        out.insert("format".into(), format.clone());
    }
    if let Some(bucket) = bucket {
        out.insert("bucket".into(), bucket);
    }
    if let Some(target) = &shown.target {
        out.insert("collection".into(), json!(target));
    }
    Value::Object(out)
}

/// A value's column, which says whether its cells add up (kn-dev spec p11/04 R27).
pub(crate) fn measured(value: &ValueOf) -> Value {
    let mut out = column(&value.shown, None);
    if value.additive {
        out["additive"] = json!(true);
    }
    out
}

/// A cut as the answer names it; `None` for a unit not picked yet.
pub(crate) fn bucket(cut: Option<&Cut>) -> Option<Value> {
    match cut? {
        Cut::Time(unit) => unit.map(|unit| json!(unit.name())),
        Cut::Edges(edges) => Some(json!({"edges": edges})),
    }
}

/// A dataset's keys and values with their types (R19); `None` for one the caller cannot see.
fn shape(dataset: &sound::Dataset, all: &[Option<sound::Dataset>]) -> Option<Value> {
    let keys =
        |keys: &[sound::Key]| -> Vec<Value> { keys.iter().map(|k| column(&k.shown, bucket(k.cut.as_ref()))).collect() };
    let values = |values: &[ValueOf]| -> Vec<Value> { values.iter().map(measured).collect() };
    let (kind, rows, columns, values) = match &dataset.body {
        sound::Body::Groups(groups) => {
            let groups = groups.as_ref().ok()?;
            (
                "groups",
                keys(groups.row_keys()),
                keys(groups.column_keys()),
                values(&groups.values),
            )
        }
        sound::Body::Records(records) => {
            let records = records.as_ref().ok()?;
            let fields = records.fields.iter().map(|(shown, _, _)| column(shown, None)).collect();
            ("records", Vec::new(), Vec::new(), fields)
        }
        sound::Body::Blend(blend) => {
            let first = blend.closed.iter().position(|closed| !closed)?;
            let member = seen(all, blend.of[first])?;
            ("blend", keys(member.row_keys()), Vec::new(), values(&blend.values))
        }
    };
    Some(json!({
        "key": dataset.key,
        "kind": kind,
        "rowKeys": rows,
        "columnKeys": columns,
        "values": values,
    }))
}

#[cfg(test)]
mod tests;
