//! Source cards (kn-dev spec p11/03 R3): what a report over one collection may name, for the caller.
//! A card is made with the checker's own rules on names and kinds, so it never offers what the
//! checker refuses. A field the caller cannot use is not on it, and nothing says so.
//! **Security path.**

use std::collections::BTreeMap;

use core_query::metrics::{Label, Metric};
use core_query::report::Scoped;
use serde_json::{Map, Value, json};

use crate::access::{self, Asking, Facts, Found, Kind, Needs};
use crate::filter;
use crate::personal;
use crate::run::Labels;

/// The most options one field lists.
const OPTIONS: usize = 50;
/// The most characters of a help text or a description.
const HELP: usize = 200;
/// The most fields on one card; the longest paths are left out first.
const FIELDS: usize = 500;

/// What a card is asked for.
#[derive(Clone, Copy, Debug)]
pub struct Wanted<'a> {
    /// The collection.
    pub collection: &'a str,
    /// The names of the metrics that measure it.
    pub metrics: &'a [String],
    /// How many references a path may follow; never more than the limit of a report's paths.
    pub depth: usize,
    /// The card is for a question: it follows a reference further when its target has no card of its
    /// own, such as a person, and says the fields every record has by their stored names.
    pub through: bool,
    /// Leave out what is personal (R16).
    pub leave_out_personal: bool,
}

/// A card.
#[derive(Clone, Debug)]
pub struct Card {
    /// The attributes of `report-source.v1`.
    pub attributes: Value,
    /// The picklists whose options need the labels a record page prints, each with the place of
    /// its field.
    pub options: Vec<(usize, Labels)>,
    /// Whether something personal was left out.
    pub personal_left_out: bool,
    /// Whether the longest paths were left out.
    pub cut: bool,
}

impl Card {
    /// Gives each option its label: one list per entry of `options`.
    pub fn label(&mut self, labels: Vec<Vec<String>>) {
        for ((place, asked), labels) in std::mem::take(&mut self.options).into_iter().zip(labels) {
            let options: Vec<Value> = asked
                .values
                .iter()
                .zip(labels)
                .map(|(value, label)| json!({"value": value, "label": label}))
                .collect();
            self.attributes["fields"][place]["options"] = json!(options);
        }
    }

    /// The collections its references name.
    pub fn targets(&self) -> Vec<&str> {
        let fields = self.attributes["fields"].as_array();
        fields
            .into_iter()
            .flatten()
            .filter_map(|field| field.get("target")?.as_str())
            .collect()
    }
}

/// `text` on one line, at most [`HELP`] characters; `None` when it says nothing.
pub(crate) fn short(text: Option<&String>) -> Option<String> {
    let text = text?.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= HELP {
        return (!text.is_empty()).then_some(text);
    }
    let mut out: String = text.chars().take(HELP - 1).collect();
    out.push('…');
    Some(out)
}

/// Where a report may name `found` (R3).
fn uses(found: &Found) -> Vec<&'static str> {
    let groupable = found.groupable();
    let single = !found.field.config.many && found.field.codec.is_none();
    let measured = groupable || (single && matches!(found.kind, Kind::Number | Kind::Money));
    let filtered = ["eq", "in", "isnull", "contains", "containsAny", "gte"]
        .iter()
        .any(|op| filter::admits(found, op));
    [
        (groupable, "key"),
        (measured, "value"),
        (filtered, "filter"),
        (groupable || found.kind == Kind::Money, "column"),
    ]
    .into_iter()
    .filter_map(|(holds, name)| holds.then_some(name))
    .collect()
}

/// The card of `wanted.collection`; `None` for one the caller cannot start a report from. As with
/// [`crate::check`], the answer counts once the needs are empty.
pub fn card(facts: &Facts, wanted: Wanted<'_>) -> (Option<Card>, Needs) {
    let asking = Asking::new(facts);
    let card = asking
        .collection(wanted.collection)
        .filter(|at| access::may_start(&at.collection))
        .map(|root| made(&asking, root, wanted));
    (card, asking.needs())
}

fn made(asking: &Asking<'_>, root: &Scoped, wanted: Wanted<'_>) -> Card {
    let mut card = Card {
        attributes: Value::Null,
        options: Vec::new(),
        personal_left_out: false,
        cut: false,
    };
    let most = asking.facts.limits.max_path_depth;
    let depth = wanted.depth.min(most);
    let deepest = if wanted.through { most } else { depth };
    let mut fields: Vec<Value> = Vec::new();
    let mut dates: Vec<(bool, String)> = Vec::new();
    // Paths by length, so a cut takes the longest. A path does not enter a collection twice: the
    // reference that leads back is on the card, and nothing more is learned by following it.
    let mut level = vec![(String::new(), root, vec![root.collection.name().to_owned()])];
    for step in 0..=deepest {
        let mut next = Vec::new();
        for (prefix, at, been) in level {
            for field in &at.collection.fields {
                let bookkeeping = field.audit && step > 0;
                if bookkeeping || field.companion_of.is_some() || personal::secret(&at.collection, field.name()) {
                    continue;
                }
                let path = format!("{prefix}{}", field.name());
                let Ok(found) = access::resolve(asking, root, &path) else {
                    continue;
                };
                let uses = uses(&found);
                if uses.is_empty() {
                    continue;
                }
                if wanted.leave_out_personal && personal::found(asking, root, &found) {
                    card.personal_left_out = true;
                    continue;
                }
                if fields.len() == FIELDS {
                    card.cut = true;
                    break;
                }
                if step == 0 && filter::admits(&found, "within") {
                    dates.push((field.audit, path.clone()));
                }
                let mut out = Map::new();
                out.insert("path".into(), json!(path));
                let label = if wanted.through { &found.stored } else { &found.label };
                out.insert("label".into(), json!(label));
                out.insert("type".into(), json!(found.kind.as_str()));
                out.insert("use".into(), json!(uses));
                if let Some(help) = short(field.spec.description.as_ref()) {
                    out.insert("help".into(), json!(help));
                }
                if let Some(code) = found.fixed_currency().filter(|_| found.kind == Kind::Money) {
                    out.insert("currency".into(), json!(code));
                }
                if let Some(target) = &found.target {
                    out.insert("target".into(), json!(target));
                    if step < deepest
                        && !been.contains(target)
                        && let Some(to) = asking.collection(target)
                        && (step < depth || !access::may_start(&to.collection))
                    {
                        let mut been = been.clone();
                        been.push(target.clone());
                        next.push((format!("{path}."), to, been));
                    }
                }
                if found.kind == Kind::Picklist {
                    let mut values = found.options();
                    if values.len() > OPTIONS {
                        values.truncate(OPTIONS);
                        out.insert("moreOptions".into(), json!(true));
                    }
                    if !values.is_empty() {
                        card.options.push((
                            fields.len(),
                            Labels {
                                collection: found.collection.name().to_owned(),
                                field: found.field.name.clone(),
                                values: values.into_iter().map(Value::String).collect(),
                            },
                        ));
                    }
                }
                fields.push(Value::Object(out));
            }
        }
        level = next;
    }

    let metrics: Vec<&Metric> = wanted
        .metrics
        .iter()
        .filter_map(|name| access::metric(asking, name))
        .filter(|metric| metric.collection == root.collection.name())
        .map(|metric| &**metric)
        .collect();
    let spec = &root.collection.spec;
    let mut out = Map::new();
    out.insert("collection".into(), json!(root.collection.name()));
    out.insert("label".into(), json!(spec.display_name));
    if let Some(text) = short(spec.description.as_ref()) {
        out.insert("description".into(), json!(text));
    }
    out.insert("dateFields".into(), json!(ordered(dates, &metrics)));
    out.insert("fields".into(), Value::Array(fields));
    let mut served = Vec::new();
    for metric in metrics {
        served.push(described(asking, root, metric, wanted, &mut card));
    }
    out.insert("metrics".into(), Value::Array(served));
    card.attributes = Value::Object(out);
    card
}

/// The date a period of `root` is put on when nothing else says: its own first one, else when a
/// record was made (kn-dev spec p11/04 R19).
pub(crate) fn default_date(asking: &Asking<'_>, root: &Scoped) -> Option<String> {
    let fields = root.collection.fields.iter();
    let mut dates: Vec<(bool, String)> = fields
        .filter(|field| field.companion_of.is_none() && field.name() != core_model::tree::ERASED_AT_FIELD)
        .filter_map(|field| {
            let found = access::resolve(asking, root, field.name()).ok()?;
            filter::admits(&found, "within").then(|| (field.audit, field.name().to_owned()))
        })
        .collect();
    dates.sort_by_key(|(audit, _)| *audit);
    dates.into_iter().next().map(|(_, path)| path)
}

/// The paths a period may be on, the default one first: the date most metrics of the collection
/// are measured over, then its own dates in their order, then when a record was made or changed.
fn ordered(dates: Vec<(bool, String)>, metrics: &[&Metric]) -> Vec<String> {
    let mut named: BTreeMap<&str, usize> = BTreeMap::new();
    for metric in metrics {
        if let Some(time) = &metric.time_field {
            *named.entry(time).or_default() += 1;
        }
    }
    let mut dates = dates;
    dates.sort_by_key(|(audit, path)| {
        (
            std::cmp::Reverse(named.get(path.as_str()).copied().unwrap_or(0)),
            *audit,
        )
    });
    dates.into_iter().map(|(_, path)| path).collect()
}

fn described(asking: &Asking<'_>, root: &Scoped, metric: &Metric, wanted: Wanted<'_>, card: &mut Card) -> Value {
    let mut dimensions = Vec::new();
    for dimension in &metric.dimensions {
        let Ok(found) = access::resolve(asking, root, &dimension.field) else {
            continue;
        };
        if wanted.leave_out_personal && personal::found(asking, root, &found) {
            card.personal_left_out = true;
            continue;
        }
        let label = match &dimension.label {
            Some(Label::Text(text)) => text.clone(),
            Some(Label::Message(key)) => asking.text(key),
            None if wanted.through => found.stored,
            None => found.label,
        };
        dimensions.push(json!({"field": dimension.field, "label": label}));
    }
    let mut out = Map::new();
    out.insert("name".into(), json!(metric.name));
    out.insert("label".into(), json!(metric.display_name));
    if let Some(text) = short(metric.description.as_ref()) {
        out.insert("description".into(), json!(text));
    }
    if !metric.synonyms.is_empty() {
        out.insert("synonyms".into(), json!(metric.synonyms));
    }
    if let Some(time) = &metric.time_field {
        out.insert("timeField".into(), json!(time));
    }
    out.insert("dimensions".into(), json!(dimensions));
    Value::Object(out)
}

#[cfg(test)]
mod tests;
