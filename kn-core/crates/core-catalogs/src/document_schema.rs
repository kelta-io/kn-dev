//! A JSON Schema 2020-12 validator for the schemas kn generates and embeds (spec p2/08): the
//! walker's branch choice (`anyOf`, `oneOf`, `if`), the meta-schema check (P14) and the tests.
//! It covers the keywords those schemas use; `format` and the `x-kn-` annotations never change
//! what validates. An unknown `$ref` fails the instance.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value};

/// One failing keyword: where in the instance, and which keyword.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// A JSON pointer into the instance.
    pub path: String,
    /// The keyword that failed (`type`, `required`, `$ref`, …).
    pub keyword: String,
}

type Patterns = BTreeMap<String, Option<Arc<fancy_regex::Regex>>>;

/// The schema resources a validation resolves `$ref`s against: a root document and every
/// embedded resource (`$defs` entries with their own `$id`), by `$id`.
#[derive(Clone, Debug, Default)]
pub struct Resources {
    by_id: BTreeMap<String, Arc<Value>>,
    // Local to this schema-resource set, never a process-wide metadata/config cache.
    patterns: Arc<Mutex<Patterns>>,
}

impl Resources {
    /// The resources of `documents` and of every subschema with an `$id` inside them.
    pub fn new<'a>(documents: impl IntoIterator<Item = &'a Value>) -> Self {
        let mut resources = Self::default();
        for document in documents {
            resources.add(document);
        }
        resources
    }

    /// Adds `document` and its embedded resources.
    pub fn add(&mut self, document: &Value) {
        // A walk may attach a tenant-specific schema. Keep its resources and newly compiled
        // patterns local to that walk rather than extending the prepared base's cache.
        if Arc::strong_count(&self.patterns) > 1 {
            let patterns = self
                .patterns
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            self.patterns = Arc::new(Mutex::new(patterns));
        }
        collect(document, &mut self.by_id);
    }

    /// The resource `id`.
    pub fn get(&self, id: &str) -> Option<&Value> {
        self.by_id.get(id).map(AsRef::as_ref)
    }

    /// The subschema a `$ref` names, from a schema whose base is `base`: (its base, the schema).
    pub fn resolve<'a>(&'a self, base: &str, reference: &str) -> Option<(String, &'a Value)> {
        let (target, document) = self.document(base, reference)?;
        Some((target, referenced(document, reference)?))
    }

    /// The document a `$ref` points into, shared, and its base: for a walk that adds resources
    /// while it holds the subschema ([`referenced`]), without copying either.
    pub fn resolve_document(&self, base: &str, reference: &str) -> Option<(String, Arc<Value>)> {
        let (target, document) = self.document(base, reference)?;
        Some((target, Arc::clone(document)))
    }

    fn document(&self, base: &str, reference: &str) -> Option<(String, &Arc<Value>)> {
        let uri = reference.split_once('#').map_or(reference, |(uri, _)| uri);
        let target = if uri.is_empty() { base } else { uri };
        Some((target.to_owned(), self.by_id.get(target)?))
    }
}

/// The subschema of `document` that the fragment of `reference` names.
pub fn referenced<'a>(document: &'a Value, reference: &str) -> Option<&'a Value> {
    let fragment = reference.split_once('#').map_or("", |(_, fragment)| fragment);
    let mut node = document;
    for segment in fragment.split('/').skip(1) {
        let segment = segment.replace("~1", "/").replace("~0", "~");
        node = match node {
            Value::Object(map) => map.get(&segment)?,
            Value::Array(items) => items.get(segment.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(node)
}

fn collect(node: &Value, by_id: &mut BTreeMap<String, Arc<Value>>) {
    match node {
        Value::Object(map) => {
            if let Some(Value::String(id)) = map.get("$id") {
                by_id.entry(id.clone()).or_insert_with(|| Arc::new(node.clone()));
            }
            for (key, child) in map {
                // `enum`, `const`, `default` and `examples` hold instances, not schemas.
                if !matches!(key.as_str(), "enum" | "const" | "default" | "examples") {
                    collect(child, by_id);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|i| collect(i, by_id)),
        _ => {}
    }
}

/// Escapes one JSON pointer segment.
pub fn escape(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

/// Whether `value` is valid against `schema` (base URI `base`).
pub fn is_valid(resources: &Resources, base: &str, schema: &Value, value: &Value) -> bool {
    let mut failures = Vec::new();
    check(resources, base, schema, value, "", &mut failures, true);
    failures.is_empty()
}

/// Every failing keyword of `value` against `schema` (base URI `base`).
pub fn validate(resources: &Resources, base: &str, schema: &Value, value: &Value) -> Vec<Failure> {
    let mut failures = Vec::new();
    check(resources, base, schema, value, "", &mut failures, false);
    failures
}

fn fail(failures: &mut Vec<Failure>, path: &str, keyword: &str) {
    failures.push(Failure {
        path: path.to_owned(),
        keyword: keyword.to_owned(),
    });
}

fn type_matches(name: &str, value: &Value) -> bool {
    match name {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.as_f64().is_some_and(|n| n.fract() == 0.0) && value.is_number(),
        _ => false,
    }
}

/// JSON equality with numbers compared by value (`1` equals `1.0`).
fn equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(a, b)| equal(a, b)),
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| equal(v, w)))
        }
        _ => a == b,
    }
}

fn pattern_matches(resources: &Resources, pattern: &str, text: &str) -> bool {
    // A descriptor/catalog validates many values against the same schema patterns. Compile
    // each expression (including an invalid one) once; matching does not hold the cache lock.
    let regex = {
        let mut patterns = resources
            .patterns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        patterns
            .entry(pattern.to_owned())
            .or_insert_with(|| fancy_regex::Regex::new(pattern).ok().map(Arc::new))
            .clone()
    };
    regex.is_some_and(|regex| regex.is_match(text).unwrap_or(false))
}

#[allow(clippy::too_many_lines)]
fn check(
    resources: &Resources,
    base: &str,
    schema: &Value,
    value: &Value,
    path: &str,
    failures: &mut Vec<Failure>,
    stop_early: bool,
) {
    let schema = match schema {
        Value::Bool(true) => return,
        Value::Bool(false) => return fail(failures, path, "false"),
        Value::Object(map) => map,
        _ => return,
    };
    let base_owned;
    let base = match schema.get("$id").and_then(Value::as_str) {
        Some(id) => {
            base_owned = id.to_owned();
            base_owned.as_str()
        }
        None => base,
    };
    let before = failures.len();
    let done = |failures: &Vec<Failure>| stop_early && failures.len() > before;
    let sub = |failures: &mut Vec<Failure>, schema: &Value, value: &Value, path: &str| {
        check(resources, base, schema, value, path, failures, stop_early);
    };
    let passes = |schema: &Value, value: &Value| {
        let mut f = Vec::new();
        check(resources, base, schema, value, "", &mut f, true);
        f.is_empty()
    };

    if let Some(Value::String(reference)) = schema.get("$ref") {
        match resources.resolve(base, reference) {
            Some((target_base, target)) => {
                check(resources, &target_base, target, value, path, failures, stop_early);
            }
            None => fail(failures, path, "$ref"),
        }
        if done(failures) {
            return;
        }
    }
    match schema.get("type") {
        Some(Value::String(t)) if !type_matches(t, value) => fail(failures, path, "type"),
        Some(Value::Array(ts)) if !ts.iter().filter_map(Value::as_str).any(|t| type_matches(t, value)) => {
            fail(failures, path, "type");
        }
        _ => {}
    }
    if let Some(Value::Array(values)) = schema.get("enum")
        && !values.iter().any(|v| equal(v, value))
    {
        fail(failures, path, "enum");
    }
    if let Some(expected) = schema.get("const")
        && !equal(expected, value)
    {
        fail(failures, path, "const");
    }
    if done(failures) {
        return;
    }
    if let Value::String(text) = value {
        let length = text.chars().count() as u64;
        if schema
            .get("minLength")
            .and_then(Value::as_u64)
            .is_some_and(|m| length < m)
        {
            fail(failures, path, "minLength");
        }
        if schema
            .get("maxLength")
            .and_then(Value::as_u64)
            .is_some_and(|m| length > m)
        {
            fail(failures, path, "maxLength");
        }
        if let Some(Value::String(pattern)) = schema.get("pattern")
            && !pattern_matches(resources, pattern, text)
        {
            fail(failures, path, "pattern");
        }
    }
    if let Some(n) = value.as_f64() {
        let bound = |k: &str| schema.get(k).and_then(Value::as_f64);
        if bound("minimum").is_some_and(|m| n < m) {
            fail(failures, path, "minimum");
        }
        if bound("maximum").is_some_and(|m| n > m) {
            fail(failures, path, "maximum");
        }
        if bound("exclusiveMinimum").is_some_and(|m| n <= m) {
            fail(failures, path, "exclusiveMinimum");
        }
        if bound("exclusiveMaximum").is_some_and(|m| n >= m) {
            fail(failures, path, "exclusiveMaximum");
        }
    }
    if let Value::Object(object) = value {
        object_keywords(resources, base, schema, object, path, failures, stop_early);
    }
    if let Value::Array(items) = value {
        let count = items.len() as u64;
        if schema
            .get("minItems")
            .and_then(Value::as_u64)
            .is_some_and(|m| count < m)
        {
            fail(failures, path, "minItems");
        }
        if schema
            .get("maxItems")
            .and_then(Value::as_u64)
            .is_some_and(|m| count > m)
        {
            fail(failures, path, "maxItems");
        }
        if schema.get("uniqueItems") == Some(&Value::Bool(true)) {
            let duplicate = items
                .iter()
                .enumerate()
                .any(|(i, a)| items[i + 1..].iter().any(|b| equal(a, b)));
            if duplicate {
                fail(failures, path, "uniqueItems");
            }
        }
        let prefix = schema.get("prefixItems").and_then(Value::as_array);
        let prefix_len = prefix.map_or(0, Vec::len);
        for (i, item) in items.iter().enumerate() {
            let at = format!("{path}/{i}");
            match prefix.and_then(|p| p.get(i)) {
                Some(s) => sub(failures, s, item, &at),
                None if i >= prefix_len => {
                    if let Some(s) = schema.get("items") {
                        sub(failures, s, item, &at);
                    }
                }
                None => {}
            }
        }
    }
    if done(failures) {
        return;
    }
    if let Some(Value::Array(all)) = schema.get("allOf") {
        for s in all {
            sub(failures, s, value, path);
        }
    }
    if let Some(Value::Array(any)) = schema.get("anyOf")
        && !any.iter().any(|s| passes(s, value))
    {
        fail(failures, path, "anyOf");
    }
    if let Some(Value::Array(one)) = schema.get("oneOf")
        && one.iter().filter(|s| passes(s, value)).count() != 1
    {
        fail(failures, path, "oneOf");
    }
    if let Some(not) = schema.get("not")
        && passes(not, value)
    {
        fail(failures, path, "not");
    }
    if let Some(condition) = schema.get("if") {
        if passes(condition, value) {
            if let Some(then) = schema.get("then") {
                sub(failures, then, value, path);
            }
        } else if let Some(otherwise) = schema.get("else") {
            sub(failures, otherwise, value, path);
        }
    }
}

fn object_keywords(
    resources: &Resources,
    base: &str,
    schema: &Map<String, Value>,
    object: &Map<String, Value>,
    path: &str,
    failures: &mut Vec<Failure>,
    stop_early: bool,
) {
    let sub = |failures: &mut Vec<Failure>, schema: &Value, value: &Value, path: &str| {
        check(resources, base, schema, value, path, failures, stop_early);
    };
    if let Some(Value::Array(required)) = schema.get("required") {
        for name in required.iter().filter_map(Value::as_str) {
            if !object.contains_key(name) {
                fail(failures, &format!("{path}/{}", escape(name)), "required");
            }
        }
    }
    if let Some(Value::Object(dependent)) = schema.get("dependentRequired") {
        for (name, needs) in dependent {
            if object.contains_key(name) {
                for need in needs.as_array().into_iter().flatten().filter_map(Value::as_str) {
                    if !object.contains_key(need) {
                        fail(failures, &format!("{path}/{}", escape(need)), "dependentRequired");
                    }
                }
            }
        }
    }
    let count = object.len() as u64;
    if schema
        .get("minProperties")
        .and_then(Value::as_u64)
        .is_some_and(|m| count < m)
    {
        fail(failures, path, "minProperties");
    }
    if schema
        .get("maxProperties")
        .and_then(Value::as_u64)
        .is_some_and(|m| count > m)
    {
        fail(failures, path, "maxProperties");
    }
    let properties = schema.get("properties").and_then(Value::as_object);
    let patterns = schema.get("patternProperties").and_then(Value::as_object);
    for (name, child) in object {
        let at = format!("{path}/{}", escape(name));
        if let Some(names) = schema.get("propertyNames") {
            sub(failures, names, &Value::String(name.clone()), &at);
        }
        let mut matched = false;
        if let Some(s) = properties.and_then(|p| p.get(name)) {
            matched = true;
            sub(failures, s, child, &at);
        }
        for (pattern, s) in patterns.into_iter().flatten() {
            if pattern_matches(resources, pattern, name) {
                matched = true;
                sub(failures, s, child, &at);
            }
        }
        if !matched && let Some(additional) = schema.get("additionalProperties") {
            if additional == &Value::Bool(false) {
                fail(failures, &at, "additionalProperties");
            } else {
                sub(failures, additional, child, &at);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn keywords() {
        let schema = json!({
            "$id": "https://example.test/s.json",
            "type": "object", "required": ["a"], "additionalProperties": false,
            "properties": {
                "a": {"type": "string", "maxLength": 3, "pattern": "^[a-z]+$"},
                "b": {"$ref": "#/$defs/n"},
                "c": {"oneOf": [{"type": "string"}, {"type": "integer"}]},
                "d": {"if": {"const": 1}, "then": {"type": "integer"}, "else": {"type": "string"}}
            },
            "$defs": {"n": {"type": "integer", "minimum": 0, "maximum": 10}}
        });
        let resources = Resources::new([&schema]);
        let base = "https://example.test/s.json";
        assert!(is_valid(
            &resources,
            base,
            &schema,
            &json!({"a": "ab", "b": 3, "c": 1, "d": "x"})
        ));
        let failures = validate(&resources, base, &schema, &json!({"a": "ABCD", "b": 11, "x": 1}));
        let keywords: Vec<(&str, &str)> = failures.iter().map(|f| (f.path.as_str(), f.keyword.as_str())).collect();
        assert!(keywords.contains(&("/a", "maxLength")));
        assert!(keywords.contains(&("/a", "pattern")));
        assert!(keywords.contains(&("/b", "maximum")));
        assert!(keywords.contains(&("/x", "additionalProperties")));
        assert!(!is_valid(&resources, base, &schema, &json!({})));
        assert!(!is_valid(&resources, base, &schema, &json!({"a": "a", "c": true})));
    }

    #[test]
    fn repeated_patterns_keep_validation_semantics_across_resource_clones() {
        let schema = json!({
            "type": "object",
            "patternProperties": {"^item[0-9]+$": {"type": "string", "pattern": "^[a-z]+$"}},
            "additionalProperties": false
        });
        let resources = Resources::new([&schema]);
        let cloned = resources.clone();
        for current in [&resources, &cloned] {
            assert!(is_valid(current, "", &schema, &json!({"item1": "valid"})));
            assert!(!is_valid(current, "", &schema, &json!({"item2": "INVALID"})));
            assert!(!is_valid(current, "", &schema, &json!({"other": "valid"})));
            assert!(!is_valid(current, "", &json!({"pattern": "["}), &json!("value")));
        }
        let patterns = resources
            .patterns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(patterns.len(), 3, "one compiled result per distinct expression");
        assert!(
            patterns.get("[").is_some_and(Option::is_none),
            "invalid expressions stay invalid"
        );
    }

    #[test]
    fn attached_resources_do_not_leak_to_the_prepared_base() {
        let schema = json!({"$id": "urn:base", "type": "string", "pattern": "^base$"});
        let prepared = Resources::new([&schema]);
        assert!(is_valid(&prepared, "urn:base", &schema, &json!("base")));
        let mut walk = prepared.clone();
        let attached = json!({"$id": "urn:attached", "type": "string", "pattern": "^attached$"});
        walk.add(&attached);
        assert!(is_valid(&walk, "urn:attached", &attached, &json!("attached")));
        assert!(walk.get("urn:attached").is_some());
        assert!(prepared.get("urn:attached").is_none());
        assert_eq!(
            prepared
                .patterns
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len(),
            1
        );
    }
}
