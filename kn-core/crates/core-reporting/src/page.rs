//! A report's page as one caller gets it (kn-dev spec p11/02 R25): the parameters with their
//! labels, what each dataset would answer, and the layout without the parts they cannot see.

use serde_json::{Value, json};

use crate::access::{self, Asking, Facts, Kind};
use crate::check::{Checked, check};
use crate::layout;
use crate::model::{self, Body, Label, ParameterType};
use crate::run::Labels;
use crate::sound;

/// A page, and what is left to read for it.
#[derive(Clone, Debug)]
pub struct Paged {
    /// `parameters` of `report-page.v1`.
    pub parameters: Vec<Value>,
    /// `datasets`.
    pub datasets: Vec<Value>,
    /// `layout`.
    pub layout: Value,
    /// The picklists whose options need the labels a record page prints, each with the place of
    /// its parameter.
    pub options: Vec<(usize, Labels)>,
    /// Whether the report asks for a summary (kn-dev spec p11/03 R29).
    pub summary: bool,
}

impl Paged {
    /// `report-page.v1`: `actions` is what its reader may do with the report.
    pub fn json(&self, title: &str, description: Option<&str>, actions: &[&str]) -> Value {
        json!({
            "title": title,
            "description": description,
            "parameters": self.parameters,
            "datasets": self.datasets,
            "layout": self.layout,
            "actions": actions,
            "summary": self.summary,
        })
    }

    /// Gives each option its label: one list per entry of `options`.
    pub fn label(&mut self, labels: Vec<Vec<String>>) {
        for ((place, asked), labels) in std::mem::take(&mut self.options).into_iter().zip(labels) {
            let options: Vec<Value> = asked
                .values
                .iter()
                .zip(labels)
                .map(|(value, label)| json!({"value": value, "label": label}))
                .collect();
            if let Some(parameter) = self.parameters.get_mut(place) {
                parameter["options"] = json!(options);
            }
        }
    }
}

/// The page of `definition` for the caller of `facts`, and the check it rests on. As with
/// [`check`], the answer counts once [`Checked::needs`] is empty.
pub fn page(definition: &Value, facts: &Facts) -> (Paged, Checked) {
    without(definition, facts, &[])
}

/// [`page`] with nothing of the datasets `left_out` (kn-dev spec p11/05 R17).
pub fn without(definition: &Value, facts: &Facts, left_out: &[String]) -> (Paged, Checked) {
    let (read, _) = model::read(definition);
    let mut checked = check(definition, facts);
    let asking = Asking::new(facts);
    let label = |label: &Label| match label {
        Label::Text(text) => text.clone(),
        Label::Message(key) => asking.text(key),
    };
    let mut options = Vec::new();
    let parameters = read
        .parameters
        .iter()
        .filter(|parameter| !checked.withheld.contains(&parameter.key))
        .enumerate()
        .map(|(place, parameter)| {
            let mut out = json!({
                "key": parameter.key,
                "type": type_name(parameter.kind),
                "label": label(&parameter.label),
                "required": parameter.required,
                "multiple": parameter.multiple,
                "default": parameter.default,
            });
            if parameter.kind == ParameterType::Choice {
                let own: Vec<Value> = parameter
                    .options
                    .iter()
                    .map(|(value, text)| {
                        let text = text.as_ref().map_or_else(|| value.clone(), label);
                        json!({"value": value, "label": text})
                    })
                    .collect();
                out["options"] = json!(own);
                let field = parameter.field.as_ref().and_then(|(collection, path)| {
                    let at = asking.collection(collection)?;
                    access::resolve(&asking, at, path)
                        .ok()
                        .filter(|found| found.kind == Kind::Picklist)
                });
                if let Some(found) = field {
                    options.push((
                        place,
                        Labels {
                            collection: found.collection.name().to_owned(),
                            field: found.field.name.clone(),
                            values: found.options().into_iter().map(Value::String).collect(),
                        },
                    ));
                }
            }
            if let Some(at) = parameter.collection.as_ref().and_then(|name| asking.collection(name)) {
                let display = at.collection.spec.display_field.as_ref();
                out["collection"] = json!(at.collection.name());
                out["displayField"] = json!(display.filter(|name| access::resolve(&asking, at, name).is_ok()));
            } else if parameter.collection.is_some() {
                out["displayField"] = Value::Null;
            }
            out
        })
        .collect();
    let sound = checked.sound.as_ref().map(|sound| sound.datasets.as_slice());
    let places = read.datasets.iter().enumerate();
    let absent: std::collections::BTreeSet<usize> = places
        .filter(|(_, dataset)| left_out.contains(&dataset.key))
        .map(|(place, _)| place)
        .collect();
    let datasets = read
        .datasets
        .iter()
        .enumerate()
        .filter(|(place, _)| !absent.contains(place))
        .map(|(place, dataset)| {
            let status = match sound {
                // A field or a collection changed: nothing of it can run until it is repaired.
                None => "refused",
                Some(all) => status(all, place),
            };
            let kind = match dataset.body {
                Body::Groups(_) => "groups",
                Body::Records(_) => "records",
                Body::Blend(_) => "blend",
            };
            json!({
                "key": dataset.key,
                "title": dataset.title.as_ref().unwrap_or(&dataset.key),
                "kind": kind,
                "status": status,
                "source": layout::source_name(place),
                "drill": status == "ok" && kind != "records",
            })
        })
        .collect();
    let layout = layout::page(&read, sound, &absent);
    let needs = asking.needs();
    checked.needs.collections.extend(needs.collections);
    checked.needs.texts.extend(needs.texts);
    let paged = Paged {
        parameters,
        datasets,
        layout,
        options,
        summary: read.summary.as_ref().is_some_and(|summary| summary.enabled),
    };
    (paged, checked)
}

/// What a run would answer for a dataset before it reads a record.
fn status(all: &[sound::Dataset], place: usize) -> &'static str {
    let of = |stop: sound::Stop| match stop {
        sound::Stop::NoAccess => "noAccess",
        sound::Stop::Refused => "refused",
    };
    match all.get(place).map(|dataset| &dataset.body) {
        Some(sound::Body::Groups(Err(stop)) | sound::Body::Records(Err(stop))) => of(*stop),
        Some(sound::Body::Blend(blend)) if blend.closed.iter().all(|closed| *closed) => "noAccess",
        Some(_) => "ok",
        None => "refused",
    }
}

fn type_name(kind: ParameterType) -> &'static str {
    match kind {
        ParameterType::DateRange => "dateRange",
        ParameterType::Date => "date",
        ParameterType::Number => "number",
        ParameterType::Text => "text",
        ParameterType::Boolean => "boolean",
        ParameterType::Choice => "choice",
        ParameterType::Reference => "reference",
    }
}

#[cfg(test)]
mod tests;
