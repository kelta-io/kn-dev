//! One state of a run, without I/O (spec p3/03 C2, C6, C7, C10; p3/02 C8, C16): what a state
//! does with the run state it reads. The engine (kn-core's `flow_runs`) loads the run, calls
//! [`execute`], calls the tool or starts the child runs [`Action`] asks for, then [`complete`]s
//! the state with their result, and saves what comes out.
//!
//! The path members follow the States Language: `inputPath` selects the state's effective input
//! from the run state; `parameters` (a template of `.$` queries, resolved against the effective
//! input) shapes what a task, a parallel or a pass gets; `resultSelector` shapes a result;
//! `resultPath` writes it into the state's raw input (`null` discards it, default `$`); and
//! `outputPath` selects what the next state reads. A singular query that selects nothing is
//! `States.PathNotFound`; a value is never read as `""` (C7).

use std::cmp::Ordering;

use serde_json::{Map, Value};

use crate::errors::{self, FlowError};
use crate::paths::Query;

/// The run's limits a state checks (C9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// `flows.run.max-state-bytes`: the largest run state, compact JSON.
    pub max_state_bytes: usize,
    /// `flows.map.max-items`.
    pub max_map_items: usize,
    /// `flows.map.max-concurrency`: the most items at once, whatever the map asks.
    pub max_map_concurrency: u64,
}

impl Default for Limits {
    /// The seeded defaults.
    fn default() -> Self {
        Self {
            max_state_bytes: 262_144,
            max_map_items: 1000,
            max_map_concurrency: 10,
        }
    }
}

/// What a state asks for next.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Go to `next` with `state`.
    Next {
        /// The next state.
        next: String,
        /// The run state it reads.
        state: Value,
    },
    /// The machine ends with `output`.
    End {
        /// The machine's output.
        output: Value,
    },
    /// A `fail` state: the machine fails with this error; no retry or catch applies.
    Fail(FlowError),
    /// The state raised this error: its retry and catch decide ([`errors::route`]).
    Error(FlowError),
    /// A task: call `tool` with `parameters`, then [`complete`] with its result.
    Call {
        /// The `flow-tools` key.
        tool: String,
        /// The resolved parameters.
        parameters: Value,
    },
    /// A parallel: run each branch on `input` as a child run.
    Parallel {
        /// The branches' input.
        input: Value,
        /// How many branches.
        branches: usize,
    },
    /// A map: run the iterator on each item as a child run.
    Map {
        /// The items, in order.
        items: Vec<Value>,
        /// `itemContext` resolved, `$.context` of every item.
        context: Value,
        /// Items at once.
        concurrency: u64,
        /// Items that may fail.
        tolerated: u64,
    },
}

/// The machine at `pointer` of `definition` (`""`: the definition; a parallel branch
/// `/states/<name>/branches/<n>`, a map iterator `/states/<name>/iterator`).
pub fn machine<'d>(definition: &'d Value, pointer: &str) -> Option<&'d Value> {
    definition.pointer(pointer)
}

/// The pointer of branch `index` of the parallel `state` in the machine at `pointer`.
pub fn branch_pointer(pointer: &str, state: &str, index: usize) -> String {
    format!("{pointer}/states/{}/branches/{index}", crate::escape(state))
}

/// The pointer of the iterator of the map `state` in the machine at `pointer`.
pub fn iterator_pointer(pointer: &str, state: &str) -> String {
    format!("{pointer}/states/{}/iterator", crate::escape(state))
}

/// The state `name` of `machine`.
pub fn state<'m>(machine: &'m Value, name: &str) -> Option<&'m Value> {
    machine.get("states").and_then(|states| states.get(name))
}

/// The `startAt` of `machine`.
pub fn start(machine: &Value) -> Option<&str> {
    machine.get("startAt").and_then(Value::as_str)
}

fn text<'s>(state: &'s Value, member: &str) -> Option<&'s str> {
    state.get(member).and_then(Value::as_str)
}

/// `state`'s `type`.
pub fn state_type(state: &Value) -> &str {
    text(state, "type").unwrap_or_default()
}

/// Runs `state` on the run state `raw`.
pub fn execute(state: &Value, raw: &Value, limits: &Limits) -> Action {
    match run(state, raw, limits) {
        Ok(action) => action,
        Err(error) => Action::Error(error),
    }
}

fn run(state: &Value, raw: &Value, limits: &Limits) -> Result<Action, FlowError> {
    match state_type(state) {
        "pass" => {
            let effective = effective_input(state, raw)?;
            let result = match (state.get("result"), state.get("parameters")) {
                (Some(result), _) => result.clone(),
                (None, Some(template)) => resolve(template, &effective)?,
                (None, None) => effective,
            };
            Ok(finish(state, raw, result, limits))
        }
        "choice" => {
            let effective = effective_input(state, raw)?;
            let chosen = state
                .get("choices")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .find(|rule| holds(rule, &effective))
                .and_then(|rule| text(rule, "next"))
                .or_else(|| text(state, "default"));
            let Some(next) = chosen else {
                return Err(FlowError::new(
                    errors::NO_CHOICE_MATCHED,
                    "no choice rule holds and the state has no default",
                ));
            };
            let output = output(state, effective)?;
            check_size(&output, limits)?;
            Ok(Action::Next {
                next: next.to_owned(),
                state: output,
            })
        }
        "succeed" => {
            let effective = effective_input(state, raw)?;
            let output = output(state, effective)?;
            check_size(&output, limits)?;
            Ok(Action::End { output })
        }
        "fail" => {
            let name = text(state, "error").unwrap_or(errors::FAILED);
            Ok(Action::Fail(match text(state, "cause") {
                Some(cause) => FlowError::new(name, cause),
                None => FlowError::named(name),
            }))
        }
        "task" => {
            let effective = effective_input(state, raw)?;
            let parameters = match state.get("parameters") {
                Some(template) => resolve(template, &effective)?,
                None => effective,
            };
            Ok(Action::Call {
                tool: text(state, "tool").unwrap_or_default().to_owned(),
                parameters,
            })
        }
        "parallel" => {
            let effective = effective_input(state, raw)?;
            let input = match state.get("parameters") {
                Some(template) => resolve(template, &effective)?,
                None => effective,
            };
            let branches = state.get("branches").and_then(Value::as_array).map_or(0, Vec::len);
            Ok(Action::Parallel { input, branches })
        }
        "map" => {
            let effective = effective_input(state, raw)?;
            let items_path = text(state, "itemsPath").unwrap_or("$");
            let items = match read(items_path, &effective)? {
                Value::Array(items) => items,
                _ => {
                    return Err(FlowError::new(
                        errors::PARAMETERS_INVALID,
                        format!("{items_path} does not select an array"),
                    ));
                }
            };
            if items.len() > limits.max_map_items {
                return Err(FlowError::new(
                    errors::PARAMETERS_INVALID,
                    format!(
                        "{} items, more than flows.map.max-items ({})",
                        items.len(),
                        limits.max_map_items
                    ),
                ));
            }
            let context = match state.get("itemContext") {
                Some(template) => resolve(template, &effective)?,
                None => Value::Null,
            };
            let asked = state.get("maxConcurrency").and_then(Value::as_u64).unwrap_or(0);
            let concurrency = match asked {
                0 => limits.max_map_concurrency,
                n => n.min(limits.max_map_concurrency),
            }
            .max(1);
            Ok(Action::Map {
                items,
                context,
                concurrency,
                tolerated: state.get("toleratedFailures").and_then(Value::as_u64).unwrap_or(0),
            })
        }
        other => Err(FlowError::new(
            errors::TASK_FAILED,
            format!("state type '{other}' has no engine"),
        )),
    }
}

/// Ends a task, a parallel or a map with its `result`: `resultSelector`, `resultPath`,
/// `outputPath`, the state size and the transition.
pub fn complete(state: &Value, raw: &Value, result: Value, limits: &Limits) -> Action {
    let selected = match state.get("resultSelector") {
        Some(template) => match resolve(template, &result) {
            Ok(selected) => selected,
            Err(error) => return Action::Error(error),
        },
        None => result,
    };
    finish(state, raw, selected, limits)
}

/// The run state a catcher passes on: `raw` with `error` at `result_path` (`None` discards it).
pub fn caught(raw: &Value, error: &FlowError, result_path: Option<&str>, limits: &Limits) -> Result<Value, FlowError> {
    let mut state = raw.clone();
    if let Some(path) = result_path {
        write(&mut state, path, error.to_json())?;
    }
    check_size(&state, limits)?;
    Ok(state)
}

fn finish(state: &Value, raw: &Value, result: Value, limits: &Limits) -> Action {
    let combined = match state.get("resultPath") {
        None => Ok(result),
        Some(Value::Null) => Ok(raw.clone()),
        Some(path) => {
            let mut combined = raw.clone();
            write(&mut combined, path.as_str().unwrap_or("$"), result).map(|()| combined)
        }
    };
    let output = match combined.and_then(|combined| output(state, combined)) {
        Ok(output) => output,
        Err(error) => return Action::Error(error),
    };
    if let Err(error) = check_size(&output, limits) {
        return Action::Error(error);
    }
    match text(state, "next") {
        Some(next) => Action::Next {
            next: next.to_owned(),
            state: output,
        },
        None => Action::End { output },
    }
}

fn check_size(state: &Value, limits: &Limits) -> Result<(), FlowError> {
    let bytes = state.to_string().len();
    if bytes > limits.max_state_bytes {
        Err(FlowError::new(
            errors::RESULT_TOO_LARGE,
            format!(
                "the run state is {bytes} bytes, more than flows.run.max-state-bytes ({})",
                limits.max_state_bytes
            ),
        ))
    } else {
        Ok(())
    }
}

fn parse(path: &str) -> Result<Query, FlowError> {
    Query::parse(path).map_err(|e| FlowError::new(errors::PARAMETERS_INVALID, format!("{path}: {e}")))
}

/// What `path` reads from `root` (C7).
fn read(path: &str, root: &Value) -> Result<Value, FlowError> {
    parse(path)?
        .read(root)
        .ok_or_else(|| FlowError::new(errors::PATH_NOT_FOUND, format!("{path} selects nothing")))
}

fn write(root: &mut Value, path: &str, value: Value) -> Result<(), FlowError> {
    parse(path)?.set(root, value).map_err(|e| {
        FlowError::new(
            errors::PATH_NOT_FOUND,
            format!("{path} cannot be written: {}", e.message),
        )
    })
}

fn effective_input(state: &Value, raw: &Value) -> Result<Value, FlowError> {
    match text(state, "inputPath") {
        Some(path) => read(path, raw),
        None => Ok(raw.clone()),
    }
}

fn output(state: &Value, combined: Value) -> Result<Value, FlowError> {
    match text(state, "outputPath") {
        Some(path) => read(path, &combined),
        None => Ok(combined),
    }
}

/// Resolves a payload template against `root`: each `.$` member is replaced, under its name
/// without `.$`, by what its query reads; objects and arrays are templates too.
pub fn resolve(template: &Value, root: &Value) -> Result<Value, FlowError> {
    match template {
        Value::Object(members) => {
            let mut resolved = Map::new();
            for (key, value) in members {
                match (key.strip_suffix(".$"), value) {
                    (Some(name), Value::String(path)) => {
                        resolved.insert(name.to_owned(), read(path, root)?);
                    }
                    _ => {
                        resolved.insert(key.clone(), resolve(value, root)?);
                    }
                }
            }
            Ok(Value::Object(resolved))
        }
        Value::Array(items) => items
            .iter()
            .map(|item| resolve(item, root))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        other => Ok(other.clone()),
    }
}

/// Whether a choice rule holds on `input` (C8). A comparison with a missing variable is false.
pub fn holds(rule: &Value, input: &Value) -> bool {
    if let Some(all) = rule.get("and").and_then(Value::as_array) {
        return all.iter().all(|r| holds(r, input));
    }
    if let Some(any) = rule.get("or").and_then(Value::as_array) {
        return any.iter().any(|r| holds(r, input));
    }
    if let Some(inner) = rule.get("not") {
        return !holds(inner, input);
    }
    let Some(variable) = text(rule, "variable").and_then(|path| Query::parse(path).ok()) else {
        return false;
    };
    let left = variable.select(input).into_iter().next();
    let operator = text(rule, "operator").unwrap_or_default();
    if operator == "isPresent" {
        return rule.get("value").and_then(Value::as_bool) == Some(left.is_some());
    }
    let Some(left) = left else { return false };
    if operator == "isNull" {
        return rule.get("value").and_then(Value::as_bool) == Some(left.is_null());
    }
    let right = match text(rule, "valuePath") {
        Some(path) => match Query::parse(path)
            .ok()
            .and_then(|q| q.select(input).into_iter().next().cloned())
        {
            Some(value) => value,
            None => return false,
        },
        None => match rule.get("value") {
            Some(value) => value.clone(),
            None => return false,
        },
    };
    match operator {
        "eq" => same(left, &right),
        "ne" => !same(left, &right),
        "lt" => order(left, &right) == Some(Ordering::Less),
        "le" => matches!(order(left, &right), Some(Ordering::Less | Ordering::Equal)),
        "gt" => order(left, &right) == Some(Ordering::Greater),
        "ge" => matches!(order(left, &right), Some(Ordering::Greater | Ordering::Equal)),
        "matches" => match (left, &right) {
            (Value::String(text), Value::String(pattern)) => glob(pattern, text),
            _ => false,
        },
        "in" => right
            .as_array()
            .is_some_and(|items| items.iter().any(|item| same(left, item))),
        _ => false,
    }
}

/// JSON equality with numbers compared by value (`1` equals `1.0`).
fn same(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same(x, y)),
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| same(v, w)))
        }
        _ => left == right,
    }
}

/// Numbers by value, strings by code point; anything else has no order.
fn order(left: &Value, right: &Value) -> Option<Ordering> {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => a.as_f64()?.partial_cmp(&b.as_f64()?),
        (Value::String(a), Value::String(b)) => Some(a.cmp(b)),
        _ => None,
    }
}

/// `*` matches any run of characters, `?` one; `\` escapes the next character (R7).
pub fn glob(pattern: &str, text: &str) -> bool {
    #[derive(Clone, Copy)]
    enum Token {
        Any,
        One,
        Char(char),
    }
    let mut tokens = Vec::new();
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        tokens.push(match c {
            '*' => Token::Any,
            '?' => Token::One,
            '\\' => Token::Char(chars.next().unwrap_or('\\')),
            c => Token::Char(c),
        });
    }
    let text: Vec<char> = text.chars().collect();
    // Whether tokens[i..] matches text[j..]: the classic two-pointer glob with backtracking.
    let (mut i, mut j) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while j < text.len() {
        match tokens.get(i) {
            Some(Token::Any) => {
                star = Some((i, j));
                i += 1;
            }
            Some(Token::One) => {
                i += 1;
                j += 1;
            }
            Some(Token::Char(c)) if *c == text[j] => {
                i += 1;
                j += 1;
            }
            _ => match star {
                Some((si, sj)) => {
                    i = si + 1;
                    j = sj + 1;
                    star = Some((si, sj + 1));
                }
                None => return false,
            },
        }
    }
    tokens[i..].iter().all(|t| matches!(t, Token::Any))
}

#[cfg(test)]
mod tests;
