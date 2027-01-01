//! The report's page as the shared UI core makes it (R3): opened as a page the host was given,
//! whose one run is answered with the result there already is, and its summary with the text there
//! already is. Nothing else is read.

use std::collections::{BTreeMap, BTreeSet};

use kn_ui_core::{Locale, UiCore};
use serde_json::{Map, Value, json};

use crate::Glyphs;

/// The most answers a page is given before its tree is read.
const STEPS: usize = 64;
/// The id a result has inside the page's one session.
const RUN: &str = "run";

/// What a page is made of.
#[derive(Clone, Copy, Debug)]
pub struct Given<'a> {
    /// The blocks' descriptors, compiled.
    pub catalog: &'a Value,
    /// Every message the page and this crate say, by key.
    pub messages: &'a Value,
    /// The page a person gets (`openapi/core/reports.yaml` `page`).
    pub page: &'a Value,
    /// Its finished result, `report-result.v1`.
    pub result: &'a Value,
    /// The chosen values, as the run took them.
    pub parameters: &'a Value,
    /// A finished summary's attributes (`report-summaries`).
    pub summary: Option<&'a Value>,
    /// The words of a chosen value the page would read itself: a reference's record, by its
    /// parameter's key.
    pub chosen: &'a Map<String, Value>,
    /// A BCP 47 tag.
    pub locale: &'a str,
    /// The run's zone.
    pub time_zone: &'a str,
    /// The time of the page, RFC 3339.
    pub now: &'a str,
}

/// An opened page.
pub struct Page {
    pub(crate) node: Value,
    pub(crate) messages: Value,
    pub(crate) locale: Glyphs,
    pub(crate) language: String,
    /// The layout's props by node: a block that did not load has none in the tree.
    written: BTreeMap<String, Value>,
    /// The keys with numbers and amounts, by the page's source.
    figures: BTreeMap<String, BTreeSet<String>>,
}

impl Page {
    /// Opens the page; `None` when the core cannot.
    pub fn open(given: &Given<'_>) -> Option<Self> {
        let context = json!({
            "capabilities": [], "locale": given.locale, "now": given.now, "renderer": "web", "slug": "",
            "timeZone": given.time_zone, "weekStart": 1, "paper": true,
        });
        let manifest = json!({"messages": given.messages, "routes": [], "settings": {}, "principal": {}});
        let locale = Glyphs::new(given.locale);
        let mut core = UiCore::with_locale(given.catalog, manifest, context, Box::new(Glyphs::new(given.locale)));
        let open = json!({"kind": "open", "sizeClass": "regular", "readOnly": true, "target": {"reportPage": {"given": {
            "page": given.page, "id": RUN, "parameters": given.parameters}}}});
        let mut waiting = core.handle(&open, None).effects;
        for _ in 0..STEPS {
            let Some(at) = waiting.iter().position(|effect| effect["kind"] == "http") else {
                break;
            };
            let effect = waiting.remove(at);
            let answer = json!({"kind": "answer", "id": effect["id"], "result": given.answer(&effect)});
            waiting.extend(core.handle(&answer, None).effects);
        }
        let mut node = core.tree("s1")?["root"]["slots"]["children"]
            .as_array()?
            .iter()
            .find(|node| node["key"] == "kn.report-page" && node["status"] == "ready")?
            .clone();
        for item in node["model"]["parameters"]["items"].as_array_mut()? {
            let words = item["key"].as_str().and_then(|key| given.chosen.get(key));
            if let Some(words) = words {
                item["text"] = words.clone();
            }
        }
        Some(Self {
            node,
            messages: given.messages.clone(),
            locale,
            // A person's own locale is stored as `en_US`, and a document's language is a BCP 47 tag.
            language: given.locale.replace('_', "-"),
            written: given.written(),
            figures: given.figures(),
        })
    }

    /// The message `key` with `values` in place; the key itself when there is none.
    pub(crate) fn say(&self, key: &str, values: &[(&str, Value)]) -> String {
        say(&self.messages, &self.locale, key, values)
    }

    /// The text prop `name` of `node` with something in it.
    pub(crate) fn prop<'a>(&'a self, node: &'a Value, name: &str) -> Option<&'a str> {
        let written = || node["id"].as_str().and_then(|id| self.written.get(id)?[name].as_str());
        node["props"][name]
            .as_str()
            .or_else(written)
            .filter(|text| !text.is_empty())
    }

    /// Whether `key` of `source` holds numbers or amounts.
    pub(crate) fn is_figure(&self, source: &str, key: &str) -> bool {
        self.figures.get(source).is_some_and(|keys| keys.contains(key))
    }

    /// The report's name.
    pub fn title(&self) -> &str {
        self.node["model"]["title"].as_str().unwrap_or_default()
    }

    /// The chosen values, each its name and its words.
    pub fn chosen(&self) -> Vec<[&str; 2]> {
        let items = self.node["model"]["parameters"]["items"].as_array();
        items
            .into_iter()
            .flatten()
            .filter_map(|item| Some([item["label"].as_str()?, item["text"].as_str()?]))
            .collect()
    }

    /// The summary's text and what it says about itself; `None` without a finished one.
    pub fn summary(&self) -> Option<Summary<'_>> {
        let summary = &self.node["model"]["summary"];
        (summary["status"] == "ready").then_some(())?;
        Some(Summary {
            title: summary["title"].as_str().unwrap_or_default(),
            text: summary["text"].as_str()?,
            notes: ["partial", "label"]
                .iter()
                .filter_map(|key| summary[*key].as_str())
                .collect(),
        })
    }
}

/// A finished summary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary<'a> {
    /// Its heading.
    pub title: &'a str,
    /// What it says.
    pub text: &'a str,
    /// That it is written by AI, and what it does not cover.
    pub notes: Vec<&'a str>,
}

/// The message `key` of `messages` with `values` in place; the key itself when there is none.
pub fn say(messages: &Value, locale: &dyn Locale, key: &str, values: &[(&str, Value)]) -> String {
    let values = values
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .collect();
    kn_ui_core::message_text(messages, key, &values, locale).unwrap_or_else(|| key.to_owned())
}

impl Given<'_> {
    /// The keys with numbers and amounts of each data set, by the page's source.
    fn figures(&self) -> BTreeMap<String, BTreeSet<String>> {
        let sources = self.page["layout"]["sources"].as_object().into_iter().flatten();
        sources
            .filter_map(|(name, source)| {
                let datasets = self.result["datasets"].as_array()?;
                let dataset = datasets.iter().find(|dataset| dataset["key"] == source["dataset"])?;
                let fields = ["fields", "rowKeys", "columnKeys", "values"];
                let fields = fields.iter().filter_map(|part| dataset[*part].as_array()).flatten();
                let figures = fields.filter(|field| field["type"] == "number" || field["type"] == "money");
                let keys = figures.filter_map(|field| field["key"].as_str()).map(str::to_owned);
                Some((name.clone(), keys.collect()))
            })
            .collect()
    }

    fn written(&self) -> BTreeMap<String, Value> {
        let mut out = BTreeMap::new();
        let mut rest: Vec<&Value> = self.page["layout"]["nodes"].as_array().into_iter().flatten().collect();
        while let Some(node) = rest.pop() {
            if let Some(id) = node["id"].as_str() {
                out.insert(id.to_owned(), node["props"].clone());
            }
            let slots = node["slots"].as_object().into_iter().flatten();
            rest.extend(slots.filter_map(|(_, slot)| slot.as_array()).flatten());
        }
        out
    }

    /// The answer to one read of the page.
    fn answer(&self, effect: &Value) -> Value {
        let (method, path) = (effect["method"].as_str(), effect["path"].as_str());
        match (method, path) {
            (Some("POST"), Some("/api/report-runs")) => {
                let summary = self.summary.map(|_| json!({"type": "report-summaries", "id": RUN}));
                json!({"status": 201, "headers": {}, "body": {
                    "data": {"type": "report-runs", "id": RUN, "attributes": {"status": "completed"},
                        "relationships": {
                            "result": {"data": {"type": "report-results", "id": RUN}},
                            "summary": {"data": summary}}},
                    "included": [{"type": "report-results", "id": RUN, "attributes": self.result}]}})
            }
            (Some("GET"), Some("/api/report-summaries/run")) if self.summary.is_some() => {
                json!({"status": 200, "headers": {}, "body": {
                    "data": {"type": "report-summaries", "id": RUN, "attributes": self.summary}}})
            }
            _ => json!({"status": 404, "headers": {}}),
        }
    }
}
