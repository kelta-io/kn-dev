//! The definition of a table, its static checks at save (R18, R19, R23) and its compiled form.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_catalogs::money::CurrencyTable;
use core_formula::{Capabilities, CompiledFormula, Diagnostic, Engine, FieldSchema, FieldType, ValueType};
use serde_json::{Map, Value};

/// The logical type of an input or an output (R18).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IoType {
    /// `TEXT`.
    Text,
    /// `NUMBER`.
    Number,
    /// `BOOLEAN`.
    Boolean,
    /// `DATE`.
    Date,
    /// `DATETIME`.
    Datetime,
    /// `MONEY`.
    Money,
}

impl IoType {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "TEXT" => Self::Text,
            "NUMBER" => Self::Number,
            "BOOLEAN" => Self::Boolean,
            "DATE" => Self::Date,
            "DATETIME" => Self::Datetime,
            "MONEY" => Self::Money,
            _ => return None,
        })
    }

    /// The formula type the engine reads this as.
    pub fn value_type(self) -> ValueType {
        match self {
            Self::Text => ValueType::Text,
            Self::Number => ValueType::Number,
            Self::Boolean => ValueType::Boolean,
            Self::Date => ValueType::Date,
            Self::Datetime => ValueType::Datetime,
            Self::Money => ValueType::Money,
        }
    }
}

/// One input (R18).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Input {
    /// A formula identifier.
    pub name: String,
    /// Its type.
    pub kind: IoType,
    /// A null required input is `Decision.InputInvalid`.
    pub required: bool,
}

/// One output (R18).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    /// A formula identifier.
    pub name: String,
    /// Its type.
    pub kind: IoType,
}

/// The hit policy (R20).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitPolicy {
    /// The first row whose `when` is true.
    First,
    /// Exactly one row may be true.
    Unique,
    /// Every true row, in order.
    Collect,
}

/// What no match is (R21).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoMatch {
    /// `matched: false`, null outputs.
    Empty,
    /// `Decision.NoMatch`.
    Error,
}

/// One row (R19).
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// An optional label, unique in the table.
    pub name: Option<String>,
    /// A boolean formula over the inputs.
    pub when: String,
    /// A literal for every output.
    pub then: Map<String, Value>,
}

/// One embedded test (R33).
#[derive(Clone, Debug, PartialEq)]
pub struct TestCase {
    /// Unique in the table.
    pub name: String,
    /// The input values.
    pub inputs: Map<String, Value>,
    /// What the table must answer.
    pub expect: Value,
}

/// The limits that bound a table (R18, R24, R32): settings with seeded defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// `decisions.max-inputs`.
    pub max_inputs: usize,
    /// `decisions.max-outputs`.
    pub max_outputs: usize,
    /// `decisions.max-rows`.
    pub max_rows: usize,
    /// `decisions.max-tests`.
    pub max_tests: usize,
    /// `decisions.max-eval-steps`.
    pub max_eval_steps: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_inputs: 20,
            max_outputs: 20,
            max_rows: 500,
            max_tests: 100,
            max_eval_steps: 100_000,
        }
    }
}

/// One refusal at save, at a JSON pointer of the item (R23): `400` with the code.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// `/data/attributes/rows/3/when`.
    pub pointer: String,
    /// `FORMULA_INVALID`, `type`, `duplicate`, `maxItems`, `enum`, `decisionOverlap`, `required`.
    pub code: &'static str,
    /// What is wrong, with no input values.
    pub message: String,
    /// The formula's diagnostics, for `FORMULA_INVALID`.
    pub diagnostics: Vec<Diagnostic>,
}

impl Problem {
    fn at(pointer: impl Into<String>, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            pointer: pointer.into(),
            code,
            message: message.into(),
            diagnostics: Vec::new(),
        }
    }
}

/// A table as stored: the attributes of a `decision-tables` item (R17).
#[derive(Clone, Debug, PartialEq)]
pub struct Definition {
    /// The natural key.
    pub name: String,
    /// The inputs.
    pub inputs: Vec<Input>,
    /// The outputs.
    pub outputs: Vec<Output>,
    /// The hit policy.
    pub hit_policy: HitPolicy,
    /// What no match is.
    pub no_match: NoMatch,
    /// The rows, in order.
    pub rows: Vec<Row>,
    /// The embedded tests.
    pub tests: Vec<TestCase>,
}

fn identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && name.len() <= 50
        && chars.all(|c| c.is_ascii_alphanumeric())
}

fn array<'a>(attributes: &'a Map<String, Value>, name: &str, problems: &mut Vec<Problem>) -> Option<&'a Vec<Value>> {
    match attributes.get(name) {
        Some(Value::Array(items)) => Some(items),
        None | Some(Value::Null) => None,
        Some(_) => {
            problems.push(Problem::at(
                format!("/data/attributes/{name}"),
                "type",
                "an array is required",
            ));
            None
        }
    }
}

impl Definition {
    /// The definition of `attributes`, with every structural fault at its pointer (R17-R19, R23).
    pub fn parse(attributes: &Map<String, Value>, limits: &Limits) -> Result<Self, Vec<Problem>> {
        let mut problems = Vec::new();
        let name = attributes
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let mut inputs = Vec::new();
        let mut taken = BTreeSet::new();
        match array(attributes, "inputs", &mut problems) {
            None => problems.push(Problem::at(
                "/data/attributes/inputs",
                "required",
                "inputs are required",
            )),
            Some(items) => {
                if items.is_empty() || items.len() > limits.max_inputs {
                    problems.push(Problem::at(
                        "/data/attributes/inputs",
                        "maxItems",
                        format!("a table has 1 to {} inputs", limits.max_inputs),
                    ));
                }
                for (index, item) in items.iter().enumerate() {
                    let at = format!("/data/attributes/inputs/{index}");
                    let Some(object) = item.as_object() else {
                        problems.push(Problem::at(at, "type", "an object is required"));
                        continue;
                    };
                    let (Some(input), Some(kind)) = (
                        object.get("name").and_then(Value::as_str),
                        object.get("type").and_then(Value::as_str).and_then(IoType::parse),
                    ) else {
                        problems.push(Problem::at(at, "type", "an input has a name and a type"));
                        continue;
                    };
                    if !identifier(input) {
                        problems.push(Problem::at(
                            format!("{at}/name"),
                            "pattern",
                            "a name is a formula identifier: letters and digits, starting with a letter",
                        ));
                    }
                    if !taken.insert(input.to_owned()) {
                        problems.push(Problem::at(
                            format!("{at}/name"),
                            "duplicate",
                            "names are unique across inputs and outputs",
                        ));
                    }
                    inputs.push(Input {
                        name: input.to_owned(),
                        kind,
                        required: object.get("required").and_then(Value::as_bool).unwrap_or(false),
                    });
                }
            }
        }
        let mut outputs = Vec::new();
        match array(attributes, "outputs", &mut problems) {
            None => problems.push(Problem::at(
                "/data/attributes/outputs",
                "required",
                "outputs are required",
            )),
            Some(items) => {
                if items.is_empty() || items.len() > limits.max_outputs {
                    problems.push(Problem::at(
                        "/data/attributes/outputs",
                        "maxItems",
                        format!("a table has 1 to {} outputs", limits.max_outputs),
                    ));
                }
                for (index, item) in items.iter().enumerate() {
                    let at = format!("/data/attributes/outputs/{index}");
                    let Some(object) = item.as_object() else {
                        problems.push(Problem::at(at, "type", "an object is required"));
                        continue;
                    };
                    let (Some(output), Some(kind)) = (
                        object.get("name").and_then(Value::as_str),
                        object.get("type").and_then(Value::as_str).and_then(IoType::parse),
                    ) else {
                        problems.push(Problem::at(at, "type", "an output has a name and a type"));
                        continue;
                    };
                    if !identifier(output) {
                        problems.push(Problem::at(
                            format!("{at}/name"),
                            "pattern",
                            "a name is a formula identifier: letters and digits, starting with a letter",
                        ));
                    }
                    if !taken.insert(output.to_owned()) {
                        problems.push(Problem::at(
                            format!("{at}/name"),
                            "duplicate",
                            "names are unique across inputs and outputs",
                        ));
                    }
                    outputs.push(Output {
                        name: output.to_owned(),
                        kind,
                    });
                }
            }
        }
        let hit_policy = match attributes.get("hitPolicy").and_then(Value::as_str) {
            Some("first") | None => HitPolicy::First,
            Some("unique") => HitPolicy::Unique,
            Some("collect") => HitPolicy::Collect,
            Some(_) => {
                problems.push(Problem::at(
                    "/data/attributes/hitPolicy",
                    "enum",
                    "first, unique or collect",
                ));
                HitPolicy::First
            }
        };
        let no_match = match attributes.get("noMatch").and_then(Value::as_str) {
            Some("empty") | None => NoMatch::Empty,
            Some("error") => NoMatch::Error,
            Some(_) => {
                problems.push(Problem::at("/data/attributes/noMatch", "enum", "empty or error"));
                NoMatch::Empty
            }
        };
        let mut rows = Vec::new();
        match array(attributes, "rows", &mut problems) {
            None => problems.push(Problem::at("/data/attributes/rows", "required", "rows are required")),
            Some(items) => {
                if items.is_empty() || items.len() > limits.max_rows {
                    problems.push(Problem::at(
                        "/data/attributes/rows",
                        "maxItems",
                        format!("a table has 1 to {} rows", limits.max_rows),
                    ));
                }
                let mut names = BTreeSet::new();
                for (index, item) in items.iter().enumerate().take(limits.max_rows) {
                    let at = format!("/data/attributes/rows/{index}");
                    let Some(object) = item.as_object() else {
                        problems.push(Problem::at(at, "type", "an object is required"));
                        continue;
                    };
                    let (Some(when), Some(then)) = (
                        object.get("when").and_then(Value::as_str),
                        object.get("then").and_then(Value::as_object),
                    ) else {
                        problems.push(Problem::at(at, "type", "a row has a when formula and a then object"));
                        continue;
                    };
                    let row_name = object.get("name").and_then(Value::as_str).map(str::to_owned);
                    if let Some(row_name) = &row_name
                        && !names.insert(row_name.clone())
                    {
                        problems.push(Problem::at(format!("{at}/name"), "duplicate", "row names are unique"));
                    }
                    rows.push(Row {
                        name: row_name,
                        when: when.to_owned(),
                        then: then.clone(),
                    });
                }
            }
        }
        let mut tests = Vec::new();
        if let Some(items) = array(attributes, "tests", &mut problems) {
            if items.len() > limits.max_tests {
                problems.push(Problem::at(
                    "/data/attributes/tests",
                    "maxItems",
                    format!("a table has at most {} tests", limits.max_tests),
                ));
            }
            let mut names = BTreeSet::new();
            for (index, item) in items.iter().enumerate().take(limits.max_tests) {
                let at = format!("/data/attributes/tests/{index}");
                let Some(object) = item.as_object() else {
                    problems.push(Problem::at(at, "type", "an object is required"));
                    continue;
                };
                let (Some(test), Some(inputs_of), Some(expect)) = (
                    object.get("name").and_then(Value::as_str),
                    object.get("inputs").and_then(Value::as_object),
                    object.get("expect").filter(|e| e.is_object()),
                ) else {
                    problems.push(Problem::at(at, "type", "a test has a name, inputs and expect"));
                    continue;
                };
                if !names.insert(test.to_owned()) {
                    problems.push(Problem::at(format!("{at}/name"), "duplicate", "test names are unique"));
                }
                tests.push(TestCase {
                    name: test.to_owned(),
                    inputs: inputs_of.clone(),
                    expect: expect.clone(),
                });
            }
        }
        if problems.is_empty() {
            Ok(Self {
                name,
                inputs,
                outputs,
                hit_policy,
                no_match,
                rows,
                tests,
            })
        } else {
            Err(problems)
        }
    }
}

/// A compiled table: every `when` compiled against the inputs, ready to evaluate (R19, R24).
#[derive(Clone)]
pub struct Table {
    pub(crate) definition: Definition,
    pub(crate) engine: Arc<Engine>,
    pub(crate) whens: Vec<CompiledFormula>,
    pub(crate) limits: Limits,
    pub(crate) currencies: Arc<CurrencyTable>,
}

impl std::fmt::Debug for Table {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Table({})", self.definition.name)
    }
}

impl Table {
    /// The definition.
    pub fn definition(&self) -> &Definition {
        &self.definition
    }

    /// The table's inputs.
    pub fn inputs(&self) -> &[Input] {
        &self.definition.inputs
    }

    /// The table's outputs.
    pub fn outputs(&self) -> &[Output] {
        &self.definition.outputs
    }

    /// Parses and compiles `attributes` in one step: every static check of R18, R19 and R23.
    pub fn from_attributes(
        attributes: &Map<String, Value>,
        limits: &Limits,
        currencies: Arc<CurrencyTable>,
    ) -> Result<Self, Vec<Problem>> {
        let definition = Definition::parse(attributes, limits)?;
        Self::compile(definition, limits, currencies)
    }

    /// Compiles `definition`: the conditions, the `then` values and the overlap check (R19, R23).
    pub fn compile(
        definition: Definition,
        limits: &Limits,
        currencies: Arc<CurrencyTable>,
    ) -> Result<Self, Vec<Problem>> {
        let engine = Arc::new(Engine::with_capabilities(Capabilities {
            pure: true,
            ..Capabilities::default()
        }));
        let schema: FieldSchema = definition
            .inputs
            .iter()
            .map(|input| {
                (
                    input.name.clone(),
                    FieldType {
                        value_type: input.kind.value_type(),
                        nullable: true,
                    },
                )
            })
            .collect();
        let mut problems = Vec::new();
        let mut whens = Vec::new();
        for (index, row) in definition.rows.iter().enumerate() {
            let at = format!("/data/attributes/rows/{index}");
            match engine.compile(&row.when, Some(&schema), core_formula::Limits::default()) {
                Ok(compiled) => {
                    if !matches!(compiled.inferred_type(), ValueType::Boolean | ValueType::Null) {
                        problems.push(Problem::at(
                            format!("{at}/when"),
                            "type",
                            "a condition is a BOOLEAN formula",
                        ));
                    }
                    whens.push(compiled);
                }
                Err(diagnostic) => problems.push(Problem {
                    pointer: format!("{at}/when"),
                    code: "FORMULA_INVALID",
                    message: diagnostic.message.clone(),
                    diagnostics: vec![diagnostic],
                }),
            }
            problems.extend(check_then(
                &definition.outputs,
                &row.then,
                &format!("{at}/then"),
                &currencies,
            ));
        }
        if definition.hit_policy == HitPolicy::Unique {
            let mut seen: BTreeMap<String, usize> = BTreeMap::new();
            for (index, row) in definition.rows.iter().enumerate() {
                let normal = row.when.split_whitespace().collect::<Vec<_>>().join(" ");
                if let Some(first) = seen.insert(normal, index) {
                    problems.push(Problem::at(
                        format!("/data/attributes/rows/{index}/when"),
                        "decisionOverlap",
                        format!("row {index} has the same condition as row {first} in a unique table"),
                    ));
                }
            }
        }
        if problems.is_empty() {
            Ok(Self {
                definition,
                engine,
                whens,
                limits: *limits,
                currencies,
            })
        } else {
            Err(problems)
        }
    }
}

/// R19: `then` has a literal of the right type for every output, and nothing else.
fn check_then(outputs: &[Output], then: &Map<String, Value>, at: &str, currencies: &CurrencyTable) -> Vec<Problem> {
    let mut problems = Vec::new();
    for output in outputs {
        match then.get(&output.name) {
            None | Some(Value::Null) => problems.push(Problem::at(
                format!("{at}/{}", output.name),
                "type",
                "every output has a value in every row",
            )),
            Some(value) => {
                if let Err(message) = literal_fits(output.kind, value, currencies) {
                    problems.push(Problem::at(format!("{at}/{}", output.name), "type", message));
                }
            }
        }
    }
    for key in then.keys() {
        if !outputs.iter().any(|o| &o.name == key) {
            problems.push(Problem::at(format!("{at}/{key}"), "type", "not an output of the table"));
        }
    }
    problems
}

/// Whether `value` is a literal of `kind` (R19, R30): the same rules check an input.
pub(crate) fn literal_fits(kind: IoType, value: &Value, currencies: &CurrencyTable) -> Result<(), String> {
    match kind {
        IoType::Text if value.is_string() => Ok(()),
        IoType::Boolean if value.is_boolean() => Ok(()),
        IoType::Number => match value {
            Value::Number(_) => Ok(()),
            Value::String(text) if text.parse::<rust_decimal::Decimal>().is_ok() => Ok(()),
            _ => Err("a number, or exact decimal text".to_owned()),
        },
        IoType::Date => match value.as_str() {
            Some(text) if text.len() == 10 && text.parse::<jiff::civil::Date>().is_ok() => Ok(()),
            _ => Err("a date as YYYY-MM-DD".to_owned()),
        },
        IoType::Datetime => match value.as_str() {
            Some(text) if text.parse::<jiff::Timestamp>().is_ok() => Ok(()),
            _ => Err("an instant as RFC 3339".to_owned()),
        },
        IoType::Money => {
            let Some((amount, Some(currency))) = core_catalogs::money::wire_members(value) else {
                return Err("money as {amount, currency}".to_owned());
            };
            let Some(exponent) = currencies.exponent(currency) else {
                return Err("an unknown currency".to_owned());
            };
            core_catalogs::money::parse_amount(amount, exponent)
                .map(|_| ())
                .map_err(|error| error.to_string())
        }
        IoType::Text => Err("text".to_owned()),
        IoType::Boolean => Err("a boolean".to_owned()),
    }
}
