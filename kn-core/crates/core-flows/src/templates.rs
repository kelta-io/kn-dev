//! Literal message templates, checked on save (kn-dev spec p3/10 C7, C8). A tool's `inputSchema`
//! marks the member that names a `message-templates` key with `x-kn-widget: template-key`, and
//! the member that holds its variables with `x-kn-widget: template-variables` and
//! `x-kn-template-from`, the key member's name (spec p2/08's vocabulary): nothing here names a
//! tool. When a task gives the key as a literal, the save refuses a key no variant has
//! (`templateUnknown`), a key with a secret variable in any variant (`secretVariable`: a run's
//! state keeps every value), a variable the variant chosen by the tenant's default locale does
//! not declare (`undeclaredVariable`), a required variable given neither as a literal nor as a
//! `.$` member (`required`, at the variables member), and a literal value its schema refuses (its
//! constraint code). Each is a `FLOW_PARAMETERS_INVALID` problem. A dynamic key, a dynamic
//! variables member and dynamic values are checked when the step runs; so are the variables of a
//! key with no variant in the default lookup.
//!
//! The save hook reads the keys' variants and the locale settings; [`problems`] is pure.

use std::collections::{BTreeMap, BTreeSet};

use core_catalogs::json_schema;
use serde_json::{Map, Value};

use crate::parameters::problem;
use crate::{Problem, Tool, each_task, escape};

/// The widget of a member that names a `message-templates` key.
pub const TEMPLATE_KEY: &str = "template-key";
/// The widget of a member that holds the variables of the key its `x-kn-template-from` names.
pub const TEMPLATE_VARIABLES: &str = "template-variables";
/// The member naming the variables' key member.
pub const TEMPLATE_FROM: &str = "x-kn-template-from";

/// No variant has the key.
pub const TEMPLATE_UNKNOWN: &str = "templateUnknown";
/// A variant of the key declares a secret variable (C7).
pub const SECRET_VARIABLE: &str = "secretVariable";
/// The chosen variant does not declare the variable.
pub const UNDECLARED_VARIABLE: &str = "undeclaredVariable";

/// A pattern's backtracking budget, as the catalogs check their own schemas.
const BACKTRACK_LIMIT: usize = 1_000_000;

/// One variant of a template key: its locale as authored and its `variables` schema.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Variant {
    /// The authored locale.
    pub locale: String,
    /// The variables schema; `None`: no variable.
    pub variables: Option<Value>,
}

/// A template key's variants, and whether any declares a secret variable.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Template {
    /// Every variant of the key.
    pub variants: Vec<Variant>,
    /// Any variant declares a secret variable (spec p2/07's union over the variants).
    pub secret: bool,
}

/// A tag in comparison form: ASCII lower case, `_` as `-`; `None` outside spec p2/07's grammar.
pub fn normalize_locale(tag: &str) -> Option<String> {
    if tag.len() > 35 || !tag.is_ascii() {
        return None;
    }
    let normalized = tag.replace('_', "-").to_ascii_lowercase();
    let mut parts = normalized.split('-');
    let language = parts.next()?;
    let fits = (2..=3).contains(&language.len())
        && language.bytes().all(|byte| byte.is_ascii_lowercase())
        && parts.all(|part| (2..=8).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_alphanumeric()));
    fits.then_some(normalized)
}

/// The lookup of a send without a locale (spec p2/07): the tenant's default locale, its primary
/// language, then the module's default, each once.
pub fn lookup_order(tenant_default: &str, module_default: &str) -> Vec<String> {
    let mut order = Vec::with_capacity(3);
    if let Some(first) = normalize_locale(tenant_default) {
        let primary = first.split('-').next().unwrap_or_default().to_owned();
        order.push(first);
        if !order.contains(&primary) {
            order.push(primary);
        }
    }
    if let Some(fallback) = normalize_locale(module_default)
        && !order.contains(&fallback)
    {
        order.push(fallback);
    }
    order
}

/// The variant of `template` the first tag of `order` matches.
pub fn choose<'t>(template: &'t Template, order: &[String]) -> Option<&'t Variant> {
    order.iter().find_map(|tag| {
        template
            .variants
            .iter()
            .find(|variant| normalize_locale(&variant.locale).as_ref() == Some(tag))
    })
}

/// A tool's template members: `(key member, its variables member)`.
fn members(tool: &Tool) -> Vec<(String, Option<String>)> {
    let Some(properties) = tool
        .input_schema
        .as_ref()
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    let widget = |schema: &Value| schema.get("x-kn-widget").and_then(Value::as_str).map(str::to_owned);
    properties
        .iter()
        .filter(|(_, schema)| widget(schema).as_deref() == Some(TEMPLATE_KEY))
        .map(|(key, _)| {
            let variables = properties
                .iter()
                .find(|(_, schema)| {
                    widget(schema).as_deref() == Some(TEMPLATE_VARIABLES)
                        && schema.get(TEMPLATE_FROM).and_then(Value::as_str) == Some(key)
                })
                .map(|(name, _)| name.clone());
            (key.clone(), variables)
        })
        .collect()
}

/// A task that gives a template key as a literal.
struct LiteralTask<'a> {
    /// The task's pointer.
    at: &'a str,
    /// Its parameters.
    parameters: &'a Map<String, Value>,
    /// The key member.
    member: &'a str,
    /// The literal key.
    key: &'a str,
    /// The key's variables member, when the tool has one.
    variables: Option<&'a str>,
}

/// Calls `found` with each task that gives a template key as a literal.
fn literal_tasks(definition: &Value, tools: &BTreeMap<String, Tool>, found: &mut dyn FnMut(LiteralTask<'_>)) {
    each_task(definition, &mut |at, tool_key, state| {
        let Some(tool) = tools.get(tool_key) else {
            return;
        };
        let Some(parameters) = state.get("parameters").and_then(Value::as_object) else {
            return;
        };
        for (member, variables) in members(tool) {
            if let Some(key) = parameters.get(&member).and_then(Value::as_str) {
                found(LiteralTask {
                    at,
                    parameters,
                    member: &member,
                    key,
                    variables: variables.as_deref(),
                });
            }
        }
    });
}

/// The template keys `definition`'s tasks give as literals: the ones a save reads.
pub fn literal_keys(definition: &Value, tools: &BTreeMap<String, Tool>) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    literal_tasks(definition, tools, &mut |task| {
        keys.insert(task.key.to_owned());
    });
    keys
}

/// The problems of `definition`'s literal templates, the variants by key in `templates`, the
/// variant chosen by `order` ([`lookup_order`]).
pub fn problems(
    definition: &Value,
    tools: &BTreeMap<String, Tool>,
    templates: &BTreeMap<String, Template>,
    order: &[String],
) -> Vec<Problem> {
    let mut problems = Vec::new();
    literal_tasks(definition, tools, &mut |task| {
        let LiteralTask {
            at,
            parameters,
            member,
            key,
            variables,
        } = task;
        let here = format!("{at}/parameters/{}", escape(member));
        let Some(template) = templates.get(key).filter(|template| !template.variants.is_empty()) else {
            problems.push(problem(
                &here,
                TEMPLATE_UNKNOWN,
                format!("No message template has the key '{key}'"),
            ));
            return;
        };
        if template.secret {
            problems.push(problem(
                &here,
                SECRET_VARIABLE,
                format!("The template '{key}' has a secret variable, which a flow cannot send"),
            ));
            return;
        }
        let (Some(variables), Some(variant)) = (variables, choose(template, order)) else {
            return;
        };
        if parameters.contains_key(&format!("{variables}.$")) {
            return;
        }
        let given = match parameters.get(variables) {
            None => &Map::new(),
            Some(Value::Object(given)) => given,
            Some(_) => return,
        };
        problems.extend(check_variables(
            &format!("{at}/parameters/{}", escape(variables)),
            key,
            given,
            variant.variables.as_ref(),
        ));
    });
    problems.sort_by(|a, b| a.pointer.cmp(&b.pointer));
    problems
}

/// `given` (at `at`) against the variant's `schema`: undeclared names, missing required names and
/// refused literal values.
fn check_variables(at: &str, key: &str, given: &Map<String, Value>, schema: Option<&Value>) -> Vec<Problem> {
    let mut problems = Vec::new();
    let properties = schema
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object);
    for name in schema
        .and_then(|schema| schema.get("required"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !given.contains_key(name) && !given.contains_key(&format!("{name}.$")) {
            problems.push(problem(
                at,
                "required",
                format!("The template '{key}' needs the variable '{name}', as a literal or a dynamic '{name}.$'"),
            ));
        }
    }
    for (member, value) in given {
        let here = format!("{at}/{}", escape(member));
        let (name, dynamic) = match member.strip_suffix(".$") {
            Some(name) => (name, true),
            None => (member.as_str(), false),
        };
        let Some(declared) = properties.and_then(|properties| properties.get(name)) else {
            problems.push(problem(
                &here,
                UNDECLARED_VARIABLE,
                format!("The template '{key}' has no variable '{name}'"),
            ));
            continue;
        };
        if dynamic || crate::parameters::holds_dynamic(value) {
            continue;
        }
        for violation in json_schema::validate(declared, value, BACKTRACK_LIMIT) {
            problems.push(problem(
                &format!("{here}{}", violation.path),
                violation.code,
                format!("Variable '{name}' of the template '{key}': {}", violation.message),
            ));
        }
    }
    problems
}

#[cfg(test)]
mod tests;
