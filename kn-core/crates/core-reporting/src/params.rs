//! The reader's choices (kn-dev spec p11/01 R10): one value per parameter, checked against its
//! type, and a sample of each type for the check.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::model::{DateRange, Parameter, ParameterType, decimal};

/// The values of a run by parameter key; `None` is "no value".
pub(crate) type Values = BTreeMap<String, Option<Value>>;

/// Why a run's parameters are refused, with the parameter's key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParameterProblem {
    /// The definition has no such parameter.
    Unknown(String),
    /// A required one has no value and no default.
    Required(String),
    /// The value does not fit the type.
    Invalid(String),
}

fn date(text: &str) -> bool {
    text.len() == 10 && text.parse::<jiff::civil::Date>().is_ok()
}

/// Whether `value` is one value of `parameter`'s type.
fn one(parameter: &Parameter, value: &Value) -> bool {
    match (parameter.kind, value) {
        (ParameterType::DateRange, value) => DateRange::read(value).is_some(),
        (ParameterType::Date, Value::String(text)) => date(text),
        (ParameterType::Number, value) => decimal(value).is_some(),
        (ParameterType::Text | ParameterType::Reference, Value::String(text)) => {
            !text.is_empty() && text.chars().count() <= 1000
        }
        (ParameterType::Boolean, Value::Bool(_)) => true,
        // A picklist's options are the metadata's to know; a value it lost matches nothing.
        (ParameterType::Choice, Value::String(text)) => {
            parameter.field.is_some() || parameter.options.iter().any(|(option, _)| option == text)
        }
        _ => false,
    }
}

/// Whether `value` is a value of `parameter`: one, or with `multiple` a list of 1 to 200.
pub(crate) fn accepts(parameter: &Parameter, value: &Value) -> bool {
    match value.as_array() {
        Some(items) => {
            parameter.multiple && (1..=200).contains(&items.len()) && items.iter().all(|item| one(parameter, item))
        }
        None => one(parameter, value),
    }
}

/// The values of a run: what the reader chose, else the default. A `null` is a choice too: none.
pub(crate) fn chosen(parameters: &[Parameter], given: &Map<String, Value>) -> Result<Values, Vec<ParameterProblem>> {
    let mut problems: Vec<ParameterProblem> = given
        .keys()
        .filter(|key| !parameters.iter().any(|p| p.key == **key))
        .map(|key| ParameterProblem::Unknown(key.clone()))
        .collect();
    let mut out = Values::new();
    for parameter in parameters {
        let value = match given.get(&parameter.key) {
            Some(Value::Null) => None,
            Some(value) if accepts(parameter, value) => Some(value.clone()),
            Some(_) => {
                problems.push(ParameterProblem::Invalid(parameter.key.clone()));
                continue;
            }
            None => parameter.default.clone(),
        };
        if value.is_none() && parameter.required {
            problems.push(ParameterProblem::Required(parameter.key.clone()));
        }
        out.insert(parameter.key.clone(), value);
    }
    if problems.is_empty() { Ok(out) } else { Err(problems) }
}

/// A value of `parameter`'s type, for the check.
pub(crate) fn sample(parameter: &Parameter) -> Option<Value> {
    if let Some(default) = &parameter.default {
        return Some(default.clone());
    }
    Some(match parameter.kind {
        ParameterType::DateRange => json!({"from": "2026-01-01", "to": "2026-02-01"}),
        ParameterType::Date => json!("2026-01-01"),
        ParameterType::Number => json!("1"),
        ParameterType::Text => json!("a"),
        ParameterType::Boolean => json!(true),
        ParameterType::Choice => parameter
            .options
            .first()
            .map_or_else(|| json!("a"), |(option, _)| json!(option)),
        // An id's form is its collection's: judged when a reader chooses one.
        ParameterType::Reference => return None,
    })
}
