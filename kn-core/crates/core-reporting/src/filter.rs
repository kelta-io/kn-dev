//! A report's conditions as the list grammar reads them (kn-dev spec p11/01 R9–R11): the same
//! operators, values and coercions as `filter[…]`, one condition at a time, with parameters and
//! relative values bound first.

use std::sync::Arc;

use core_model::Collection;
use core_query::aggregate::buckets::{self, Point};
use core_query::grammar::{self, MoneyPart, QueryField, base_name, hierarchical};
use core_query::metrics::range::{self, Window};
use core_query::report::Filter;
use core_query::{Condition, Operator};
use core_views::relative::{self, FieldKind, Token};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Span, Timestamp, ToSpan as _};
use serde_json::Value;

use crate::access::{self, Asking, Clock, Facts, Found, Kind, Needs};
use crate::model::{Compare, DateRange, Operand, Parameter, ParameterType};
use crate::params::Values;

/// A dataset's filter, every name resolved.
#[derive(Clone, Debug)]
pub(crate) enum Tree {
    /// Every part.
    All(Vec<Tree>),
    /// One part.
    Any(Vec<Tree>),
    /// One condition.
    Leaf(Box<Leaf>),
}

/// One condition on a field of one part.
#[derive(Clone, Debug)]
pub(crate) struct Leaf {
    /// The part.
    pub part: usize,
    /// The part's collection.
    pub collection: Arc<Collection>,
    /// The field.
    pub field: QueryField,
    /// What it holds.
    pub kind: Kind,
    /// The operator as written; `within` too.
    pub op: String,
    /// The value.
    pub value: Operand,
    /// The currency the dataset pins this field's amounts to.
    pub pinned: Option<String>,
}

/// Why a value does not fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unfit {
    /// The value.
    Value,
    /// The field's amounts have more than one currency.
    Currency,
}

/// What a filter is read with.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bind<'a> {
    pub values: &'a Values,
    pub clock: &'a Clock,
    pub in_max: usize,
    /// Read the comparison's range in place of the condition's own.
    pub compare: Option<Compare>,
}

/// The operator of a period, which the list grammar has no name for.
const WITHIN: &str = "within";

/// Whether `op` is an operator of `field` (R9).
pub(crate) fn admits(found: &Found, op: &str) -> bool {
    let field = &found.field;
    if op == WITHIN {
        return matches!(found.kind, Kind::Date | Kind::Datetime) && !field.config.many;
    }
    let Some(op) = Operator::parse(op) else {
        return false;
    };
    if op.is_hierarchy() {
        return hierarchical(&found.collection, &field.name);
    }
    if field.name == core_model::tree::ORG_NODE_FIELD {
        return matches!(op, Operator::Eq | Operator::Neq | Operator::In);
    }
    if found.kind == Kind::Money || field.money.is_some() {
        let equality = matches!(op, Operator::Eq | Operator::Neq | Operator::In);
        let order = matches!(op, Operator::Gt | Operator::Gte | Operator::Lt | Operator::Lte);
        return op == Operator::IsNull
            || match field.money {
                Some(MoneyPart::Amount) => equality || order,
                Some(MoneyPart::Currency) => equality,
                None => false,
            };
    }
    op.applies_to_field(field.storage, field.config.many, field.codec)
}

/// The operators an editor offers on each of a card's `fields`, in order (kn-dev spec p8/45 R12):
/// what [`admits`] takes, and for an amount what it takes on the field's own `.amount` too. They
/// count once nothing is needed. Like a start, the route adds them: a question's card never has them.
pub fn operators(attributes: &Value, facts: &Facts) -> (Vec<Vec<&'static str>>, Needs) {
    let asking = Asking::new(facts);
    let root = attributes["collection"]
        .as_str()
        .and_then(|name| asking.collection(name));
    let of = |path: &str| -> Vec<Found> {
        let Some(root) = root else { return Vec::new() };
        let Ok(found) = access::resolve(&asking, root, path) else {
            return Vec::new();
        };
        let amount = (found.kind == Kind::Money && found.field.money.is_none())
            .then(|| access::resolve(&asking, root, &format!("{path}.amount")).ok())
            .flatten();
        std::iter::once(found).chain(amount).collect()
    };
    let fields = attributes["fields"].as_array().into_iter().flatten();
    let served = fields
        .map(|field| {
            let found = of(field["path"].as_str().unwrap_or_default());
            // The tree operators stand on a field of the collection itself, never behind a reference.
            let walks = found.iter().all(|found| found.steps.is_empty());
            let fits = |name: &str| found.iter().any(|found| admits(found, name));
            let all = Operator::ALL.iter().filter(|op| walks || !op.is_hierarchy());
            all.map(|op| op.as_str())
                .chain([WITHIN])
                .filter(|name| fits(name))
                .collect()
        })
        .collect();
    (served, asking.needs())
}

/// Whether the values of `parameter` can stand in this condition (R10).
pub(crate) fn takes(leaf: &Leaf, parameter: &Parameter) -> bool {
    let list = matches!(leaf.op.as_str(), "in" | "containsAny" | "containsAll");
    if parameter.multiple && !list {
        return false;
    }
    let kind = parameter.kind;
    if leaf.op == "within" {
        return kind == ParameterType::DateRange;
    }
    if leaf.op == "isnull" {
        return kind == ParameterType::Boolean;
    }
    match leaf.kind {
        Kind::Date | Kind::Datetime => kind == ParameterType::Date,
        Kind::Number | Kind::Money => kind == ParameterType::Number,
        Kind::Text | Kind::Picklist => matches!(kind, ParameterType::Text | ParameterType::Choice),
        Kind::Boolean => kind == ParameterType::Boolean,
        Kind::Reference => {
            kind == ParameterType::Reference
                && leaf
                    .collection
                    .field(&leaf.field.name)
                    .and_then(core_metadata::related::link)
                    == parameter.collection.as_deref()
        }
        Kind::Other if leaf.field.name == "id" => {
            kind == ParameterType::Reference && parameter.collection.as_deref() == Some(leaf.collection.name())
        }
        Kind::Other => matches!(kind, ParameterType::Text | ParameterType::Choice),
    }
}

/// A date or an instant of a range.
enum Moment {
    Day(Date),
    At(Timestamp),
}

fn moment(text: &str) -> Option<Moment> {
    if text.len() == 10 {
        return text.parse().ok().map(Moment::Day);
    }
    text.parse().ok().map(Moment::At)
}

fn midnight(day: Date, zone: &TimeZone) -> Timestamp {
    buckets::instant_of(zone, day.to_datetime(jiff::civil::Time::midnight()))
}

/// A hand-set range as the field holds it, and the one before it. A day is a day of the zone: its
/// start, on a field that holds instants.
fn custom(from: &str, to: &str, date: bool, zone: &TimeZone) -> Option<(Window, Window)> {
    let (start, end) = (moment(from)?, moment(to)?);
    if let (Moment::Day(from), Moment::Day(to)) = (&start, &end) {
        // Whole days before whole days, whatever a clock change does to their length.
        let (current, previous) = range::resolve_custom(&from.to_string(), &to.to_string(), true)?;
        if date {
            return Some((current, previous));
        }
        let at = |window: &Window| -> Option<Window> {
            Some(Window {
                from: midnight(window.from.parse().ok()?, zone).to_string(),
                to: midnight(window.to.parse().ok()?, zone).to_string(),
            })
        };
        return Some((at(&current)?, at(&previous)?));
    }
    if date {
        let day = |moment: &Moment, up: bool| match moment {
            Moment::Day(day) => *day,
            Moment::At(at) => {
                let day = zone.to_datetime(*at).date();
                if up && midnight(day, zone) != *at {
                    day.saturating_add(1.day())
                } else {
                    day
                }
            }
        };
        return range::resolve_custom(&day(&start, false).to_string(), &day(&end, true).to_string(), true);
    }
    let at = |moment: Moment| match moment {
        Moment::Day(day) => midnight(day, zone),
        Moment::At(at) => at,
    };
    range::resolve_custom(&at(start).to_string(), &at(end).to_string(), false)
}

/// The window a range stands for: the current one, or the comparison's (R11).
pub(crate) fn window(range: &DateRange, date: bool, clock: &Clock, compare: Option<Compare>) -> Option<Window> {
    let (current, previous) = match range {
        DateRange::Preset(key) => range::resolve_preset(key, clock.now, &clock.zone, clock.week_start, date)?,
        DateRange::Custom { from, to } => custom(from, to, date, &clock.zone)?,
    };
    match compare {
        None => Some(current),
        Some(Compare::Previous) => Some(previous),
        Some(Compare::PreviousYear) => range::previous_year(&current, &clock.zone, date),
    }
}

/// A relative value as the text the grammar reads. `None`: the caller has none, so nothing
/// matches.
pub(crate) fn relative_text(value: &Value, date: bool, clock: &Clock) -> Option<Option<String>> {
    let moved = |duration: &relative::Duration| -> Option<Date> {
        let months = Span::new()
            .try_years(duration.signed(duration.years))
            .ok()?
            .try_months(duration.signed(duration.months))
            .ok()?;
        let days = duration
            .signed(duration.weeks)
            .checked_mul(7)?
            .checked_add(duration.signed(duration.days))?;
        clock
            .zone
            .to_datetime(clock.now)
            .date()
            .checked_add(months)
            .ok()?
            .checked_add(Span::new().try_days(days).ok()?)
            .ok()
    };
    Some(match relative::parse(value).ok()? {
        Token::User => clock.user.clone(),
        Token::OrgNode => clock.org_node.clone(),
        Token::Today(duration) => {
            let day = moved(&duration)?;
            Some(if date {
                day.to_string()
            } else {
                midnight(day, &clock.zone).to_string()
            })
        }
        Token::Now(duration) => {
            let local = moved(&duration)?.to_datetime(clock.zone.to_datetime(clock.now).time());
            let seconds = duration
                .signed(duration.hours)
                .checked_mul(3600)?
                .checked_add(duration.signed(duration.minutes).checked_mul(60)?)?
                .checked_add(duration.signed(duration.seconds))?;
            let at = buckets::instant_of(&clock.zone, local)
                .checked_add(SignedDuration::from_secs(seconds))
                .ok()?;
            Some(Timestamp::from_second(at.as_second()).ok()?.to_string())
        }
    })
}

fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

impl Leaf {
    /// The condition with its value bound; `None` when its parameter has no value, so it is left
    /// out (R10).
    pub(crate) fn bind(&self, bind: Bind<'_>) -> Result<Option<Filter>, Unfit> {
        match &self.value {
            Operand::Param(key) => match bind.values.get(key).cloned().flatten() {
                None => Ok(None),
                Some(Value::Array(items)) => self.literals(&items, bind).map(Some),
                Some(value) => match DateRange::read(&value) {
                    Some(range) => self.within(&range, bind).map(Some),
                    None => self.literals(std::slice::from_ref(&value), bind).map(Some),
                },
            },
            Operand::One(value) => self.literals(std::slice::from_ref(value), bind).map(Some),
            Operand::Many(values) => {
                if !matches!(self.op.as_str(), "in" | "containsAny" | "containsAll")
                    && !(self.field.config.many && matches!(self.op.as_str(), "eq" | "neq"))
                {
                    return Err(Unfit::Value);
                }
                self.literals(values, bind).map(Some)
            }
            Operand::Range(range) => self.within(range, bind).map(Some),
            Operand::Relative(value) => {
                let kind = if self.field.name == relative::ID_FIELD {
                    FieldKind::id_of(self.collection.name())
                } else {
                    let definition = self.collection.field(&self.field.name);
                    FieldKind::of(&self.field.type_name, definition.and_then(|f| f.target()))
                };
                if relative::problem(value, kind, &self.op).is_some() {
                    return Err(Unfit::Value);
                }
                match relative_text(value, self.kind == Kind::Date, bind.clock).ok_or(Unfit::Value)? {
                    Some(text) => self.condition(&[text], bind).map(Some),
                    None => Ok(Some(self.is(Condition::Nothing))),
                }
            }
        }
    }

    fn is(&self, condition: Condition) -> Filter {
        Filter::Is {
            part: self.part,
            condition,
        }
    }

    fn within(&self, range: &DateRange, bind: Bind<'_>) -> Result<Filter, Unfit> {
        if self.op != "within" {
            return Err(Unfit::Value);
        }
        let window = window(range, self.kind == Kind::Date, bind.clock, bind.compare).ok_or(Unfit::Value)?;
        Ok(Filter::All(vec![
            self.is(self.grammar("gte", &window.from, bind)?),
            self.is(self.grammar("lt", &window.to, bind)?),
        ]))
    }

    /// The condition as parameters of the list grammar: the same texts [`Self::bind`] reads.
    /// `Ok(None)` when its parameter has no value; `Err` when a list cannot say it.
    fn texts(&self, bind: Bind<'_>) -> Result<Option<Vec<(String, String)>>, ()> {
        if self.part != 0 {
            return Err(());
        }
        let name = |op: &str| format!("filter[{}][{op}]", self.field.name);
        let within = |range: &DateRange| {
            let window = window(range, self.kind == Kind::Date, bind.clock, None).ok_or(())?;
            Ok(Some(vec![(name("gte"), window.from), (name("lt"), window.to)]))
        };
        let (values, relative) = match &self.value {
            Operand::Param(key) => match bind.values.get(key).cloned().flatten() {
                None => return Ok(None),
                Some(Value::Array(items)) => (items, None),
                Some(value) => match DateRange::read(&value) {
                    Some(range) => return within(&range),
                    None => (vec![value], None),
                },
            },
            Operand::One(value) => (vec![value.clone()], None),
            Operand::Many(values) => (values.clone(), None),
            Operand::Range(range) => return within(range),
            Operand::Relative(value) => {
                let text = relative_text(value, self.kind == Kind::Date, bind.clock).flatten();
                (Vec::new(), Some(text.ok_or(())?))
            }
        };
        let texts = match relative {
            Some(text) => vec![text],
            None => self.literal_texts(&values, bind).map_err(|_| ())?,
        };
        let text = if self.field.config.many && self.op != "isnull" && self.op != "contains" {
            Value::from(texts).to_string()
        } else if self.op == "in" {
            if texts.iter().any(|text| text.contains(',')) {
                return Err(());
            }
            texts.join(",")
        } else {
            let [text] = texts.as_slice() else { return Err(()) };
            text.clone()
        };
        let mut out = Vec::new();
        if let (Some(MoneyPart::Amount), Some(code)) = (self.field.money, &self.pinned) {
            let base = base_name(&self.collection, &self.field.name);
            out.push((format!("filter[{base}.currency][eq]"), code.clone()));
        }
        out.push((name(&self.op), text));
        Ok(Some(out))
    }

    /// The condition on literal values.
    fn literals(&self, values: &[Value], bind: Bind<'_>) -> Result<Filter, Unfit> {
        let texts = self.literal_texts(values, bind)?;
        if self.op == "within" {
            return Err(Unfit::Value);
        }
        self.condition(&texts, bind)
    }

    /// Literal values as the grammar's texts.
    fn literal_texts(&self, values: &[Value], bind: Bind<'_>) -> Result<Vec<String>, Unfit> {
        let mut texts = Vec::with_capacity(values.len());
        for value in values {
            let fits = match (self.op.as_str(), self.kind) {
                ("isnull", _) | (_, Kind::Boolean) => value.is_boolean(),
                (_, Kind::Number | Kind::Money) => crate::model::decimal(value).is_some(),
                (_, Kind::Other) => !value.is_null(),
                _ => value.is_string(),
            };
            if !fits {
                return Err(Unfit::Value);
            }
            let text = text_of(value).ok_or(Unfit::Value)?;
            // A day on a field that holds instants is its start in the run's zone (K4).
            texts.push(match (self.kind, moment(&text)) {
                (Kind::Datetime, Some(Moment::Day(day))) => midnight(day, &bind.clock.zone).to_string(),
                _ => text,
            });
        }
        Ok(texts)
    }

    fn condition(&self, texts: &[String], bind: Bind<'_>) -> Result<Filter, Unfit> {
        if self.field.config.many && self.op != "isnull" && self.op != "contains" {
            let list = Value::from(texts.to_vec()).to_string();
            return Ok(self.is(self.grammar(&self.op, &list, bind)?));
        }
        if self.op != "in" {
            let [text] = texts else { return Err(Unfit::Value) };
            return Ok(self.is(self.grammar(&self.op, text, bind)?));
        }
        // The grammar splits an `in` value at its commas, so each value is read alone.
        if texts.len() > bind.in_max.max(1) {
            return Err(Unfit::Value);
        }
        let mut values = Vec::new();
        for text in texts {
            match self.grammar("eq", text, bind)? {
                Condition::Compare { value, .. } if !values.contains(&value) => values.push(value),
                _ => {}
            }
        }
        Ok(self.is(if values.is_empty() {
            Condition::Nothing
        } else {
            Condition::In {
                field: self.field.clone(),
                values,
            }
        }))
    }

    /// One `filter[field][op]=text`, read by the list grammar.
    fn grammar(&self, op: &str, text: &str, bind: Bind<'_>) -> Result<Condition, Unfit> {
        let name = &self.field.name;
        let mut params = Vec::new();
        if let (Some(MoneyPart::Amount), Some(code)) = (self.field.money, &self.pinned) {
            let base = base_name(&self.collection, name);
            params.push((format!("filter[{base}.currency][eq]"), code.clone()));
        }
        params.push((format!("filter[{name}][{op}]"), text.to_owned()));
        let conditions = grammar::filters(&params, &self.collection, bind.in_max).map_err(|error| {
            if error.code == Some("moneyCurrencyOpen") {
                Unfit::Currency
            } else {
                Unfit::Value
            }
        })?;
        conditions.into_iter().next_back().ok_or(Unfit::Value)
    }
}

impl Tree {
    /// The filter with every value bound; `None` when nothing of it is left. A part that is left
    /// out takes its list with it, so an "any" of nothing does not close the dataset. `Err` holds
    /// the condition whose value does not fit.
    pub(crate) fn bind(&self, bind: Bind<'_>) -> Result<Option<Filter>, (&Leaf, Unfit)> {
        let (parts, whole): (_, fn(Vec<Filter>) -> Filter) = match self {
            Tree::All(parts) => (parts, Filter::All),
            Tree::Any(parts) => (parts, Filter::Any),
            Tree::Leaf(leaf) => return leaf.bind(bind).map_err(|unfit| (&**leaf, unfit)),
        };
        let mut out = Vec::new();
        for part in parts {
            out.extend(part.bind(bind)?);
        }
        Ok((!out.is_empty()).then(|| whole(out)))
    }

    /// The filter as parameters of the list grammar; `None` when a list cannot say it: an "or", or
    /// a field of a related record.
    pub(crate) fn texts(&self, bind: Bind<'_>) -> Option<Vec<(String, String)>> {
        match self {
            Tree::Leaf(leaf) => leaf.texts(bind).ok().map(Option::unwrap_or_default),
            Tree::Any(parts) if parts.len() > 1 => None,
            Tree::All(parts) | Tree::Any(parts) => {
                let parts: Option<Vec<_>> = parts.iter().map(|part| part.texts(bind)).collect();
                Some(parts?.into_iter().flatten().collect())
            }
        }
    }

    /// Every condition, in order.
    pub(crate) fn leaves<'t>(&'t self, out: &mut Vec<&'t Leaf>) {
        match self {
            Tree::All(parts) | Tree::Any(parts) => parts.iter().for_each(|part| part.leaves(out)),
            Tree::Leaf(leaf) => out.push(leaf),
        }
    }

    /// The conditions directly in the outer `all`.
    pub(crate) fn top(&self) -> Vec<&Leaf> {
        match self {
            Tree::All(parts) => parts
                .iter()
                .filter_map(|part| match part {
                    Tree::Leaf(leaf) => Some(&**leaf),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// The conditions a bound filter puts on part `part` for every row: those directly in its `all`s.
pub(crate) fn always(filter: &Filter, part: usize, out: &mut Vec<Condition>) {
    match filter {
        Filter::All(parts) => parts.iter().for_each(|f| always(f, part, out)),
        Filter::Is { part: at, condition } if *at == part => out.push(condition.clone()),
        _ => {}
    }
}

/// The smallest and largest value of a column as points.
pub(crate) fn point(text: &str, date: bool) -> Option<Point> {
    if date {
        text.parse().ok().map(Point::Date)
    } else {
        text.parse().ok().map(Point::Instant)
    }
}

#[cfg(test)]
mod tests;
