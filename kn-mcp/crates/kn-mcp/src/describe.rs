//! Short listed schemas and `describe_tool` (kn-dev spec p8/41 R1–R9; a security path).
//!
//! A tool's contract may be far larger than what a list should carry. One contract has three
//! forms here:
//!
//! - **checked** ([`Contract`], [`Checked`]): JSON Schema 2020-12 with each shared definition once
//!   under `$defs` and each recursion a real `$ref`. A call is checked against it, and
//!   `describe_tool` answers it. It is compiled once per process; what is the caller's own (their
//!   enums) is a small schema beside it.
//! - **listed** ([`Contract::listed`]): what `tools/list` shows, without a `$ref` or a top-level
//!   combinator. An argument whose schema is recursive or larger than a whole tool may be is
//!   never copied out: it is short from the start.
//! - **fitted** ([`fit`]): the listed tool at `max-listed-tool-bytes`, its largest arguments made
//!   short ([`short`]) until it fits.
//!
//! A short argument says how to read the whole one, so a refused call names it again
//! ([`point_at_describe_tool`], R8).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use http::StatusCode;
use jsonschema::error::ValidationErrorKind;
use jsonschema::{ValidationError, Validator};
use serde_json::{Map, Value, json};

use crate::config_schema::TOP_LEVEL_COMBINATORS;
use crate::metrics::ToolOutcome;
use crate::schema_deref::Resolver;
use crate::tools::{INVALID_ARGUMENT, ToolResult, escape, invalid};

/// `describe_tool`.
pub const DESCRIBE_TOOL: &str = "describe_tool";
/// The contract of its input and answer, kn-protocol `schemas/mcp/describe-tool.v1`.
pub const SCHEMA: &str = include_str!("../mcp-schemas/describe-tool.v1.schema.json");
/// The default of the module setting `max-listed-tool-bytes` (R1).
pub const DEFAULT_MAX_LISTED_TOOL_BYTES: usize = 6_144;
/// The most errors one refused call answers (R8).
pub const MAX_ERRORS: usize = 20;
/// The most bytes they take together (R8).
pub const MAX_ERROR_BYTES: usize = 8_192;

/// The most characters of an argument's own description in its short form (R2).
const MAX_OWN_DESCRIPTION: usize = 300;
/// The most characters of the member names in a short form (R2).
const MAX_MEMBERS: usize = 200;
/// The most characters of one error's detail.
const MAX_DETAIL: usize = 600;
/// A value this long is not repeated in an error's detail.
const MAX_QUOTED_VALUE: usize = 120;
/// Combinators nested deeper than this are not read for names, types or constants.
const MAX_NESTING: usize = 12;
/// The listed forms one contract keeps: one per `max-listed-tool-bytes` in use by its installs.
const MAX_KEPT_LIMITS: usize = 8;

const COMBINATORS: [&str; 3] = ["allOf", "oneOf", "anyOf"];
const LOCAL: &str = "#/$defs/";

// ---------------------------------------------------------------------------------------------
// The checked form (R6)
// ---------------------------------------------------------------------------------------------

/// `node` of document `base` in its checked form: every `$ref` is `#/$defs/<name>`, and the
/// definitions it reaches are its `$defs`, each once. `None` for a reference the documents do not
/// hold.
pub fn bundled(node: &Value, base: &'static str, resolver: &dyn Resolver) -> Option<Value> {
    let mut bundler = Bundler::new(resolver);
    let node = bundler.copy(node, base)?;
    Some(with_defs(node, &bundler.defs))
}

/// Collects the definitions the schemas of one contract share.
pub struct Bundler<'r> {
    resolver: &'r dyn Resolver,
    /// The name of each definition met, by the address of its schema in the documents, which
    /// outlive the bundler: two references that differ in form name one definition.
    names: BTreeMap<usize, String>,
    defs: Map<String, Value>,
}

impl<'r> Bundler<'r> {
    /// A bundler of the documents `resolver` holds.
    pub fn new(resolver: &'r dyn Resolver) -> Self {
        Self {
            resolver,
            names: BTreeMap::new(),
            defs: Map::new(),
        }
    }

    /// The definitions met so far, by name.
    pub fn defs(&self) -> &Map<String, Value> {
        &self.defs
    }

    /// `node` of document `base` with every `$ref` rewritten to `#/$defs/<name>`. `None` for a
    /// reference the documents do not hold.
    pub fn copy(&mut self, node: &Value, base: &'static str) -> Option<Value> {
        Some(match node {
            Value::Object(members) => {
                let mut out = Map::new();
                for (key, value) in members {
                    match key.as_str() {
                        "$ref" if value.is_string() => {
                            let name = self.name(value.as_str()?, base)?;
                            out.insert(key.clone(), json!(format!("{LOCAL}{name}")));
                        }
                        // An embedded schema's own identifiers would move the base of its
                        // references; its definitions are reached through them.
                        "$id" | "$schema" | "$comment" if value.is_string() => {}
                        "$defs" => {}
                        _ => {
                            out.insert(key.clone(), self.copy(value, base)?);
                        }
                    }
                }
                Value::Object(out)
            }
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|item| self.copy(item, base))
                    .collect::<Option<Vec<Value>>>()?,
            ),
            other => other.clone(),
        })
    }

    fn name(&mut self, reference: &str, base: &'static str) -> Option<String> {
        let resolver = self.resolver;
        let (target_base, target) = resolver.resolve(reference, base)?;
        let address = std::ptr::from_ref(target) as usize;
        if let Some(name) = self.names.get(&address) {
            return Some(name.clone());
        }
        let (file, pointer) = reference.split_once('#').unwrap_or((reference, ""));
        let last = pointer
            .rsplit('/')
            .find(|token| !token.is_empty())
            .or_else(|| {
                file.rsplit('/')
                    .next()
                    .and_then(|file| file.split('.').next())
            })
            .unwrap_or("schema");
        let mut name: String = last
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        if name.is_empty() {
            name.push_str("schema");
        }
        let plain = name.clone();
        let mut n = 2;
        while self.names.values().any(|taken| *taken == name) {
            name = format!("{plain}_{n}");
            n += 1;
        }
        self.names.insert(address, name.clone());
        let copy = self.copy(target, target_base)?;
        self.defs.insert(name.clone(), copy);
        Some(name)
    }
}

/// `schema` with the definitions of `defs` it reaches, under `$defs`.
pub fn with_defs(mut schema: Value, defs: &Map<String, Value>) -> Value {
    let mut reached: BTreeSet<&str> = BTreeSet::new();
    let mut open: Vec<&Value> = vec![&schema];
    while let Some(node) = open.pop() {
        match node {
            Value::Object(members) => {
                if let Some((name, target)) = members
                    .get("$ref")
                    .and_then(Value::as_str)
                    .and_then(|reference| reference.strip_prefix(LOCAL))
                    .and_then(|name| defs.get_key_value(name))
                    && reached.insert(name)
                {
                    open.push(target);
                }
                open.extend(members.values());
            }
            Value::Array(items) => open.extend(items),
            _ => {}
        }
    }
    let kept: Map<String, Value> = defs
        .iter()
        .filter(|(name, _)| reached.contains(name.as_str()))
        .map(|(name, schema)| (name.clone(), schema.clone()))
        .collect();
    if !kept.is_empty()
        && let Some(members) = schema.as_object_mut()
    {
        members.insert("$defs".into(), Value::Object(kept));
    }
    schema
}

/// `node` with the reference it is, if any, replaced by its target, siblings kept over it. The
/// references inside the target stay.
pub fn opened(node: &Value, defs: &Map<String, Value>) -> Value {
    let mut node = node.clone();
    for _ in 0..MAX_NESTING {
        let Some(members) = node.as_object_mut() else {
            break;
        };
        let Some(Value::Object(target)) = members
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(|reference| reference.strip_prefix(LOCAL))
            .and_then(|name| defs.get(name))
        else {
            break;
        };
        members.remove("$ref");
        for (key, value) in target {
            match members.get_mut(key) {
                // Two sets of keywords on one node both hold: join what can be joined.
                Some(own) if key == "properties" => merge(own, value, false),
                Some(_) => {}
                None => {
                    members.insert(key.clone(), value.clone());
                }
            }
        }
    }
    node
}

/// Lays `over` on `base`: objects join member by member, anything else is `over`'s when `wins`.
fn merge(base: &mut Value, over: &Value, wins: bool) {
    match (base, over) {
        (Value::Object(base), Value::Object(over)) => {
            for (key, value) in over {
                match base.get_mut(key) {
                    Some(own) => merge(own, value, wins),
                    None => {
                        base.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (base, over) if wins => *base = over.clone(),
        _ => {}
    }
}

/// One packaged contract, in its checked form.
#[derive(Debug, Default)]
pub struct Contract {
    schema: Value,
    /// `attributes` is a JSON:API body's: its members are arguments of their own (R1).
    body: bool,
    validator: OnceLock<Option<Validator>>,
    listed: Mutex<Vec<(usize, Arc<Value>)>>,
}

impl PartialEq for Contract {
    fn eq(&self, other: &Self) -> bool {
        self.schema == other.schema && self.body == other.body
    }
}

#[cfg(test)]
thread_local! {
    /// How many schemas this thread compiled.
    pub(crate) static COMPILED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn compile(schema: &Value) -> Option<Validator> {
    #[cfg(test)]
    COMPILED.with(|compiled| compiled.set(compiled.get() + 1));
    jsonschema::draft202012::options().build(schema).ok()
}

impl Contract {
    /// The contract of an input schema whose references are all `#/$defs/<name>` of its own
    /// `$defs`.
    pub fn new(schema: Value) -> Self {
        Self {
            schema,
            ..Self::default()
        }
    }

    /// The contract of a generated tool with a JSON:API body: R1 may shorten the members of
    /// `attributes` one by one.
    pub fn of_body(schema: Value) -> Self {
        Self {
            schema,
            body: true,
            ..Self::default()
        }
    }

    /// The checked schema, `$defs` included.
    pub fn schema(&self) -> &Value {
        &self.schema
    }

    /// The problems of `arguments` (R8).
    pub fn problems(&self, arguments: &Value) -> Vec<Problem> {
        match self.validator.get_or_init(|| compile(&self.schema)) {
            Some(validator) => found(validator, &self.schema, arguments),
            None => vec![uncompiled()],
        }
    }

    /// The input schema `tools/list` shows of the tool of `head` at `limit` bytes a tool, before
    /// the caller's enums: no `$ref`, no top-level combinator, and nothing larger than `limit`
    /// copied out of `$defs` (R7). `fixed`: every caller's tool has this head, so the schema is
    /// fitted to it here. Computed once per process and limit.
    fn listed(&self, head: &Value, fixed: bool, limit: usize) -> Arc<Value> {
        let mut kept = self.listed.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, listed)) = kept.iter().find(|(l, _)| *l == limit) {
            return listed.clone();
        }
        let name = head.get("name").and_then(Value::as_str).unwrap_or_default();
        let mut listed = listed_input(&self.schema, name, limit, self.body);
        if fixed {
            let mut tool = head.clone();
            tool["inputSchema"] = listed;
            listed = fit(tool, limit, self.body)["inputSchema"].take();
        }
        let listed = Arc::new(listed);
        if kept.len() >= MAX_KEPT_LIMITS {
            kept.remove(0);
        }
        kept.push((limit, listed.clone()));
        listed
    }
}

/// The schema a call is checked against: a packaged contract, a schema of the caller's own beside
/// it, or the second alone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Checked {
    contract: Option<Arc<Contract>>,
    beside: Value,
}

impl Checked {
    /// A packaged contract and, beside it, what is this caller's: a schema that only narrows it
    /// (their enums). `Null` for nothing.
    pub fn packaged(contract: Arc<Contract>, beside: Value) -> Self {
        Self {
            contract: Some(contract),
            beside,
        }
    }

    /// A schema built for this caller. It is small.
    pub fn own(schema: Value) -> Self {
        Self {
            contract: None,
            beside: schema,
        }
    }

    /// The problems of `arguments` against both, at most [`MAX_ERRORS`] within
    /// [`MAX_ERROR_BYTES`].
    pub fn problems(&self, arguments: &Value) -> Vec<Problem> {
        let mut problems = self
            .contract
            .as_ref()
            .map(|contract| contract.problems(arguments))
            .unwrap_or_default();
        if !self.beside.is_null() {
            for problem in crate::tools::problems(&self.beside, arguments) {
                if !problems.contains(&problem) {
                    problems.push(problem);
                }
            }
        }
        problems.truncate(MAX_ERRORS);
        problems
    }

    /// The whole schema, the caller's part laid on the contract: what `describe_tool` answers.
    pub fn whole(&self) -> Value {
        let mut whole = match &self.contract {
            Some(contract) => contract.schema.clone(),
            None => return self.beside.clone(),
        };
        if !self.beside.is_null() {
            merge(&mut whole, &self.beside, true);
        }
        whole
    }

    /// The caller's own part.
    pub fn own_part(&self) -> &Value {
        &self.beside
    }

    /// Whether the members of `attributes` are arguments of their own (R1).
    fn is_body(&self) -> bool {
        self.contract.as_ref().is_some_and(|contract| contract.body)
    }

    /// The input schema `tools/list` starts from, with the caller's enums.
    fn listed(&self, head: &Value, fixed: bool, limit: usize) -> Value {
        let Some(contract) = &self.contract else {
            let mut listed = self.beside.clone();
            if let Some(members) = listed.as_object_mut() {
                for keyword in TOP_LEVEL_COMBINATORS {
                    members.remove(keyword);
                }
            }
            return listed;
        };
        let mut listed = contract.listed(head, fixed, limit).as_ref().clone();
        let own = self.beside.get("properties").and_then(Value::as_object);
        if let (Some(own), Some(properties)) = (
            own,
            listed.get_mut("properties").and_then(Value::as_object_mut),
        ) {
            for (name, schema) in own {
                match properties.get_mut(name) {
                    Some(argument) if is_short(argument) => {}
                    Some(argument) => merge(argument, schema, true),
                    None => {
                        properties.insert(name.clone(), schema.clone());
                    }
                }
            }
        }
        listed
    }
}

/// One tool of a caller's list.
#[derive(Clone, Debug, PartialEq)]
pub struct Definition {
    /// The tool object without its `inputSchema`.
    head: Value,
    fixed: bool,
    checked: Checked,
    /// The most bytes it is listed with, when that is less than the install's.
    most: Option<usize>,
}

impl Definition {
    /// A tool of a packaged contract whose texts depend on the caller.
    pub fn new(head: Value, checked: Checked) -> Self {
        Self {
            head,
            fixed: false,
            checked,
            most: None,
        }
    }

    /// A tool of a packaged contract whose texts are the same for every caller.
    pub fn fixed(head: Value, checked: Checked) -> Self {
        Self {
            head,
            fixed: true,
            checked,
            most: None,
        }
    }

    /// The tool, listed with at most `most` bytes whatever the install allows.
    #[must_use]
    pub fn within(mut self, most: Option<usize>) -> Self {
        self.most = most;
        self
    }

    /// A tool whose small `inputSchema` was built for this caller.
    pub fn own(mut tool: Value) -> Self {
        let input = tool
            .as_object_mut()
            .and_then(|members| members.remove("inputSchema"))
            .unwrap_or(Value::Null);
        Self::new(tool, Checked::own(input))
    }

    /// Its name.
    pub fn name(&self) -> &str {
        self.head
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    /// The schema a call of it is checked against.
    pub fn checked(&self) -> &Checked {
        &self.checked
    }

    /// The tool as `tools/list` shows it (R1): `narrowed` (p8/37 R23) runs first, then the largest
    /// arguments are made short until it is within `limit` bytes.
    pub fn listed(&self, limit: usize, narrowed: impl FnOnce(Value) -> Value) -> Value {
        let limit = self.most.map_or(limit, |most| most.min(limit));
        let mut tool = self.head.clone();
        tool["inputSchema"] = self.checked.listed(&self.head, self.fixed, limit);
        fit(narrowed(tool), limit, self.checked.is_body())
    }

    /// The tool with the whole schema a call is checked against.
    #[cfg(test)]
    pub(crate) fn whole(&self) -> Value {
        let mut tool = self.head.clone();
        tool["inputSchema"] = self.checked.whole();
        tool
    }
}

// ---------------------------------------------------------------------------------------------
// Reading a schema through its references
// ---------------------------------------------------------------------------------------------

fn target<'a>(node: &'a Value, root: &'a Value) -> Option<&'a Value> {
    root.get("$defs")?
        .get(node.get("$ref")?.as_str()?.strip_prefix(LOCAL)?)
}

/// `node`, then its target when it is a reference, then every branch of their combinators, each
/// with whether every value of `node` meets it (`allOf`) or only some (`oneOf`, `anyOf`).
fn parts<'a>(node: &'a Value, root: &'a Value, depth: usize, out: &mut Vec<&'a Value>) {
    if depth > MAX_NESTING || out.iter().any(|seen| std::ptr::eq(*seen, node)) {
        return;
    }
    out.push(node);
    if let Some(target) = target(node, root) {
        parts(target, root, depth + 1, out);
    }
    for keyword in COMBINATORS {
        for branch in node
            .get(keyword)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            parts(branch, root, depth + 1, out);
        }
    }
}

fn parts_of<'a>(node: &'a Value, root: &'a Value) -> Vec<&'a Value> {
    let mut out = Vec::new();
    parts(node, root, 0, &mut out);
    out
}

/// The JSON types `node` admits, `None` when it does not say.
fn types_of(node: &Value, root: &Value, depth: usize) -> Option<BTreeSet<String>> {
    if depth > MAX_NESTING {
        return None;
    }
    match node.get("type") {
        Some(Value::String(one)) => return Some(BTreeSet::from([one.clone()])),
        Some(Value::Array(some)) => {
            return Some(
                some.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
            );
        }
        _ => {}
    }
    if let Some(value) = node.get("const") {
        return Some(BTreeSet::from([type_name(value).to_owned()]));
    }
    if let Some(Value::Array(values)) = node.get("enum") {
        return Some(values.iter().map(|v| type_name(v).to_owned()).collect());
    }
    if let Some(found) = target(node, root).and_then(|t| types_of(t, root, depth + 1)) {
        return Some(found);
    }
    for branch in node
        .get("allOf")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(found) = types_of(branch, root, depth + 1) {
            return Some(found);
        }
    }
    for keyword in ["oneOf", "anyOf"] {
        let Some(branches) = node.get(keyword).and_then(Value::as_array) else {
            continue;
        };
        let mut found = BTreeSet::new();
        for branch in branches {
            found.extend(types_of(branch, root, depth + 1)?);
        }
        if !found.is_empty() {
            return Some(found);
        }
    }
    None
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// The members `node` names, in the contract's order.
fn member_names(node: &Value, root: &Value) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for part in parts_of(node, root) {
        for name in part
            .get("properties")
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(Map::keys)
        {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
    }
    names
}

// ---------------------------------------------------------------------------------------------
// The short form (R2)
// ---------------------------------------------------------------------------------------------

/// The fixed sentence of a short argument (R2).
fn sentence(tool: &str, pointer: &str) -> String {
    format!(
        "Read its schema with describe_tool {{\"tool\": \"{tool}\", \"argument\": \"{pointer}\"}} before you write it."
    )
}

/// Whether a listed argument is short already.
pub fn is_short(argument: &Value) -> bool {
    argument
        .get("description")
        .and_then(Value::as_str)
        .is_some_and(|text| {
            text.ends_with("} before you write it.")
                && text.contains("Read its schema with describe_tool {")
        })
}

/// At most `max` characters of `text`, cut at a word, the cut shown.
pub(crate) fn cut(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let head: String = text.chars().take(max.saturating_sub(1)).collect();
    let head = head
        .rsplit_once(char::is_whitespace)
        .map_or(head.as_str(), |(whole, _)| whole);
    format!("{}…", head.trim_end_matches([' ', ',', ';', ':']))
}

/// `names` joined with commas in at most `max` characters, the rest counted.
fn joined(names: &[String], max: usize) -> String {
    let mut text = String::new();
    for (index, name) in names.iter().enumerate() {
        let separator = if index == 0 { "" } else { ", " };
        let left = names.len() - index;
        let rest = format!(", and {left} more");
        let after = if left == 1 { 0 } else { rest.len() };
        if text.chars().count() + separator.len() + name.chars().count() + after > max {
            if index > 0 {
                text.push_str(&rest);
            }
            break;
        }
        text.push_str(separator);
        text.push_str(name);
    }
    text
}

/// The member names of `node`, or how many values it has (R2).
fn contents(node: &Value, root: &Value) -> Option<String> {
    let parts = parts_of(node, root);
    let values: usize = parts
        .iter()
        .filter_map(|part| part.get("enum").and_then(Value::as_array))
        .map(Vec::len)
        .sum();
    let names = member_names(node, root);
    if !names.is_empty() {
        return Some(format!("Members: {}.", joined(&names, MAX_MEMBERS - 10)));
    }
    if values > 0 {
        return Some(format!("One of {values} values."));
    }
    let items = parts.iter().find_map(|part| part.get("items"))?;
    let names = member_names(items, root);
    (!names.is_empty())
        .then(|| format!("Each item's members: {}.", joined(&names, MAX_MEMBERS - 24)))
}

/// The short form of tool `tool`'s argument at `pointer` (R2): its type, and in its description
/// its own (at most 300 characters), its member names or the number of its values (at most 200)
/// and where its schema is.
pub fn short(tool: &str, pointer: &str, argument: &Value, root: &Value) -> Value {
    let mut out = Map::new();
    if let Some(types) = types_of(argument, root, 0) {
        let types: Vec<String> = types.into_iter().collect();
        out.insert(
            "type".into(),
            match types.as_slice() {
                [one] => json!(one),
                some => json!(some),
            },
        );
    }
    let mut text = Vec::new();
    if let Some(own) = parts_of(argument, root)
        .iter()
        .take_while(|part| part.get("$ref").is_some() || part.get("description").is_some())
        .find_map(|part| part.get("description").and_then(Value::as_str))
        .map(|own| cut(&without_references(own), MAX_OWN_DESCRIPTION))
        .filter(|own| !own.is_empty())
    {
        text.push(own);
    }
    text.extend(contents(argument, root));
    text.push(sentence(tool, pointer));
    out.insert("description".into(), json!(text.join(" ")));
    Value::Object(out)
}

/// `text` without the brackets that name our own documents (`(kn-dev spec p5/20 C1)`): they say
/// nothing to an agent.
fn without_references(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('(') {
        let Some(length) = rest[start..].find(')') else {
            break;
        };
        let inside = &rest[start + 1..start + length];
        let ours = inside.starts_with("kn-dev spec ") || inside.starts_with("spec p");
        let end = start + length + 1;
        if ours {
            out.push_str(rest[..start].trim_end());
        } else {
            out.push_str(&rest[..end]);
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// [`without_references`] on every description below `node`.
fn tidy(node: &mut Value) {
    match node {
        Value::Object(members) => {
            for (key, value) in members.iter_mut() {
                match value {
                    Value::String(text) if key == "description" && text.contains('(') => {
                        *text = without_references(text);
                    }
                    other => tidy(other),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(tidy),
        _ => {}
    }
}

// ---------------------------------------------------------------------------------------------
// The listed form (R1, R7)
// ---------------------------------------------------------------------------------------------

/// A copy of `node` with its references opened, `None` when it is recursive or larger than what is
/// left of `budget` (bytes, counted low).
fn copied<'a>(
    node: &'a Value,
    root: &'a Value,
    budget: &mut usize,
    open: &mut Vec<&'a str>,
) -> Option<Value> {
    let mut spend = |bytes: usize| {
        *budget = budget.checked_sub(bytes)?;
        Some(())
    };
    match node {
        Value::Object(members) => {
            let mut out = Map::new();
            if let Some(reference) = members.get("$ref").and_then(Value::as_str) {
                if open.contains(&reference) {
                    return None;
                }
                open.push(reference);
                let inlined = copied(target(node, root)?, root, budget, open);
                open.pop();
                if let Value::Object(inlined) = inlined? {
                    out = inlined;
                }
            }
            for (key, value) in members {
                if key == "$ref" {
                    continue;
                }
                *budget = budget.checked_sub(key.len() + 3)?;
                let value = copied(value, root, budget, open)?;
                match out.get_mut(key) {
                    Some(own) if key == "properties" => merge(own, &value, true),
                    _ => {
                        out.insert(key.clone(), value);
                    }
                }
            }
            Some(Value::Object(out))
        }
        Value::Array(items) => {
            spend(2)?;
            items
                .iter()
                .map(|item| copied(item, root, budget, open))
                .collect::<Option<Vec<Value>>>()
                .map(Value::Array)
        }
        Value::String(text) => {
            spend(text.len() + 2)?;
            Some(node.clone())
        }
        other => {
            spend(1)?;
            Some(other.clone())
        }
    }
}

/// `node` with every reference opened, `None` when it is recursive.
pub fn copied_whole(node: &Value, defs: &Map<String, Value>) -> Option<Value> {
    let root = json!({"$defs": defs});
    copied(node, &root, &mut usize::MAX.clone(), &mut Vec::new())
}

/// `argument` as a list shows it: copied out of `$defs` within `limit`, else short.
fn listed_argument(
    tool: &str,
    pointer: &str,
    argument: &Value,
    root: &Value,
    limit: usize,
) -> Value {
    let mut budget = limit;
    match copied(argument, root, &mut budget, &mut Vec::new()) {
        Some(mut copy) => {
            tidy(&mut copy);
            copy
        }
        None => short(tool, pointer, argument, root),
    }
}

fn listed_input(root: &Value, tool: &str, limit: usize, body: bool) -> Value {
    let mut out = Map::new();
    for (key, value) in root.as_object().into_iter().flatten() {
        if key == "$defs" || TOP_LEVEL_COMBINATORS.contains(&key.as_str()) {
            continue;
        }
        if key != "properties" {
            out.insert(key.clone(), value.clone());
            continue;
        }
        let mut properties = Map::new();
        for (name, argument) in value.as_object().into_iter().flatten() {
            let pointer = format!("/{}", escape(name));
            let listed = if body && name == "attributes" && named_members(argument) {
                listed_attributes(tool, argument, root, limit)
            } else {
                listed_argument(tool, &pointer, argument, root, limit)
            };
            properties.insert(name.clone(), listed);
        }
        out.insert(key.clone(), Value::Object(properties));
    }
    Value::Object(out)
}

fn named_members(argument: &Value) -> bool {
    argument
        .get("properties")
        .and_then(Value::as_object)
        .is_some_and(|members| !members.is_empty())
}

/// `attributes` with each member listed on its own. Its other keywords (a rule between members)
/// are kept when they are small; `describe_tool` has them all.
fn listed_attributes(tool: &str, attributes: &Value, root: &Value, limit: usize) -> Value {
    let mut out = Map::new();
    for (key, value) in attributes.as_object().into_iter().flatten() {
        if key == "properties" {
            let mut members = Map::new();
            for (name, member) in value.as_object().into_iter().flatten() {
                let pointer = format!("/attributes/{}", escape(name));
                members.insert(
                    name.clone(),
                    listed_argument(tool, &pointer, member, root, limit),
                );
            }
            out.insert(key.clone(), Value::Object(members));
        } else if let Some(mut copy) = copied(value, root, &mut (limit / 8), &mut Vec::new()) {
            if let (Value::String(text), "description") = (&mut copy, key.as_str()) {
                *text = without_references(text);
            }
            tidy(&mut copy);
            out.insert(key.clone(), copy);
        }
    }
    Value::Object(out)
}

/// The size of `value` as compact JSON in UTF-8.
pub fn size_of(value: &Value) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len())
}

/// The pointers, below the arguments, of the arguments R1 may shorten.
fn candidates(input: &Value, body: bool) -> Vec<String> {
    let mut out = Vec::new();
    let properties = input.get("properties").and_then(Value::as_object);
    for (name, argument) in properties.into_iter().flatten() {
        if body && name == "attributes" && named_members(argument) {
            for member in argument["properties"]
                .as_object()
                .into_iter()
                .flat_map(Map::keys)
            {
                out.push(format!("/attributes/{}", escape(member)));
            }
        } else {
            out.push(format!("/{}", escape(name)));
        }
    }
    out
}

/// Where the argument at `pointer` is in a listed tool's `inputSchema`.
fn place(pointer: &str) -> String {
    pointer.split('/').skip(1).fold(String::new(), |at, token| {
        format!("{at}/properties/{token}")
    })
}

/// Listed `tool` within `limit` bytes (R1): while it is larger, its largest argument whose short
/// form is smaller is made short, ties by pointer. `body`: the members of `attributes` are the
/// arguments, not `attributes`.
#[must_use]
pub fn fit(mut tool: Value, limit: usize, body: bool) -> Value {
    let mut size = size_of(&tool);
    if size <= limit {
        return tool;
    }
    let name = tool
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let Some(input) = tool.get_mut("inputSchema") else {
        return tool;
    };
    let mut arguments: Vec<(usize, String)> = candidates(input, body)
        .into_iter()
        .filter_map(|pointer| {
            let argument = input.pointer(&place(&pointer))?;
            (!is_short(argument)).then(|| (size_of(argument), pointer))
        })
        .collect();
    arguments.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    for (was, pointer) in arguments {
        if size <= limit {
            break;
        }
        let Some(argument) = input.pointer_mut(&place(&pointer)) else {
            continue;
        };
        let small = short(&name, &pointer, argument, argument);
        let is = size_of(&small);
        if is < was {
            *argument = small;
            size -= was - is;
        }
    }
    tool
}

/// The pointers of the short arguments of listed `tool`.
fn shorts(tool: &Value) -> Vec<String> {
    let Some(input) = tool.get("inputSchema") else {
        return Vec::new();
    };
    let mut all = candidates(input, true);
    all.extend(candidates(input, false));
    all.retain(|pointer| input.pointer(&place(pointer)).is_some_and(is_short));
    all.sort();
    all.dedup();
    all
}

// ---------------------------------------------------------------------------------------------
// The errors of a refused argument (R8)
// ---------------------------------------------------------------------------------------------

/// A problem of the arguments: its pointer and what is wrong.
pub type Problem = (String, String);

fn uncompiled() -> Problem {
    (
        String::new(),
        "the tool's input schema cannot be compiled".into(),
    )
}

/// The problems of `arguments` against `schema`, compiled for this call.
pub fn problems(schema: &Value, arguments: &Value) -> Vec<Problem> {
    match compile(schema) {
        Some(validator) => found(&validator, schema, arguments),
        None => vec![uncompiled()],
    }
}

fn found(validator: &Validator, root: &Value, arguments: &Value) -> Vec<Problem> {
    let mut out = Vec::new();
    for error in validator.iter_errors(arguments) {
        if out.len() >= MAX_ERRORS {
            break;
        }
        say(&error, root, &mut out, 0);
    }
    out.truncate(MAX_ERRORS);
    out
}

/// The branch of a union that says what is wrong.
enum Pick {
    /// The branch the value names, by its place.
    Branch(usize),
    /// The value names none: the member that tells the branches apart, and what it may be.
    Member(String, Vec<Value>),
    /// The branches cannot be told apart.
    Unknown,
}

fn say(error: &ValidationError<'_>, root: &Value, out: &mut Vec<Problem>, depth: usize) {
    let at = error.instance_path().as_str().to_owned();
    if let ValidationErrorKind::AnyOf { context } | ValidationErrorKind::OneOfNotValid { context } =
        error.kind()
        && depth <= MAX_NESTING
    {
        let branches = root
            .pointer(error.schema_path().as_str())
            .and_then(Value::as_array)
            .filter(|branches| branches.len() == context.len());
        match branches.map(|branches| pick(branches, root, error.instance())) {
            Some(Pick::Branch(index)) if !context[index].is_empty() => {
                for error in &context[index] {
                    say(error, root, out, depth + 1);
                }
                return;
            }
            Some(Pick::Member(member, values)) => {
                let values: Vec<String> = values
                    .iter()
                    .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
                    .collect();
                push(
                    out,
                    format!("{at}/{}", escape(&member)),
                    format!("{member} is one of: {}", joined(&values, MAX_DETAIL - 80)),
                );
                return;
            }
            _ => {}
        }
    }
    let detail = if size_of(error.instance()) > MAX_QUOTED_VALUE {
        error.masked_with("the value").to_string()
    } else {
        error.to_string()
    };
    push(out, at, detail);
}

fn push(out: &mut Vec<Problem>, pointer: String, detail: String) {
    let problem = (pointer, cut(&detail, MAX_DETAIL));
    if !out.contains(&problem) {
        out.push(problem);
    }
}

fn pick(branches: &[Value], root: &Value, value: &Value) -> Pick {
    let kind = type_name(value);
    let admits: Vec<usize> = branches
        .iter()
        .enumerate()
        .filter(|(_, branch)| {
            types_of(branch, root, 0).is_none_or(|types| {
                types.contains(kind) || kind == "integer" && types.contains("number")
            })
        })
        .map(|(index, _)| index)
        .collect();
    if let [one] = admits.as_slice() {
        // A constant alone would hide the other branches: `"2"` where a number or `current` goes.
        let branch = target(&branches[*one], root).unwrap_or(&branches[*one]);
        return if branch.get("const").is_some() {
            Pick::Unknown
        } else {
            Pick::Branch(*one)
        };
    }
    let Some(members) = value.as_object() else {
        return Pick::Unknown;
    };
    let constants: Vec<BTreeMap<String, Vec<Value>>> = admits
        .iter()
        .map(|index| constants(&branches[*index], root, 0))
        .collect();
    let Some(first) = constants.first() else {
        return Pick::Unknown;
    };
    // The member every branch fixes to values no other branch has.
    let telling = first.keys().find(|name| {
        let mut seen: Vec<&Value> = Vec::new();
        constants.iter().all(|branch| {
            branch.get(*name).is_some_and(|values| {
                let apart = values.iter().all(|value| !seen.contains(&value));
                seen.extend(values);
                apart
            })
        })
    });
    let Some(name) = telling else {
        return Pick::Unknown;
    };
    if let Some(given) = members.get(name)
        && let Some(place) = constants.iter().position(|b| b[name].contains(given))
    {
        return Pick::Branch(admits[place]);
    }
    Pick::Member(
        name.clone(),
        constants.iter().flat_map(|b| b[name].clone()).collect(),
    )
}

/// The members `node` fixes to a constant (or a short enum), through its reference and its
/// combinators: a member of a union counts when each branch fixes it.
fn constants(node: &Value, root: &Value, depth: usize) -> BTreeMap<String, Vec<Value>> {
    let mut out: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    if depth > MAX_NESTING {
        return out;
    }
    for (name, member) in node
        .get("properties")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let member = target(member, root).unwrap_or(member);
        if let Some(value) = member.get("const") {
            out.insert(name.clone(), vec![value.clone()]);
        } else if let Some(Value::Array(values)) = member.get("enum") {
            out.insert(name.clone(), values.clone());
        }
    }
    let mut join = |found: BTreeMap<String, Vec<Value>>| {
        for (name, values) in found {
            out.entry(name).or_insert(values);
        }
    };
    if let Some(target) = target(node, root) {
        join(constants(target, root, depth + 1));
    }
    for branch in node
        .get("allOf")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        join(constants(branch, root, depth + 1));
    }
    for keyword in ["oneOf", "anyOf"] {
        let Some(branches) = node.get(keyword).and_then(Value::as_array) else {
            continue;
        };
        let each: Vec<_> = branches
            .iter()
            .map(|branch| constants(branch, root, depth + 1))
            .collect();
        let Some((first, rest)) = each.split_first() else {
            continue;
        };
        let mut every = BTreeMap::new();
        for (name, values) in first {
            if rest.iter().all(|branch| branch.contains_key(name)) {
                let mut all = values.clone();
                for branch in rest {
                    all.extend(branch[name].iter().filter(|v| !values.contains(v)).cloned());
                }
                every.insert(name.clone(), all);
            }
        }
        join(every);
    }
    out
}

/// `errors` within [`MAX_ERRORS`] and [`MAX_ERROR_BYTES`], the first kept whatever its size.
pub(crate) fn bounded(errors: Vec<Value>) -> Vec<Value> {
    // Room for the result around them and for `meta.describe`.
    let mut left = MAX_ERROR_BYTES - 512;
    errors
        .into_iter()
        .take(MAX_ERRORS)
        .enumerate()
        .map_while(|(index, error)| {
            let size = size_of(&error) + 1;
            left = match left.checked_sub(size) {
                Some(left) => left,
                None if index == 0 => 0,
                None => return None,
            };
            Some(error)
        })
        .collect()
}

/// The tool error of `problems` (R8): one `INVALID_ARGUMENT` each. `None` without a problem.
pub(crate) fn refusal(problems: Vec<Problem>) -> Option<ToolResult> {
    if problems.is_empty() {
        return None;
    }
    let errors = problems
        .into_iter()
        .map(|(pointer, detail)| {
            json!({
                "status": "400",
                "code": INVALID_ARGUMENT,
                "detail": detail,
                "source": {"pointer": pointer},
            })
        })
        .collect();
    Some(ToolResult::error(
        StatusCode::BAD_REQUEST,
        bounded(errors),
        ToolOutcome::ToolError,
    ))
}

/// The errors of `result` when kn-mcp itself refused an argument.
fn argument_errors(result: &mut ToolResult) -> Option<&mut Vec<Value>> {
    if !result.is_error || result.outcome != ToolOutcome::ToolError {
        return None;
    }
    let view =
        result.structured.get("code").and_then(Value::as_str) == Some(crate::view::VIEW_INVALID);
    let errors = result.structured.get_mut("errors")?.as_array_mut()?;
    let ours = view
        || errors
            .iter()
            .all(|e| e.get("code").and_then(Value::as_str) == Some(INVALID_ARGUMENT));
    ours.then_some(errors)
}

/// Whether `result` refuses an argument that [`point_at_describe_tool`] may have to explain.
pub fn refuses_an_argument(result: &mut ToolResult) -> bool {
    argument_errors(result).is_some()
}

/// R8: when a problem of `result` lies under an argument that listed `tool` shows short, its first
/// error says which `describe_tool` call answers the schema.
pub fn point_at_describe_tool(result: &mut ToolResult, tool: &Value) {
    let shorts = shorts(tool);
    let Some(errors) = argument_errors(result) else {
        return;
    };
    let under = errors.iter().find_map(|error| {
        let pointer = error.pointer("/source/pointer")?.as_str()?;
        shorts.iter().find(|short| {
            pointer == short.as_str()
                || pointer
                    .strip_prefix(short.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    });
    let (Some(argument), Some(name)) = (under, tool.get("name")) else {
        return;
    };
    let describe = json!({"tool": name, "argument": argument});
    if let Some(first) = errors.first_mut().and_then(Value::as_object_mut) {
        let meta = first.entry("meta").or_insert_with(|| json!({}));
        meta["describe"] = describe;
    }
}

// ---------------------------------------------------------------------------------------------
// describe_tool (R3, R4)
// ---------------------------------------------------------------------------------------------

/// `describe_tool`'s input schema.
pub fn input() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "tool": {"type": "string", "minLength": 1, "maxLength": 200,
                "description": "The tool's name, as this server lists it."},
            "argument": {"type": "string", "maxLength": 1000, "pattern": "^(/[^/]+)+$",
                "description": "A JSON pointer below the arguments, to read one part: /attributes/filters. Leave it out for the whole schema."}
        },
        "required": ["tool"]
    })
}

/// `tools/list`'s `describe_tool`: always listed (R3).
pub fn tool() -> Value {
    json!({
        "name": DESCRIBE_TOOL,
        "title": "Describe a tool",
        "description": "Answers the whole input schema of one of this server's tools, with each shared definition once under $defs. A large argument is listed in a short form that says to read it here: do so before you write it. With argument, only that part.",
        "inputSchema": input(),
        "annotations": {"readOnlyHint": true, "openWorldHint": false},
    })
}

/// The schemas `node` has for `token`: a member of an object, an item of an array, a value of a
/// map, in any branch.
fn step<'a>(node: &'a Value, token: &str, root: &'a Value) -> Vec<&'a Value> {
    let parts = parts_of(node, root);
    let mut found: Vec<&Value> = Vec::new();
    let mut add = |schema: Option<&'a Value>| {
        if let Some(schema) = schema.filter(|s| s.is_object())
            && !found.contains(&schema)
        {
            found.push(schema);
        }
    };
    for part in &parts {
        add(part.get("properties").and_then(|p| p.get(token)));
    }
    let item = token == "*" || token == "-" || token.bytes().all(|b| b.is_ascii_digit());
    if item {
        for part in &parts {
            add(part.get("items"));
        }
    }
    if found.is_empty() {
        for part in &parts {
            if let Some(schemas) = part.get("patternProperties").and_then(Value::as_object) {
                for schema in schemas.values() {
                    if !found.contains(&schema) {
                        found.push(schema);
                    }
                }
            }
            if let Some(schema) = part
                .get("additionalProperties")
                .filter(|schema| schema.is_object())
                && !found.contains(&schema)
            {
                found.push(schema);
            }
        }
    }
    found
}

/// The part of `whole` that `argument` names, with the `$defs` it reaches.
///
/// # Errors
/// `INVALID_ARGUMENT` at `/argument`, with the names one level up.
#[allow(clippy::result_large_err)]
fn part(whole: &Value, argument: &str) -> Result<Value, ToolResult> {
    let mut at = String::new();
    let mut node = whole.clone();
    let empty = Map::new();
    let defs = whole
        .get("$defs")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    for token in argument.split('/').skip(1) {
        let token = token.replace("~1", "/").replace("~0", "~");
        let next = match step(&node, &token, whole).as_slice() {
            [] => {
                let names = member_names(&node, whole);
                let parent = if at.is_empty() { "the arguments" } else { &at };
                let has = if names.is_empty() {
                    format!("{parent} names no members")
                } else {
                    format!("{parent}: {}", joined(&names, MAX_DETAIL))
                };
                return Err(invalid(
                    "/argument",
                    format!("No argument {argument}. {has}"),
                ));
            }
            [one] => opened(one, defs),
            some => json!({"anyOf": some}),
        };
        at = format!("{at}/{}", escape(&token));
        node = next;
    }
    Ok(with_defs(node, defs))
}

/// R3's answer: `{tool, argument?, schema}`, `schema` the one a call of `tool` is checked against.
///
/// # Errors
/// The tool error of an `argument` that names nothing (R4).
#[allow(clippy::result_large_err)]
pub fn answer(tool: &str, checked: &Checked, argument: Option<&str>) -> Result<Value, ToolResult> {
    let whole = checked.whole();
    Ok(match argument {
        None => json!({"tool": tool, "schema": whole}),
        Some(argument) => {
            json!({"tool": tool, "argument": argument, "schema": part(&whole, argument)?})
        }
    })
}

/// The refusal of a `tool` this caller's list has not, and of a name that does not exist (R4).
pub(crate) fn not_listed(tool: &str) -> ToolResult {
    invalid(
        "/tool",
        format!(
            "{} is no tool of this server's list for you",
            cut(tool, 200)
        ),
    )
}

#[cfg(test)]
#[path = "describe_tests.rs"]
mod tests;
