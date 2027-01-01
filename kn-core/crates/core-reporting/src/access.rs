//! What a definition may name, for one caller (kn-dev spec p11/01 R4, R5, R21, R28, R32).
//!
//! **Security path.** [`resolve`] is the one place a name of a definition becomes a field of a
//! collection. A field the caller cannot read, a collection they cannot read and a name that does
//! not exist are one answer, [`Fault::Unavailable`], and it is decided before anything that would
//! say more about the field (that it is computed, protected or a list).
//!
//! Every collection comes from [`Facts`], where core put it with the caller's own
//! [`core_query::ReadScope`]; a name that is not there yet is asked for ([`Needs`]) and the check runs again.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_catalogs::StorageType;
use core_metadata::related;
use core_model::spec::{AUDIT_FIELDS, FieldSpec};
use core_model::{Collection, Field, MoneyCurrency, Origin, tree};
use core_query::Operator;
use core_query::grammar::{MoneyPart, QueryField, base_name, denies_key, option_order, query_field};
use core_query::metrics::Metric;
use core_query::report::{Column, Join, Scoped};
use jiff::Timestamp;
use jiff::tz::TimeZone;

/// The settings a report reads (R42).
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// `reports.max-groups`.
    pub max_groups: u64,
    /// `reports.max-records`.
    pub max_records: u64,
    /// `reports.max-path-depth`.
    pub max_path_depth: usize,
    /// `reports.max-definition-bytes`.
    pub max_definition_bytes: usize,
    /// `query.aggregate.avg-scale`.
    pub avg_scale: u32,
    /// `query.aggregate.money-rounding`.
    pub money_rounding: core_catalogs::money::RoundingMode,
    /// The most buckets `auto` picks a unit for.
    pub auto_buckets: u64,
    /// `query.filter.in-max`.
    pub in_max: usize,
    /// `query.hierarchy.max-depth`.
    pub max_walk: u64,
}

/// What a run reads of the moment and the caller.
#[derive(Clone, Debug)]
pub struct Clock {
    /// Now.
    pub now: Timestamp,
    /// The run's zone.
    pub zone: TimeZone,
    /// Its name.
    pub time_zone: String,
    /// `calendar.week-start`, 1–7.
    pub week_start: i8,
    /// The caller's wire id (`{"$user": "id"}`).
    pub user: Option<String>,
    /// The caller's node (`{"$user": "orgNode"}`).
    pub org_node: Option<String>,
}

/// The metadata of one check, as the caller may see it.
#[derive(Clone, Debug)]
pub struct Facts {
    /// The collections, each with the caller's scope; `None` for one they cannot read and for one
    /// that does not exist.
    pub collections: BTreeMap<String, Option<Scoped>>,
    /// The metrics; `None` for one that does not exist or is not active.
    pub metrics: BTreeMap<String, Option<Arc<Metric>>>,
    /// The texts of `$message` labels, in the caller's language.
    pub texts: BTreeMap<String, String>,
    /// The limits.
    pub limits: Limits,
    /// The moment and the caller.
    pub clock: Clock,
}

/// What a check asked for that its [`Facts`] do not hold.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Needs {
    /// Collection names.
    pub collections: BTreeSet<String>,
    /// Metric names.
    pub metrics: BTreeSet<String>,
    /// Message keys.
    pub texts: BTreeSet<String>,
}

impl Needs {
    /// Whether nothing is missing.
    pub fn is_empty(&self) -> bool {
        self.collections.is_empty() && self.metrics.is_empty() && self.texts.is_empty()
    }
}

/// The facts, and what they lacked.
pub(crate) struct Asking<'f> {
    pub facts: &'f Facts,
    needs: RefCell<Needs>,
}

impl<'f> Asking<'f> {
    pub(crate) fn new(facts: &'f Facts) -> Self {
        Self {
            facts,
            needs: RefCell::new(Needs::default()),
        }
    }

    pub(crate) fn needs(self) -> Needs {
        self.needs.into_inner()
    }

    /// The collection `name` as the caller reads it.
    pub(crate) fn collection(&self, name: &str) -> Option<&'f Scoped> {
        match self.facts.collections.get(name) {
            Some(found) => found.as_ref(),
            None => {
                self.needs.borrow_mut().collections.insert(name.to_owned());
                None
            }
        }
    }

    pub(crate) fn metric(&self, name: &str) -> Option<&'f Arc<Metric>> {
        match self.facts.metrics.get(name) {
            Some(found) => found.as_ref(),
            None => {
                self.needs.borrow_mut().metrics.insert(name.to_owned());
                None
            }
        }
    }

    pub(crate) fn text(&self, key: &str) -> String {
        match self.facts.texts.get(key) {
            Some(text) => text.clone(),
            None => {
                self.needs.borrow_mut().texts.insert(key.to_owned());
                key.to_owned()
            }
        }
    }
}

/// Why a name is no field a report may use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    /// Hidden, closed or missing: never told apart (R21).
    Unavailable,
    /// A step is not a reference with one fixed target.
    Invalid,
    /// More steps than the limit.
    TooLong,
    /// A step to a child collection the caller reads.
    ToMany(String),
    /// Computed after the read.
    Computed,
    /// Encrypted.
    Protected,
}

/// What a field holds, for a client and for the checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Text.
    Text,
    /// A number.
    Number,
    /// An amount in a currency.
    Money,
    /// Yes or no.
    Boolean,
    /// A date.
    Date,
    /// An instant.
    Datetime,
    /// An option.
    Picklist,
    /// A record.
    Reference,
    /// Anything else.
    Other,
}

impl Kind {
    /// The wire word.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Number => "number",
            Kind::Money => "money",
            Kind::Boolean => "boolean",
            Kind::Date => "date",
            Kind::Datetime => "datetime",
            Kind::Picklist => "picklist",
            Kind::Reference => "reference",
            Kind::Other => "other",
        }
    }
}

/// A field at the end of a path.
#[derive(Clone, Debug)]
pub(crate) struct Found {
    /// The references followed, with the collection each names.
    pub steps: Vec<(QueryField, String)>,
    /// The collection that holds the field.
    pub collection: Arc<Collection>,
    /// The field.
    pub field: QueryField,
    /// The collection the field itself points to, when it is a reference with one fixed target.
    pub target: Option<String>,
    /// What it holds.
    pub kind: Kind,
    /// Its label: the field's own, after the labels of the references.
    pub label: String,
    /// The same with the names of the fields every record has as they are stored: a question's card
    /// has those, as its recorded answers do (kn-dev spec p11/03 R45).
    pub stored: String,
}

impl Found {
    /// The definition of the field, without a money or defined member; `None` for `id`.
    pub(crate) fn definition(&self) -> Option<&Field> {
        self.collection.field(base_name(&self.collection, &self.field.name))
    }

    /// The fixed currency of an amount.
    pub(crate) fn fixed_currency(&self) -> Option<String> {
        match &self.definition()?.spec.money.as_ref()?.currency {
            MoneyCurrency::Fixed { code } => Some(code.clone()),
            _ => None,
        }
    }

    /// The options of a picklist, in order.
    pub(crate) fn options(&self) -> Vec<String> {
        option_order(&self.collection, &self.field.name)
    }

    /// Whether records can be grouped by it (R5): one plain stored value. A reference to records
    /// of several collections is none, since nothing could say which of them the caller may open.
    pub(crate) fn groupable(&self) -> bool {
        let field = &self.field;
        Operator::Eq.applies_to(field.storage)
            && !matches!(field.storage, StorageType::Money | StorageType::Json)
            && field.money != Some(MoneyPart::Amount)
            && !field.config.many
            && field.codec.is_none()
            && (field.storage != StorageType::Reference || self.kind == Kind::Reference)
    }

    /// The path with its last name replaced by `name`.
    pub(crate) fn sibling(&self, name: &str) -> Option<Found> {
        Some(Found {
            field: query_field(&self.collection, name)?,
            ..self.clone()
        })
    }
}

/// What `field` holds.
fn kind_of(collection: &Collection, field: &QueryField, target: Option<&str>) -> Kind {
    match field.money {
        Some(MoneyPart::Amount) => return Kind::Money,
        Some(MoneyPart::Currency) => return Kind::Text,
        None => {}
    }
    // A record's node: a reference no path follows. The caller reads the record, so its node too.
    if field.name == core_model::tree::ORG_NODE_FIELD {
        return Kind::Reference;
    }
    let picklist = collection
        .field(&field.name)
        .is_some_and(|f| f.spec.type_key == "PICKLIST" || f.spec.picklist.is_some());
    match field.storage {
        _ if target.is_some() => Kind::Reference,
        _ if field.codec.is_some() => Kind::Other,
        StorageType::String | StorageType::Text if picklist => Kind::Picklist,
        StorageType::String | StorageType::Text => Kind::Text,
        StorageType::Integer | StorageType::Float | StorageType::Decimal => Kind::Number,
        StorageType::Money => Kind::Money,
        StorageType::Boolean => Kind::Boolean,
        StorageType::Date => Kind::Date,
        StorageType::Datetime => Kind::Datetime,
        _ => Kind::Other,
    }
}

/// Whether the caller may read what `name` addresses.
fn readable(at: &Scoped, name: &str) -> bool {
    !at.scope.hides(&at.collection, base_name(&at.collection, name)) && !denies_key(&at.scope, &at.collection, name)
}

/// What a field is called. The fields every record has carry no name of their own but the one in
/// their path: `createdAt` is said as "Created at".
fn said(spec: &FieldSpec) -> String {
    let own = spec.display_name.is_none()
        && (AUDIT_FIELDS.contains(&spec.name.as_str()) || tree::RESERVED_NAMES.contains(&spec.name.as_str()));
    if !own {
        return spec.label().to_owned();
    }
    let mut out = String::new();
    for (at, letter) in spec.name.char_indices() {
        match (at, letter.is_ascii_uppercase()) {
            (0, _) => out.push(letter.to_ascii_uppercase()),
            (_, true) => out.extend([' ', letter.to_ascii_lowercase()]),
            (_, false) => out.push(letter),
        }
    }
    out
}

/// The field `path` names from `root`.
pub(crate) fn resolve(asking: &Asking<'_>, root: &Scoped, path: &str) -> Result<Found, Fault> {
    let mut at = root;
    let mut rest = path;
    let mut steps: Vec<(QueryField, String)> = Vec::new();
    let mut labels: Vec<String> = Vec::new();
    let mut stored: Vec<String> = Vec::new();
    loop {
        // The end: a field, an amount's member or a declared key.
        if let Some(field) = query_field(&at.collection, rest) {
            if !readable(at, rest) {
                return Err(Fault::Unavailable);
            }
            let definition = at.collection.field(base_name(&at.collection, rest));
            let target = definition
                .filter(|_| field.money.is_none() && field.defined.is_none())
                .and_then(related::link)
                .map(str::to_owned);
            labels.push(definition.map_or_else(|| "ID".to_owned(), |f| said(&f.spec)));
            stored.push(definition.map_or_else(|| "ID".to_owned(), |f| f.spec.label().to_owned()));
            return Ok(Found {
                steps,
                kind: kind_of(&at.collection, &field, target.as_deref()),
                collection: Arc::clone(&at.collection),
                field,
                target,
                label: labels.join(": "),
                stored: stored.join(": "),
            });
        }
        let (head, tail) = match rest.split_once('.') {
            Some((head, tail)) => (head, Some(tail)),
            None => (rest, None),
        };
        let Some(field) = at.collection.field(head) else {
            // A relationship to many records: said only when the caller reads both sides.
            return Err(match at.collection.to_many(head) {
                Some(many) if readable(at, head) && asking.collection(&many.child).is_some() => {
                    Fault::ToMany(many.child.clone())
                }
                _ => Fault::Unavailable,
            });
        };
        if field.spec.server_only || !readable(at, head) {
            return Err(Fault::Unavailable);
        }
        if field.spec.encrypted {
            return Err(Fault::Protected);
        }
        if field.entry.computed {
            return Err(Fault::Computed);
        }
        let (Some(tail), Some(target)) = (tail, related::link(field)) else {
            return Err(Fault::Invalid);
        };
        if steps.len() >= asking.facts.limits.max_path_depth {
            return Err(Fault::TooLong);
        }
        let reference = query_field(&at.collection, head).ok_or(Fault::Unavailable)?;
        steps.push((reference, target.to_owned()));
        labels.push(said(&field.spec));
        stored.push(field.spec.label().to_owned());
        at = asking.collection(target).ok_or(Fault::Unavailable)?;
        rest = tail;
    }
}

/// The metric `name`, when it exists and the caller reads every field it names (p8/09 R7).
pub(crate) fn metric<'f>(asking: &Asking<'f>, name: &str) -> Option<&'f Arc<Metric>> {
    let metric = asking.metric(name).filter(|metric| metric.active)?;
    let at = asking.collection(&metric.collection)?;
    let visible =
        metric.visible(&at.collection, &at.scope) && metric.named_fields().iter().all(|field| readable(at, field));
    visible.then_some(metric)
}

/// Whether a report may start from `collection`: a tenant's own one.
pub(crate) fn may_start(collection: &Collection) -> bool {
    collection.origin == Origin::User
}

/// The joined parts of one dataset, each reference followed once.
#[derive(Clone, Debug, Default)]
pub(crate) struct Parts(pub Vec<Join>);

impl Parts {
    /// The join that follows `reference` of part `from`: its index.
    fn follow(&mut self, asking: &Asking<'_>, from: usize, reference: &QueryField, target: &str) -> usize {
        if let Some(found) = self
            .0
            .iter()
            .position(|join| join.from == from && join.reference.name == reference.name)
        {
            return found;
        }
        self.0.push(Join {
            from,
            reference: reference.clone(),
            target: asking.collection(target).cloned(),
        });
        self.0.len() - 1
    }

    /// The column `found` is read from.
    pub(crate) fn column(&mut self, asking: &Asking<'_>, found: &Found) -> Column {
        let mut part = 0;
        for (reference, target) in &found.steps {
            part = self.follow(asking, part, reference, target) + 1;
        }
        Column {
            part,
            field: found.field.clone(),
        }
    }

    /// The join that follows `found` itself, when it is a reference (R28).
    pub(crate) fn itself(&mut self, asking: &Asking<'_>, found: &Found, part: usize) -> Option<usize> {
        found
            .target
            .as_deref()
            .map(|target| self.follow(asking, part, &found.field, target))
    }

    /// Whether a filter on `part` reads records of which the caller sees only some (R29).
    pub(crate) fn limited(&self, part: usize) -> bool {
        let mut at = part;
        while let Some(join) = at.checked_sub(1).and_then(|j| self.0.get(j)) {
            if join.target.as_ref().is_none_or(|t| !t.scope.is_all()) {
                return true;
            }
            at = join.from;
        }
        false
    }
}
