//! The walk of a definition (spec p3/02 C3): the language's structure, each machine's
//! transitions and reachability, each task's tool, every query and the limits. Each machine (the
//! definition, a parallel branch, a map iterator) is its own scope: its transitions name its own
//! states only.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::paths::Query;
use crate::{
    AVAILABLE_TOOL_KINDS, Context, FLOW_DEFINITION_INVALID, FLOW_NOT_RUNNABLE, FLOW_PATH_INVALID,
    FLOW_SIGNAL_UNDECLARED, FLOW_START_UNKNOWN, FLOW_STATE_EXIT, FLOW_STATE_TYPE_UNAVAILABLE, FLOW_STATE_TYPE_UNKNOWN,
    FLOW_STATE_UNREACHABLE, FLOW_TARGET_UNKNOWN, FLOW_TOOL_NOT_USABLE, FLOW_TOOL_UNKNOWN, MAX_BYTES, MAX_DEPTH,
    MAX_RETRY, MAX_STATES, MAX_WAIT_SECONDS, Problem, STATE_TYPES, escape,
};

/// The longest query, comment and cause.
const MAX_TEXT: usize = 1000;

/// The choice operators (C8).
const OPERATORS: [&str; 10] = [
    "eq",
    "ne",
    "lt",
    "le",
    "gt",
    "ge",
    "matches",
    "in",
    "isPresent",
    "isNull",
];

/// The wait members, exactly one of which a wait state names (C17; spec p3/08 C1).
const WAITS: [&str; 5] = ["seconds", "secondsPath", "timestamp", "timestampPath", "signal"];

/// The members each state type may have, besides `type` and `comment`.
fn members(state_type: &str) -> &'static [&'static str] {
    match state_type {
        "task" => &[
            "inputPath",
            "outputPath",
            "tool",
            "parameters",
            "resultSelector",
            "resultPath",
            "timeoutSeconds",
            "await",
            "retry",
            "catch",
            "next",
            "end",
        ],
        "pass" => &[
            "inputPath",
            "outputPath",
            "result",
            "parameters",
            "resultPath",
            "next",
            "end",
        ],
        "choice" => &["inputPath", "outputPath", "choices", "default"],
        "wait" => &[
            "inputPath",
            "outputPath",
            "seconds",
            "secondsPath",
            "timestamp",
            "timestampPath",
            "signal",
            "timeoutSeconds",
            "resultPath",
            "catch",
            "next",
            "end",
        ],
        "parallel" => &[
            "inputPath",
            "outputPath",
            "branches",
            "parameters",
            "resultSelector",
            "resultPath",
            "timeoutSeconds",
            "retry",
            "catch",
            "next",
            "end",
        ],
        "map" => &[
            "inputPath",
            "outputPath",
            "itemsPath",
            "itemContext",
            "iterator",
            "maxConcurrency",
            "toleratedFailures",
            "resultSelector",
            "resultPath",
            "timeoutSeconds",
            "retry",
            "catch",
            "next",
            "end",
        ],
        "succeed" => &["inputPath", "outputPath"],
        "fail" => &["error", "cause"],
        _ => &[],
    }
}

/// The members a state type must have.
fn required(state_type: &str) -> &'static [&'static str] {
    match state_type {
        "task" => &["tool"],
        "choice" => &["choices"],
        "parallel" => &["branches"],
        "map" => &["iterator"],
        _ => &[],
    }
}

/// Whether a state of this type leaves through exactly one of `next` and `end` (R4).
fn has_exit(state_type: &str) -> bool {
    matches!(state_type, "task" | "pass" | "wait" | "parallel" | "map")
}

/// `^[A-Za-z][A-Za-z0-9_-]{0,79}$`.
fn is_state_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= 80
        && bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$`, at most 100 characters.
fn is_tool_key(key: &str) -> bool {
    let part = |p: &str| {
        let mut bytes = p.bytes();
        bytes.next().is_some_and(|b| b.is_ascii_lowercase())
            && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    key.len() <= 100 && key.split('.').count() >= 2 && key.split('.').all(part)
}

/// `^[A-Za-z][A-Za-z0-9_.-]{0,99}$`.
fn is_error_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= 100
        && bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// `^[a-z][a-z0-9-]{0,62}$`: a signal name (spec p3/08 C7).
pub fn is_signal_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= 63
        && bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn is_positive_integer(value: &Value, minimum: u64) -> bool {
    value.as_u64().is_some_and(|n| n >= minimum)
}

/// Every problem of `definition` in `context`, sorted by pointer, then code.
pub fn validate(definition: &Value, context: &Context) -> Vec<Problem> {
    let bytes = serde_json::to_string(definition).map_or(u64::MAX, |text| text.len() as u64);
    if bytes > context.limits.max_bytes {
        return vec![Problem::limit(
            "",
            context.limits.max_bytes,
            Some(MAX_BYTES),
            format!(
                "The definition is {bytes} bytes; the limit is {}",
                context.limits.max_bytes
            ),
        )];
    }
    let mut walk = Walk {
        context,
        problems: Vec::new(),
        states: 0,
    };
    walk.machine(definition, "", 0);
    if walk.states > context.limits.max_states {
        let limit = context.limits.max_states;
        let states = walk.states;
        walk.problems.push(Problem::limit(
            "",
            limit,
            Some(MAX_STATES),
            format!("The definition has {states} states; the limit is {limit}"),
        ));
    }
    let mut problems = walk.problems;
    problems.sort_by(|a, b| (a.pointer.as_str(), a.code).cmp(&(b.pointer.as_str(), b.code)));
    problems
}

/// The tool keys the definition's tasks name, at any depth, whatever else is wrong with it.
pub fn tool_keys(definition: &Value) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    each_task(definition, &mut |_, key, _| {
        keys.insert(key.to_owned());
    });
    keys
}

/// C7: `FLOW_NOT_RUNNABLE` at each task whose tool exists but whose kind no engine runs yet
/// ([`AVAILABLE_TOOL_KINDS`]). An active flow must have none.
pub fn not_runnable(definition: &Value, context: &Context) -> Vec<Problem> {
    let mut problems = Vec::new();
    each_task(definition, &mut |at, key, _| {
        if let Some(tool) = context.tools.get(key)
            && !AVAILABLE_TOOL_KINDS.contains(&tool.kind.as_str())
        {
            problems.push(Problem::new(
                FLOW_NOT_RUNNABLE,
                &format!("{at}/tool"),
                format!("The tool '{key}' of kind '{}' cannot run yet", tool.kind),
            ));
        }
    });
    problems.sort_by(|a, b| a.pointer.cmp(&b.pointer));
    problems
}

/// Calls `found` with the pointer, tool key and state of every task of `definition`, at any depth
/// (a parallel's branches, a map's iterator), whatever else is wrong with it. A tool's own
/// save-time checks walk with it (kn-dev spec p3/06 C12).
pub fn each_task(definition: &Value, found: &mut dyn FnMut(&str, &str, &Value)) {
    tasks(definition, "", found);
}

fn tasks(machine: &Value, at: &str, found: &mut dyn FnMut(&str, &str, &Value)) {
    let Some(states) = machine.get("states").and_then(Value::as_object) else {
        return;
    };
    for (name, state) in states {
        let here = format!("{at}/states/{}", escape(name));
        match state.get("type").and_then(Value::as_str) {
            Some("task") => {
                if let Some(key) = state.get("tool").and_then(Value::as_str) {
                    found(&here, key, state);
                }
            }
            Some("parallel") => {
                for (i, branch) in state
                    .get("branches")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    tasks(branch, &format!("{here}/branches/{i}"), found);
                }
            }
            Some("map") => {
                if let Some(iterator) = state.get("iterator") {
                    tasks(iterator, &format!("{here}/iterator"), found);
                }
            }
            _ => {}
        }
    }
}

struct Walk<'c> {
    context: &'c Context,
    problems: Vec<Problem>,
    states: u64,
}

impl Walk<'_> {
    fn invalid(&mut self, at: &str, message: impl Into<String>) {
        self.problems.push(Problem::new(FLOW_DEFINITION_INVALID, at, message));
    }

    fn unknown_members(&mut self, object: &Map<String, Value>, at: &str, allowed: &[&str]) {
        for name in object.keys() {
            if !allowed.contains(&name.as_str()) {
                self.invalid(
                    &format!("{at}/{}", escape(name)),
                    format!("'{name}' is not a member here"),
                );
            }
        }
    }

    /// A state machine at `at`, `depth` parallel or map levels down.
    fn machine(&mut self, value: &Value, at: &str, depth: u64) {
        let limit = self.context.limits.max_depth;
        if depth > limit {
            self.problems.push(Problem::limit(
                at,
                limit,
                Some(MAX_DEPTH),
                format!("Parallel and map states nest at most {limit} deep"),
            ));
            return;
        }
        let Some(object) = value.as_object() else {
            self.invalid(at, "A state machine is an object");
            return;
        };
        self.unknown_members(object, at, &["comment", "startAt", "states"]);
        self.comment(object, at);
        let start_at = format!("{at}/startAt");
        let start = match object.get("startAt") {
            None => {
                self.invalid(&start_at, "'startAt' is required");
                None
            }
            Some(Value::String(name)) => {
                if !is_state_name(name) {
                    self.invalid(&start_at, "A state name is a letter, then letters, digits, _ or -");
                }
                Some(name.as_str())
            }
            Some(_) => {
                self.invalid(&start_at, "'startAt' is a state name");
                None
            }
        };
        let states_at = format!("{at}/states");
        let empty = Map::new();
        let states = match object.get("states") {
            None => {
                self.invalid(&states_at, "'states' is required");
                &empty
            }
            Some(Value::Object(states)) => {
                if states.is_empty() {
                    self.invalid(&states_at, "A machine has at least one state");
                }
                states
            }
            Some(_) => {
                self.invalid(&states_at, "'states' is an object of named states");
                &empty
            }
        };
        self.states += states.len() as u64;
        let names: BTreeSet<&str> = states.keys().map(String::as_str).collect();
        let mut graph: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for (name, state) in states {
            let here = format!("{states_at}/{}", escape(name));
            if !is_state_name(name) {
                self.invalid(&here, "A state name is a letter, then letters, digits, _ or -");
            }
            let edges = self.state(state, &here, depth, &names);
            graph.insert(name.as_str(), edges);
        }
        let Some(start) = start else {
            return;
        };
        if !names.contains(start) {
            self.problems.push(Problem::new(
                FLOW_START_UNKNOWN,
                &start_at,
                format!("No state is named '{start}'"),
            ));
            return;
        }
        let mut reached: BTreeSet<&str> = BTreeSet::new();
        let mut stack = vec![start];
        while let Some(name) = stack.pop() {
            if reached.insert(name) {
                for target in graph.get(name).into_iter().flatten() {
                    if let Some(target) = names.get(target.as_str()) {
                        stack.push(target);
                    }
                }
            }
        }
        for name in names.difference(&reached) {
            self.problems.push(Problem::new(
                FLOW_STATE_UNREACHABLE,
                &format!("{states_at}/{}", escape(name)),
                format!("No transition leads to '{name}'"),
            ));
        }
    }

    fn comment(&mut self, object: &Map<String, Value>, at: &str) {
        if let Some(comment) = object.get("comment")
            && !comment.as_str().is_some_and(|c| c.chars().count() <= MAX_TEXT)
        {
            self.invalid(
                &format!("{at}/comment"),
                "A comment is a string of at most 1000 characters",
            );
        }
    }

    /// A transition at `at`: the target when it exists.
    fn target(&mut self, value: &Value, at: &str, names: &BTreeSet<&str>, edges: &mut Vec<String>) {
        match value.as_str() {
            Some(name) if names.contains(name) => edges.push(name.to_owned()),
            Some(name) => self.problems.push(Problem::new(
                FLOW_TARGET_UNKNOWN,
                at,
                format!("No state of this machine is named '{name}'"),
            )),
            None => self.invalid(at, "A transition is a state name"),
        }
    }

    /// One state; answers the states it may go to.
    fn state(&mut self, value: &Value, at: &str, depth: u64, names: &BTreeSet<&str>) -> Vec<String> {
        let mut edges = Vec::new();
        let Some(object) = value.as_object() else {
            self.invalid(at, "A state is an object");
            return edges;
        };
        let type_at = format!("{at}/type");
        let state_type = match object.get("type") {
            None => {
                self.invalid(&type_at, "'type' is required");
                return edges;
            }
            Some(Value::String(t)) if STATE_TYPES.contains(&t.as_str()) => t.as_str(),
            Some(other) => {
                self.problems.push(Problem::new(
                    FLOW_STATE_TYPE_UNKNOWN,
                    &type_at,
                    format!("{other} is not a state type: one of {}", STATE_TYPES.join(", ")),
                ));
                return edges;
            }
        };
        if self.context.unavailable_state_types.contains(state_type) {
            self.problems.push(Problem::new(
                FLOW_STATE_TYPE_UNAVAILABLE,
                &type_at,
                format!("The state type '{state_type}' is not available yet"),
            ));
        }
        let mut allowed = vec!["type", "comment"];
        allowed.extend_from_slice(members(state_type));
        self.unknown_members(object, at, &allowed);
        self.comment(object, at);
        for name in required(state_type) {
            if !object.contains_key(*name) {
                self.invalid(&format!("{at}/{name}"), format!("A {state_type} state needs '{name}'"));
            }
        }
        if has_exit(state_type) && object.contains_key("next") == object.contains_key("end") {
            self.problems.push(Problem::new(
                FLOW_STATE_EXIT,
                at,
                "A state has exactly one of 'next' and 'end'",
            ));
        }
        if state_type == "wait" {
            self.wait(object, at);
        }
        for (name, member) in object {
            let here = format!("{at}/{}", escape(name));
            if !allowed.contains(&name.as_str()) {
                continue;
            }
            match name.as_str() {
                "inputPath" | "outputPath" | "itemsPath" => self.path(member, &here, false),
                "secondsPath" | "timestampPath" => self.path(member, &here, true),
                "resultPath" => self.result_path(member, &here),
                "parameters" | "resultSelector" | "itemContext" => self.template(member, &here),
                "next" => self.target(member, &here, names, &mut edges),
                "end" if member != &Value::Bool(true) => self.invalid(&here, "'end' is true, or absent"),
                "timeoutSeconds" if !is_positive_integer(member, 1) => {
                    self.invalid(&here, "'timeoutSeconds' is an integer of at least 1");
                }
                "maxConcurrency" | "toleratedFailures" | "seconds" if !is_positive_integer(member, 0) => {
                    self.invalid(&here, format!("'{name}' is an integer of at least 0"));
                }
                "seconds" | "timeoutSeconds" if state_type == "wait" => self.wait_limit(member, &here),
                "timestamp" if !member.as_str().is_some_and(|t| t.parse::<jiff::Timestamp>().is_ok()) => {
                    self.invalid(&here, "'timestamp' is an RFC 3339 date-time");
                }
                "signal" => self.signal(member, &here),
                "retry" => self.list(member, &here, |walk, item, at| walk.retrier(item, at)),
                "catch" => self.list(member, &here, |walk, item, at| {
                    walk.catcher(item, at, names, &mut edges)
                }),
                "choices" => self.choices(member, &here, names, &mut edges),
                "default" => self.target(member, &here, names, &mut edges),
                "branches" => match member.as_array() {
                    Some(branches) if !branches.is_empty() => {
                        for (i, branch) in branches.iter().enumerate() {
                            self.machine(branch, &format!("{here}/{i}"), depth + 1);
                        }
                    }
                    _ => self.invalid(&here, "'branches' is a non-empty array of state machines"),
                },
                "iterator" => self.machine(member, &here, depth + 1),
                "tool" => self.tool(object, member, at),
                "error" if !member.as_str().is_some_and(is_error_name) => {
                    self.invalid(&here, "'error' is an error name")
                }
                "cause" if !member.as_str().is_some_and(|c| c.chars().count() <= MAX_TEXT) => {
                    self.invalid(&here, "'cause' is a string of at most 1000 characters");
                }
                // `type`, `comment` and `result` (any value) are checked above or free.
                _ => {}
            }
        }
        edges
    }

    fn list(&mut self, value: &Value, at: &str, mut item: impl FnMut(&mut Self, &Value, &str)) {
        match value.as_array() {
            Some(items) => {
                for (i, value) in items.iter().enumerate() {
                    item(self, value, &format!("{at}/{i}"));
                }
            }
            None => self.invalid(at, "An array"),
        }
    }

    /// A query at `at`; `singular` where only names and indexes may appear.
    fn path(&mut self, value: &Value, at: &str, singular: bool) {
        let Some(text) = value.as_str() else {
            self.invalid(at, "A query is a string");
            return;
        };
        if text.chars().count() > MAX_TEXT {
            self.problems.push(Problem::new(
                FLOW_PATH_INVALID,
                at,
                "A query is at most 1000 characters",
            ));
            return;
        }
        match Query::parse(text) {
            Err(error) => self.problems.push(Problem::new(
                FLOW_PATH_INVALID,
                at,
                format!("Not a JSONPath query the engine accepts: {error}"),
            )),
            Ok(query) if singular && !query.is_singular() => self.problems.push(Problem::new(
                FLOW_PATH_INVALID,
                at,
                "This member is a singular query: names and indexes only",
            )),
            Ok(_) => {}
        }
    }

    fn result_path(&mut self, value: &Value, at: &str) {
        if !value.is_null() {
            self.path(value, at, true);
        }
    }

    /// A payload template: `.$` members are queries, object members templates too.
    fn template(&mut self, value: &Value, at: &str) {
        let Some(object) = value.as_object() else {
            self.invalid(at, "A template is an object");
            return;
        };
        for (key, member) in object {
            let here = format!("{at}/{}", escape(key));
            if key.is_empty() || key.chars().count() > 200 {
                self.invalid(&here, "A member name is 1 to 200 characters");
            } else if key.ends_with(".$") {
                self.path(member, &here, false);
            } else {
                self.template_value(member, &here);
            }
        }
    }

    fn template_value(&mut self, value: &Value, at: &str) {
        match value {
            Value::Object(_) => self.template(value, at),
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    self.template_value(item, &format!("{at}/{i}"));
                }
            }
            _ => {}
        }
    }

    fn error_names(&mut self, object: &Map<String, Value>, at: &str) {
        let here = format!("{at}/errorEquals");
        match object.get("errorEquals").and_then(Value::as_array) {
            None => self.invalid(&here, "'errorEquals' is required: a non-empty array of error names"),
            Some(names) => {
                let unique: BTreeSet<String> = names.iter().map(Value::to_string).collect();
                if names.is_empty() || unique.len() != names.len() {
                    self.invalid(&here, "'errorEquals' is a non-empty array of distinct error names");
                }
                for (i, name) in names.iter().enumerate() {
                    if !name.as_str().is_some_and(is_error_name) {
                        self.invalid(&format!("{here}/{i}"), "An error name");
                    }
                }
            }
        }
    }

    fn retrier(&mut self, value: &Value, at: &str) {
        let Some(object) = value.as_object() else {
            self.invalid(at, "A retrier is an object");
            return;
        };
        self.unknown_members(
            object,
            at,
            &[
                "errorEquals",
                "maxRetries",
                "intervalSeconds",
                "backoffRate",
                "maxIntervalSeconds",
            ],
        );
        self.error_names(object, at);
        if let Some(max) = object.get("maxRetries") {
            let here = format!("{at}/maxRetries");
            let limit = self.context.limits.max_retry;
            match max.as_u64() {
                None => self.invalid(&here, "'maxRetries' is an integer of at least 0"),
                Some(n) if n > limit => self.problems.push(Problem::limit(
                    &here,
                    limit,
                    Some(MAX_RETRY),
                    format!("'maxRetries' is at most {limit}"),
                )),
                Some(_) => {}
            }
        }
        for (name, minimum, exclusive) in [
            ("intervalSeconds", 0.0, true),
            ("backoffRate", 1.0, false),
            ("maxIntervalSeconds", 0.0, true),
        ] {
            if let Some(member) = object.get(name) {
                let ok = member
                    .as_f64()
                    .is_some_and(|n| if exclusive { n > minimum } else { n >= minimum });
                if !ok {
                    let bound = if exclusive { "above" } else { "at least" };
                    self.invalid(
                        &format!("{at}/{name}"),
                        format!("'{name}' is a number {bound} {minimum}"),
                    );
                }
            }
        }
    }

    fn catcher(&mut self, value: &Value, at: &str, names: &BTreeSet<&str>, edges: &mut Vec<String>) {
        let Some(object) = value.as_object() else {
            self.invalid(at, "A catcher is an object");
            return;
        };
        self.unknown_members(object, at, &["errorEquals", "next", "resultPath"]);
        self.error_names(object, at);
        match object.get("next") {
            Some(next) => self.target(next, &format!("{at}/next"), names, edges),
            None => self.invalid(&format!("{at}/next"), "A catcher names its 'next' state"),
        }
        if let Some(path) = object.get("resultPath") {
            self.result_path(path, &format!("{at}/resultPath"));
        }
    }

    /// A wait's own rules (spec p3/08 C1): one wait member; `timeoutSeconds` and `resultPath` only
    /// with a signal.
    fn wait(&mut self, object: &Map<String, Value>, at: &str) {
        if WAITS.iter().filter(|w| object.contains_key(**w)).count() != 1 {
            self.invalid(at, format!("A wait state has exactly one of {}", WAITS.join(", ")));
        }
        if !object.contains_key("signal") {
            for name in ["timeoutSeconds", "resultPath"] {
                if object.contains_key(name) {
                    self.invalid(&format!("{at}/{name}"), format!("'{name}' is for a signal wait only"));
                }
            }
        }
    }

    /// A literal wait `seconds` or a signal's `timeoutSeconds`, at most `flows.wait.max-seconds`.
    fn wait_limit(&mut self, value: &Value, at: &str) {
        let limit = self.context.limits.max_wait_seconds;
        if value.as_u64().is_some_and(|n| n > limit) {
            self.problems.push(Problem::limit(
                at,
                limit,
                Some(MAX_WAIT_SECONDS),
                format!("A wait is at most {limit} seconds"),
            ));
        }
    }

    /// A wait's `signal`: a declared `name`, and at most one of a literal `key` and a singular
    /// `keyPath` (spec p3/08 C1, C7).
    fn signal(&mut self, value: &Value, at: &str) {
        let Some(object) = value.as_object() else {
            self.invalid(at, "A signal is an object with a 'name'");
            return;
        };
        self.unknown_members(object, at, &["name", "key", "keyPath"]);
        let name_at = format!("{at}/name");
        match object.get("name").and_then(Value::as_str) {
            Some(name) if is_signal_name(name) => {
                if !self.context.signals.contains(name) {
                    self.problems.push(Problem::new(
                        FLOW_SIGNAL_UNDECLARED,
                        &name_at,
                        format!("The flow declares no signal '{name}' in its 'signals'"),
                    ));
                }
            }
            _ => self.invalid(
                &name_at,
                "A signal name is a lower-case letter, then letters, digits or -",
            ),
        }
        if object.contains_key("key") && object.contains_key("keyPath") {
            self.invalid(at, "A signal has at most one of 'key' and 'keyPath'");
        }
        if let Some(key) = object.get("key")
            && !key.as_str().is_some_and(|k| (1..=200).contains(&k.chars().count()))
        {
            self.invalid(&format!("{at}/key"), "A signal key is 1 to 200 characters");
        }
        if let Some(path) = object.get("keyPath") {
            self.path(path, &format!("{at}/keyPath"), true);
        }
    }

    fn choices(&mut self, value: &Value, at: &str, names: &BTreeSet<&str>, edges: &mut Vec<String>) {
        match value.as_array() {
            Some(rules) if !rules.is_empty() => {
                for (i, rule) in rules.iter().enumerate() {
                    let here = format!("{at}/{i}");
                    self.rule(rule, &here, true);
                    if let Some(object) = rule.as_object() {
                        match object.get("next") {
                            Some(next) => self.target(next, &format!("{here}/next"), names, edges),
                            None => self.invalid(&format!("{here}/next"), "A choice rule names its 'next' state"),
                        }
                    }
                }
            }
            _ => self.invalid(at, "'choices' is a non-empty array of rules"),
        }
    }

    /// A boolean rule (C8); `top` for a choice's own rule, which also has `next`.
    fn rule(&mut self, value: &Value, at: &str, top: bool) {
        let Some(object) = value.as_object() else {
            self.invalid(at, "A rule is an object");
            return;
        };
        let with_next = |members: &[&'static str]| {
            let mut members = members.to_vec();
            if top {
                members.push("next");
            }
            members
        };
        if let Some(list) = object.get("and").or_else(|| object.get("or")) {
            let name = if object.contains_key("and") { "and" } else { "or" };
            self.unknown_members(object, at, &with_next(&[name]));
            let here = format!("{at}/{name}");
            match list.as_array() {
                Some(rules) if !rules.is_empty() => {
                    for (i, rule) in rules.iter().enumerate() {
                        self.rule(rule, &format!("{here}/{i}"), false);
                    }
                }
                _ => self.invalid(&here, format!("'{name}' is a non-empty array of rules")),
            }
        } else if let Some(inner) = object.get("not") {
            self.unknown_members(object, at, &with_next(&["not"]));
            self.rule(inner, &format!("{at}/not"), false);
        } else if object.contains_key("variable") || object.contains_key("operator") {
            self.unknown_members(object, at, &with_next(&["variable", "operator", "value", "valuePath"]));
            self.comparison(object, at);
        } else {
            self.invalid(at, "A rule is 'and', 'or', 'not' or a comparison");
        }
    }

    fn comparison(&mut self, object: &Map<String, Value>, at: &str) {
        match object.get("variable") {
            Some(variable) => self.path(variable, &format!("{at}/variable"), true),
            None => self.invalid(&format!("{at}/variable"), "A comparison names its 'variable'"),
        }
        if let Some(path) = object.get("valuePath") {
            self.path(path, &format!("{at}/valuePath"), true);
        }
        let operator_at = format!("{at}/operator");
        let operator = match object.get("operator").and_then(Value::as_str) {
            Some(op) if OPERATORS.contains(&op) => op,
            Some(op) => {
                self.invalid(
                    &operator_at,
                    format!("'{op}' is not an operator: one of {}", OPERATORS.join(", ")),
                );
                return;
            }
            None => {
                self.invalid(&operator_at, "A comparison names its 'operator'");
                return;
            }
        };
        let value = object.get("value");
        let value_at = format!("{at}/value");
        let scalar = |v: &Value| !v.is_object() && !v.is_array();
        match operator {
            "isPresent" | "isNull" | "in" | "matches" => {
                if object.contains_key("valuePath") {
                    self.invalid(
                        &format!("{at}/valuePath"),
                        format!("'{operator}' compares with a literal 'value'"),
                    );
                }
                let (ok, what) = match operator {
                    "in" => (
                        value
                            .and_then(Value::as_array)
                            .is_some_and(|v| !v.is_empty() && v.iter().all(scalar)),
                        "a non-empty array of scalars",
                    ),
                    "matches" => (value.is_some_and(Value::is_string), "a glob pattern string"),
                    _ => (value.is_some_and(Value::is_boolean), "a boolean"),
                };
                if !ok {
                    self.invalid(&value_at, format!("The 'value' of '{operator}' is {what}"));
                }
            }
            _ => {
                if value.is_some() == object.contains_key("valuePath") {
                    self.invalid(at, "A comparison has exactly one of 'value' and 'valuePath'");
                } else if let Some(value) = value {
                    let ordered = matches!(operator, "lt" | "le" | "gt" | "ge");
                    let ok = if ordered {
                        value.is_string() || value.is_number()
                    } else {
                        scalar(value)
                    };
                    if !ok {
                        let what = if ordered { "a string or a number" } else { "a scalar" };
                        self.invalid(&value_at, format!("The 'value' of '{operator}' is {what}"));
                    }
                }
            }
        }
    }

    /// A task's `tool`: it exists, its trigger types allow this flow, and the task's parameters
    /// and timeout fit it.
    fn tool(&mut self, state: &Map<String, Value>, value: &Value, at: &str) {
        let here = format!("{at}/tool");
        let Some(key) = value.as_str().filter(|key| is_tool_key(key)) else {
            self.invalid(&here, "A tool is a flow-tools key");
            return;
        };
        let Some(tool) = self.context.tools.get(key) else {
            self.problems.push(Problem::new(
                FLOW_TOOL_UNKNOWN,
                &here,
                format!("No flow tool is named '{key}'"),
            ));
            return;
        };
        if let Some(trigger) = &self.context.trigger_type
            && !tool.trigger_types.is_empty()
            && !tool.trigger_types.contains(trigger)
        {
            self.problems.push(Problem::new(
                FLOW_TOOL_NOT_USABLE,
                &here,
                format!("The tool '{key}' is not usable from a '{trigger}' flow"),
            ));
        }
        if let (Some(Value::Object(parameters)), Some(schema)) = (state.get("parameters"), &tool.input_schema) {
            let found = crate::parameters::check(parameters, schema, &format!("{at}/parameters"));
            self.problems.extend(found);
        }
        if let (Some(timeout), Some(max)) = (
            state.get("timeoutSeconds").and_then(Value::as_u64),
            tool.max_timeout_seconds,
        ) && timeout > max
        {
            self.problems.push(Problem::limit(
                &format!("{at}/timeoutSeconds"),
                max,
                None,
                format!("The tool '{key}' allows a timeout of at most {max} seconds"),
            ));
        }
    }
}

#[cfg(test)]
mod tests;
