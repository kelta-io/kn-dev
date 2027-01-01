//! Ask (kn-dev spec p11/03 R20 to R26): what the model is sent for a question about data, and what
//! is made of its answer. It is sent names, never a record, a figure or a count; a value that could
//! name a person is kept here and put back. What it answers is a proposal: nothing of it is served
//! before the checker passed it as the caller. **Security path.**

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use crate::access::{self, Asking, Facts};
use crate::check::Checked;
use crate::problem::{Problem, Severity};
use crate::sources::Card;
use crate::{layout, model, personal, words};

/// The most collections a pick may name (R22).
const PICKED: usize = 8;
/// The most of each list of an answer, and the most characters of an entry (R23, R25).
const ASSUMPTIONS: (usize, usize) = (5, 200);
const QUESTIONS: (usize, usize) = (3, 200);
const ANSWERS: (usize, usize) = (4, 100);
const SUGGESTIONS: (usize, usize) = (3, 200);
const TITLE: usize = 200;

// ---- values kept back -------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
struct Kept {
    /// The field it is compared with, or the parameter it is a default of.
    at: String,
    value: Value,
}

/// A definition as it is sent, and what was kept back of it (R21).
#[derive(Clone, Debug, Default)]
pub struct Sent {
    /// The definition the caller has.
    before: Option<Value>,
    /// The same with nothing that names a record or a person.
    definition: Option<Value>,
    kept: Vec<Kept>,
    /// Whether it names a personal field.
    personal: bool,
}

/// Where a filter compares, in a definition's own words.
fn at_field(collection: &str, path: &str) -> String {
    format!("{collection}/{path}")
}

fn at_parameter(key: &str, member: &str) -> String {
    format!("{member} of {key}")
}

/// Each condition of a filter, with its field's path.
fn conditions(filter: &mut Value, work: &mut dyn FnMut(&str, &mut Value)) {
    for member in ["all", "any"] {
        if let Some(parts) = filter.get_mut(member).and_then(Value::as_array_mut) {
            parts.iter_mut().for_each(|part| conditions(part, work));
        }
    }
    let path = filter.get("field").and_then(Value::as_str).map(str::to_owned);
    if let (Some(path), Some(value)) = (path, filter.get_mut("value")) {
        work(&path, value);
    }
}

/// Each condition of a definition, with its field.
fn every_condition(definition: &mut Value, work: &mut dyn FnMut(&str, &str, &mut Value)) {
    let datasets = definition.get_mut("datasets").and_then(Value::as_array_mut);
    for dataset in datasets.into_iter().flatten() {
        let collection = dataset
            .get("collection")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let mut of = |filter: Option<&mut Value>| {
            if let Some(filter) = filter {
                conditions(filter, &mut |path, value| work(&collection, path, value));
            }
        };
        of(dataset.get_mut("filter"));
        let values = dataset.get_mut("values").and_then(Value::as_array_mut);
        values
            .into_iter()
            .flatten()
            .for_each(|value| of(value.get_mut("filter")));
    }
}

fn parameters(definition: &mut Value) -> impl Iterator<Item = &mut Map<String, Value>> {
    let parameters = definition.get_mut("parameters").and_then(Value::as_array_mut);
    parameters.into_iter().flatten().filter_map(Value::as_object_mut)
}

/// Whether a value says nothing about a record: the reader's choice, today, a preset, yes or no.
fn is_open(value: &Value) -> bool {
    match value {
        Value::Bool(_) => true,
        Value::Object(map) => {
            map.contains_key("param") || map.contains_key("preset") || map.keys().any(|k| k.starts_with('$'))
        }
        _ => false,
    }
}

impl Sent {
    /// What is sent of `definition`, which passed the check of the caller of `facts`.
    pub fn of(definition: &Value, facts: &Facts, leave_out_personal: bool) -> Sent {
        let asking = Asking::new(facts);
        let mut out = Sent {
            before: Some(definition.clone()),
            ..Sent::default()
        };
        // What a field's values say: a record, or something about a person. One that cannot be
        // resolved is taken for both.
        let told = |collection: &str, path: &str| -> (bool, bool) {
            let Some(root) = asking.collection(collection) else {
                return (true, true);
            };
            match access::resolve(&asking, root, path) {
                Ok(found) => {
                    let record = found.target.is_some()
                        || found.field.name == "id"
                        || found.field.name == core_model::tree::ORG_NODE_FIELD;
                    (record, personal::found(&asking, root, &found))
                }
                Err(_) => (true, true),
            }
        };
        let mut sent = definition.clone();
        let mut kept = Vec::new();
        let mut keep = |at: String, value: &mut Value| {
            kept.push(Kept {
                at,
                value: value.take(),
            });
            *value = json!({"kept": kept.len()});
        };
        let mut chosen: BTreeSet<String> = BTreeSet::new();
        every_condition(&mut sent, &mut |collection, path, value| {
            let (record, personal) = told(collection, path);
            if !record && !(personal && leave_out_personal) {
                return;
            }
            if let Some(key) = value.get("param").and_then(Value::as_str) {
                chosen.insert(key.to_owned());
            } else if !is_open(value) {
                keep(at_field(collection, path), value);
            }
        });
        for parameter in parameters(&mut sent) {
            let key = parameter
                .get("key")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if parameter.get("type").and_then(Value::as_str) != Some("reference") && !chosen.contains(&key) {
                continue;
            }
            for member in ["default", "options"] {
                if let Some(value) = parameter.get_mut(member).filter(|value| !is_open(value)) {
                    keep(at_parameter(&key, member), value);
                }
            }
        }
        // What a summary is told is not the drafting model's to change, nor how a report is printed.
        if let Some(sent) = sent.as_object_mut() {
            sent.remove("summary");
            sent.remove("paper");
        }
        if leave_out_personal {
            out.personal = names(definition)
                .into_iter()
                .any(|(collection, path)| told(&collection, &path).1);
        }
        (out.definition, out.kept) = (Some(sent), kept);
        out
    }

    /// Whether something personal was left out of it.
    pub fn personal_left_out(&self) -> bool {
        self.personal
    }

    /// Puts the values back. A value goes back only where it was: on the same field, or in the same
    /// parameter.
    fn restore(&self, definition: &mut Value) -> Result<(), String> {
        let mut wrong = Vec::new();
        let mut back = |at: &str, value: &mut Value| {
            let Some(n) = placeholder(value) else { return };
            match n
                .checked_sub(1)
                .and_then(|n| self.kept.get(n))
                .filter(|kept| kept.at == at)
            {
                Some(kept) => *value = kept.value.clone(),
                None => wrong.push(at.to_owned()),
            }
        };
        every_condition(definition, &mut |collection, path, value| {
            back(&at_field(collection, path), value)
        });
        for parameter in parameters(definition) {
            let key = parameter
                .get("key")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            for member in ["default", "options"] {
                if let Some(value) = parameter.get_mut(member) {
                    back(&at_parameter(&key, member), value);
                }
            }
        }
        if wrong.is_empty() && !has_placeholder(definition) {
            return Ok(());
        }
        Err(
            "A value {\"kept\": n} may only stay on the field it was sent on. Do not move it, make one up or \
             change its number."
                .to_owned(),
        )
    }
}

fn placeholder(value: &Value) -> Option<usize> {
    let map = value.as_object().filter(|map| map.len() == 1)?;
    usize::try_from(map.get("kept")?.as_u64()?).ok()
}

fn has_placeholder(value: &Value) -> bool {
    placeholder(value).is_some()
        || match value {
            Value::Object(map) => map.values().any(has_placeholder),
            Value::Array(items) => items.iter().any(has_placeholder),
            _ => false,
        }
}

/// The fields a definition names, each with the collection its path starts at.
pub fn names(definition: &Value) -> Vec<(String, String)> {
    fn walk(value: &Value, collection: &str, out: &mut Vec<(String, String)>) {
        match value {
            Value::Object(map) => {
                for (name, member) in map {
                    match member.as_str() {
                        Some(path) if name == "field" => out.push((collection.to_owned(), path.to_owned())),
                        _ => walk(member, collection, out),
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|item| walk(item, collection, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for dataset in definition["datasets"].as_array().into_iter().flatten() {
        if let Some(collection) = dataset["collection"].as_str() {
            walk(dataset, collection, &mut out);
        }
    }
    out
}

/// The collections a definition reads.
pub fn collections(definition: &Value) -> Vec<String> {
    let datasets = definition["datasets"].as_array().into_iter().flatten();
    let mut out: Vec<String> = Vec::new();
    for name in datasets.filter_map(|dataset| dataset["collection"].as_str()) {
        if !out.iter().any(|own| own == name) {
            out.push(name.to_owned());
        }
    }
    out
}

// ---- the source cards -------------------------------------------------------------------------

fn size(cards: &[Value]) -> usize {
    cards.iter().map(|card| card.to_string().len() + 1).sum()
}

/// `card` without what only explains it.
fn trimmed(card: &Value, options: bool) -> Value {
    let mut card = card.clone();
    for member in ["fields", "metrics"] {
        for entry in card[member]
            .as_array_mut()
            .into_iter()
            .flatten()
            .filter_map(Value::as_object_mut)
        {
            entry.remove("help");
            entry.remove("description");
            entry.remove("synonyms");
            if options && entry.remove("options").is_some() {
                entry.insert("moreOptions".into(), json!(true));
            }
        }
    }
    card
}

/// The cards of every collection the caller may start a report from (R22).
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    cards: Vec<Value>,
    /// Whether something personal is not on them.
    pub personal_left_out: bool,
}

impl Catalog {
    /// The catalog of `cards`, their options labelled.
    pub fn new(cards: Vec<Card>) -> Catalog {
        Catalog {
            personal_left_out: cards.iter().any(|card| card.personal_left_out),
            cards: cards.into_iter().map(|card| card.attributes).collect(),
        }
    }

    /// Every card, when they fit in `max` bytes: then one call is enough.
    pub fn whole(&self, max: usize) -> Option<Vec<Value>> {
        (size(&self.cards) <= max).then(|| self.cards.clone())
    }

    /// What a pick chooses from: names, labels and descriptions, in at most `max` bytes.
    pub fn index(&self, max: usize) -> Vec<Value> {
        let entry = |card: &Value, described: bool| {
            let metrics = card["metrics"].as_array().into_iter().flatten().map(|metric| {
                let mut out = json!({"name": metric["name"], "label": metric["label"]});
                if described && let Some(text) = metric.get("description") {
                    out["description"] = text.clone();
                }
                out
            });
            let mut out = json!({"collection": card["collection"], "label": card["label"]});
            let metrics: Vec<Value> = metrics.collect();
            if !metrics.is_empty() {
                out["metrics"] = json!(metrics);
            }
            if described && let Some(text) = card.get("description") {
                out["description"] = text.clone();
            }
            out
        };
        let of = |described: bool| self.cards.iter().map(|card| entry(card, described)).collect::<Vec<_>>();
        let mut out = of(true);
        if size(&out) > max {
            out = of(false);
        }
        while size(&out) > max && out.pop().is_some() {}
        out
    }

    /// The cards of `picked`, then those their references reach, in at most `max` bytes. What
    /// explains goes first, then the options, then the cards that were only reached.
    pub fn picked(&self, picked: &[String], max: usize) -> Vec<Value> {
        let card = |name: &str| self.cards.iter().find(|card| card["collection"] == name);
        let mut own: Vec<&Value> = Vec::new();
        for name in picked {
            if let Some(card) = card(name).filter(|card| !own.contains(card)) {
                own.push(card);
            }
        }
        let chosen = own.len();
        for i in 0..chosen {
            let targets = own[i]["fields"].as_array().into_iter().flatten();
            for target in targets.filter_map(|field| field["target"].as_str()).collect::<Vec<_>>() {
                if let Some(card) = card(target).filter(|card| !own.contains(card)) {
                    own.push(card);
                }
            }
        }
        let mut out: Vec<Value> = own.iter().map(|card| (*card).clone()).collect();
        for options in [false, true] {
            if size(&out) > max {
                out = own.iter().map(|card| trimmed(card, options)).collect();
            }
        }
        while out.len() > 1 && size(&out) > max {
            out.pop();
        }
        out
    }

    /// The collections an answer of the pick names, those of the present definition first.
    pub fn named(&self, answer: &Value, present: &[String]) -> Vec<String> {
        let named = answer["collections"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str);
        let mut out: Vec<String> = Vec::new();
        for name in present.iter().map(String::as_str).chain(named) {
            if self.cards.iter().any(|card| card["collection"] == name) && !out.iter().any(|own| own == name) {
                out.push(name.to_owned());
            }
        }
        out.truncate(PICKED.max(present.len()));
        out
    }
}

// ---- the request ------------------------------------------------------------------------------

/// A question.
#[derive(Clone, Copy, Debug)]
pub struct Question<'a> {
    /// The question.
    pub text: &'a str,
    /// Those before it, oldest first.
    pub earlier: &'a [String],
    /// The caller's locale.
    pub locale: &'a str,
    /// The workspace's own words, `reports.ai.instructions`.
    pub instructions: &'a str,
    /// The collection one of whose records it is about (kn-dev spec p11/07 R8).
    pub about: Option<&'a str>,
}

impl Question<'_> {
    /// The question as it is sent. What it is about is asked for in the question's own words, so the
    /// packaged prompts stay as they were scored: they add a parameter when one is asked for.
    fn words(&self) -> String {
        match self.about {
            None => self.text.to_owned(),
            Some(about) => format!(
                "{}\n\n(Asked on the page of one record of the collection \"{about}\". Make the first parameter a \
                 required \"reference\" to \"{about}\", and keep every dataset to that record with a condition \
                 that uses this parameter.)",
                self.text
            ),
        }
    }
}

/// Whether every record `filter` lets through is the one chosen for the parameter `key`: one of
/// several ways in, or "is not", is not enough.
fn keeps_to(filter: &Value, key: &str) -> bool {
    (filter["op"] == "eq" && filter["value"]["param"] == key)
        || filter["all"]
            .as_array()
            .is_some_and(|parts| parts.iter().any(|part| keeps_to(part, key)))
}

/// What a repair is asked with, when `definition` does not begin with a choice of one record of
/// `about`, or a dataset does not use it: on that record's page it would show everyone's figures.
pub fn off_topic(definition: &Value, about: &str) -> Option<String> {
    let first = &definition["parameters"][0];
    let fits = first["type"] == "reference" && first["collection"] == about && first["required"] == true;
    let chosen = first["key"].as_str().filter(|_| fits);
    // A blend has no records of its own: the datasets it is made of are asked.
    let uses = |dataset: &Value, key: &str| dataset["kind"] == "blend" || keeps_to(&dataset["filter"], key);
    let datasets = definition["datasets"].as_array().map(Vec::as_slice).unwrap_or_default();
    if chosen.is_some_and(|key| datasets.iter().all(|dataset| uses(dataset, key))) {
        return None;
    }
    Some(format!(
        "The report is for the page of one record of \"{about}\". Its first parameter must be {{\"type\": \"reference\", \
         \"collection\": \"{about}\", \"required\": true, …}}, and each dataset needs a condition whose value is \
         {{\"param\": \"<its key>\"}}, on the field that leads to that record (\"id\" in \"{about}\" itself). Answer \
         again with the whole JSON object, corrected."
    ))
}

/// `value` as JSON with its names in order. A build that keeps the order of insertion (the feature
/// `preserve_order` of `serde_json`, which other crates turn on) sends the model the same text as
/// one that does not, so what was scored (R45) is what is sent.
pub(crate) fn ordered(mut value: Value) -> String {
    value.sort_all_objects();
    value.to_string()
}

/// The variables of the packaged prompts. Each is JSON, so no text of a person or a workspace can
/// pass for a part of the prompt.
pub fn variables(question: Question<'_>, sources: &[Value], sent: &Sent, facts: &Facts) -> Value {
    let clock = &facts.clock;
    let now = clock.now.to_zoned(clock.zone.clone());
    let quoted = |value: Value| Value::String(ordered(value));
    let starts = jiff::civil::Weekday::from_monday_one_offset(clock.week_start).unwrap_or(jiff::civil::Weekday::Monday);
    let starts = format!("{starts:?}").to_lowercase();
    json!({
        "question": quoted(json!(question.words())),
        "earlier": quoted(json!(question.earlier)),
        "today": quoted(json!({
            "date": now.date().to_string(),
            "weekday": format!("{:?}", now.weekday()).to_lowercase(),
            "timeZone": clock.time_zone,
            "weekStartsOn": starts,
        })),
        "language": quoted(json!(question.locale.replace('_', "-"))),
        "instructions": quoted(json!(question.instructions)),
        "sources": quoted(json!(sources)),
        "definition": quoted(json!(sent.definition)),
    })
}

// ---- the answer -------------------------------------------------------------------------------

/// What the model proposes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    /// The report's title.
    pub title: Option<String>,
    /// The definition, not yet checked.
    pub definition: Option<Value>,
    /// What it guessed.
    pub assumptions: Vec<String>,
    /// `{question, answers}`.
    pub questions: Vec<Value>,
    /// Next questions.
    pub suggestions: Vec<String>,
}

/// `text` on one line, at most `most` characters; `None` when it says nothing.
fn line(text: &str, most: usize) -> Option<String> {
    let clean: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let text = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= most {
        return (!text.is_empty()).then_some(text);
    }
    let mut out: String = text.chars().take(most - 1).collect();
    out.push('…');
    Some(out)
}

fn lines(list: &Value, (most, long): (usize, usize)) -> Vec<String> {
    let texts = list.as_array().into_iter().flatten().filter_map(Value::as_str);
    texts.filter_map(|text| line(text, long)).take(most).collect()
}

/// Reads an answer that matches the prompt's schema: the values put back, the gaps of a layout
/// filled in. `summaries` says that a new report asks for one. `Err` is what a repair is asked with.
pub fn read(answer: &Value, sent: &Sent, summaries: bool) -> Result<Answer, String> {
    let questions = answer["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|asked| {
            let question = line(asked["question"].as_str()?, QUESTIONS.1)?;
            Some(json!({"question": question, "answers": lines(&asked["answers"], ANSWERS)}))
        });
    let mut suggestions = lines(&answer["suggestions"], (usize::MAX, SUGGESTIONS.1));
    // A report is drafted here; nobody is sent anything (R25).
    suggestions.retain(|text| !words::offers(text));
    suggestions.truncate(SUGGESTIONS.0);
    let mut out = Answer {
        title: answer["title"].as_str().and_then(|title| line(title, TITLE)),
        definition: None,
        assumptions: lines(&answer["assumptions"], ASSUMPTIONS),
        questions: questions.take(QUESTIONS.0).collect(),
        suggestions,
    };
    let Some(mut definition) = answer.get("definition").filter(|own| own.is_object()).cloned() else {
        return if out.questions.is_empty() {
            Err("Answer with a definition, or with a question when you cannot make one.".to_owned())
        } else {
            Ok(out)
        };
    };
    sent.restore(&mut definition)?;
    if let Some(map) = definition.as_object_mut() {
        map.insert("schemaVersion".into(), json!(1));
        map.remove("summary");
        let summary = match &sent.before {
            Some(before) => before.get("summary").cloned(),
            None => summaries.then(|| json!({"enabled": true})),
        };
        if let Some(summary) = summary {
            map.insert("summary".into(), summary);
        }
        map.remove("paper");
        if let Some(paper) = sent.before.as_ref().and_then(|before| before.get("paper")) {
            map.insert("paper".into(), paper.clone());
        }
        if let Some(own) = map.get_mut("layout") {
            layout::completed(own);
        }
    }
    out.definition = Some(definition);
    Ok(out)
}

/// What a repair is asked with, when the checker found something to repair (R24): its errors, and
/// what the caller cannot use, since the figure it was for would be missing.
pub fn complaint(problems: &[Problem]) -> Option<String> {
    let wrong = problems
        .iter()
        .filter(|problem| problem.severity == Severity::Error || problem.code.ends_with("_UNAVAILABLE"));
    let lines: Vec<String> = wrong
        .take(20)
        .map(|problem| {
            let what = problem.hint.as_ref().unwrap_or(&problem.detail);
            format!("- {} {}: {}", problem.pointer, problem.code, json!(what))
        })
        .collect();
    (!lines.is_empty()).then(|| {
        format!(
            "The definition cannot be used. What is wrong, by its place in `definition`:\n{}\nAnswer again with the \
             whole JSON object, corrected. Use only the fields and metrics of the sources.",
            lines.join("\n")
        )
    })
}

/// What decides how a dataset is drawn.
fn shape(dataset: &Value) -> Vec<&Value> {
    let members = [
        "kind",
        "collection",
        "rows",
        "columns",
        "values",
        "compare",
        "fields",
        "of",
        "on",
    ];
    members.iter().map(|member| &dataset[*member]).collect()
}

/// The checked `definition` with the layout of a changed report (R26): a block whose dataset is
/// drawn as before keeps its place, a new dataset gets the plain blocks. One the model gave stays.
pub fn laid_out(definition: Value, checked: &Checked, sent: &Sent) -> Value {
    let (Some(before), Some(sound)) = (&sent.before, &checked.sound) else {
        return definition;
    };
    let Some(old) = before.get("layout").filter(|_| definition.get("layout").is_none()) else {
        return definition;
    };
    fn by_key(definition: &Value) -> BTreeMap<&str, &Value> {
        let datasets = definition["datasets"].as_array().into_iter().flatten();
        datasets
            .filter_map(|dataset| Some((dataset["key"].as_str()?, dataset)))
            .collect()
    }
    let (were, are) = (by_key(before), by_key(&definition));
    let mut remade = BTreeSet::new();
    let mut added = BTreeSet::new();
    for (key, dataset) in &are {
        match were.get(key) {
            None => added.insert((*key).to_owned()),
            Some(was) if shape(was) != shape(dataset) => remade.insert((*key).to_owned()),
            Some(_) => false,
        };
    }
    let (read, _) = model::read(&definition);
    let new = layout::changed(old, &read, &sound.datasets, &remade, &added);
    let mut out = definition;
    out["layout"] = new;
    // A layout that no longer fits is worse than none: then every dataset is drawn the plain way.
    let (read, problems) = model::read(&out);
    if (!problems.is_empty() || !layout::check(&read).is_empty())
        && let Some(map) = out.as_object_mut()
    {
        map.remove("layout");
    }
    out
}

#[cfg(test)]
mod quality;
#[cfg(test)]
mod tests;
