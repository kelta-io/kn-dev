//! The JSON Schema subset of setting definitions (spec p1/04 → Definition contract), also the
//! `schema` type rule of a `field-types` entry (spec p2/05 D16): checking a schema, and validating a value against it with one violation per failing keyword
//! (C3). Every keyword maps to the constraint `code` the error envelope carries.

use std::net::{Ipv4Addr, Ipv6Addr};

use serde_json::{Map, Value};

/// The keywords a definition's schema may use, besides `x-kn-` annotations (Q11).
pub const ALLOWED_KEYWORDS: [&str; 24] = [
    "type",
    "enum",
    "const",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "multipleOf",
    "minLength",
    "maxLength",
    "pattern",
    "format",
    "items",
    "minItems",
    "maxItems",
    "uniqueItems",
    "properties",
    "maxProperties",
    "propertyNames",
    "required",
    "additionalProperties",
    "title",
    "description",
    "examples",
];

/// The formats a schema may name (`cidr` is a kn format).
pub const FORMATS: [&str; 6] = ["uri", "email", "hostname", "ipv4", "ipv6", "cidr"];

const TYPES: [&str; 7] = ["null", "boolean", "object", "array", "number", "string", "integer"];

/// The annotation that names a value check beyond JSON Schema (core-settings' `value` checks).
pub const CHECK_ANNOTATION: &str = "x-kn-check";

/// One failing keyword of a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// The instance location, a JSON pointer below the value (`""` for the value itself).
    pub path: String,
    /// The constraint: `type`, `nullable`, `enum`, `minValue`, `maxValue`, `minLength`,
    /// `maxLength`, `pattern`, `format`, `multipleOf`, `required`, `additionalProperties`,
    /// `minItems`, `maxItems`, `maxProperties`, `propertyNames`, `uniqueItems`, `maxBytes`.
    pub code: &'static str,
    /// What failed, for `detail`.
    pub message: String,
}

impl Violation {
    /// A violation at `path`.
    pub fn new(path: &str, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            path: path.to_owned(),
            code,
            message: message.into(),
        }
    }
}

/// The problems of `schema` as a definition schema: a keyword outside the subset, or a keyword
/// whose value is malformed. Each problem names its location (`schema/items/minimum: …`).
pub fn check_schema(schema: &Value, backtrack_limit: usize) -> Vec<String> {
    let mut problems = Vec::new();
    check_node(schema, "schema", backtrack_limit, &mut problems);
    problems
}

fn check_node(node: &Value, at: &str, backtrack_limit: usize, problems: &mut Vec<String>) {
    let Some(object) = node.as_object() else {
        problems.push(format!("{at}: a schema must be an object"));
        return;
    };
    for (keyword, value) in object {
        let here = format!("{at}/{keyword}");
        if keyword.starts_with("x-kn-") {
            continue;
        }
        if !ALLOWED_KEYWORDS.contains(&keyword.as_str()) {
            problems.push(format!("{here}: keyword {keyword} is not allowed (Q11)"));
            continue;
        }
        let problem = match keyword.as_str() {
            "type" => check_type(value),
            "enum" | "examples" => value
                .as_array()
                .filter(|a| keyword == "examples" || !a.is_empty())
                .map(|_| None)
                .unwrap_or_else(|| Some("must be a non-empty array".to_owned())),
            "minimum" | "maximum" | "exclusiveMinimum" | "exclusiveMaximum" => {
                (!value.is_number()).then(|| "must be a number".to_owned())
            }
            "multipleOf" => (!value.as_f64().is_some_and(|m| m > 0.0)).then(|| "must be a number above 0".to_owned()),
            "minLength" | "maxLength" | "minItems" | "maxItems" | "maxProperties" => {
                (value.as_u64().is_none()).then(|| "must be a non-negative integer".to_owned())
            }
            "pattern" => match value.as_str() {
                Some(source) => compile(source, backtrack_limit).err(),
                None => Some("must be a string".to_owned()),
            },
            "format" => (!value.as_str().is_some_and(|f| FORMATS.contains(&f)))
                .then(|| format!("must be one of {}", FORMATS.join(", "))),
            "items" => {
                check_node(value, &here, backtrack_limit, problems);
                None
            }
            "uniqueItems" => (!value.is_boolean()).then(|| "must be a boolean".to_owned()),
            "properties" => match value.as_object() {
                Some(properties) => {
                    for (name, schema) in properties {
                        check_node(schema, &format!("{here}/{name}"), backtrack_limit, problems);
                    }
                    None
                }
                None => Some("must be an object of schemas".to_owned()),
            },
            "propertyNames" => match value.as_object() {
                Some(names) if names.len() == 1 && names.contains_key("pattern") => {
                    match names.get("pattern").and_then(Value::as_str) {
                        Some(source) => compile(source, backtrack_limit).err(),
                        None => Some("pattern must be a string".to_owned()),
                    }
                }
                _ => Some("must be an object containing only a pattern".to_owned()),
            },
            "required" => check_names(value),
            "additionalProperties" => {
                if !value.is_boolean() {
                    check_node(value, &here, backtrack_limit, problems);
                }
                None
            }
            "title" | "description" => (!value.is_string()).then(|| "must be a string".to_owned()),
            _ => None,
        };
        if let Some(problem) = problem {
            problems.push(format!("{here}: {problem}"));
        }
    }
    for (low, high) in [
        ("minimum", "maximum"),
        ("minLength", "maxLength"),
        ("minItems", "maxItems"),
    ] {
        if let (Some(l), Some(h)) = (
            object.get(low).and_then(Value::as_f64),
            object.get(high).and_then(Value::as_f64),
        ) && l > h
        {
            problems.push(format!("{at}: {low} is above {high}"));
        }
    }
}

fn check_type(value: &Value) -> Option<String> {
    let names: Vec<&Value> = match value {
        Value::String(_) => vec![value],
        Value::Array(items) if !items.is_empty() => items.iter().collect(),
        _ => return Some("must be a type name or a non-empty array of them".to_owned()),
    };
    let mut seen = Vec::new();
    for name in names {
        match name.as_str() {
            Some(n) if TYPES.contains(&n) && !seen.contains(&n) => seen.push(n),
            Some(n) if seen.contains(&n) => return Some(format!("{n} is listed twice")),
            _ => return Some(format!("{name} is not a JSON Schema type")),
        }
    }
    None
}

fn check_names(value: &Value) -> Option<String> {
    let Some(items) = value.as_array() else {
        return Some("must be an array of member names".to_owned());
    };
    let mut seen = Vec::new();
    for item in items {
        match item.as_str() {
            Some(n) if !seen.contains(&n) => seen.push(n),
            _ => return Some("must hold distinct member names".to_owned()),
        }
    }
    None
}

fn compile(source: &str, backtrack_limit: usize) -> Result<fancy_regex::Regex, String> {
    fancy_regex::RegexBuilder::new(source)
        .backtrack_limit(backtrack_limit)
        .build()
        .map_err(|e| format!("pattern does not compile: {e}"))
}

/// Every failing keyword of `value` under `schema` (a schema [`check_schema`] accepts). A value
/// of the wrong type reports `type` (`nullable` for `null`) and no other keyword at that location.
pub fn validate(schema: &Value, value: &Value, backtrack_limit: usize) -> Vec<Violation> {
    let mut out = Vec::new();
    validate_at(schema, value, "", backtrack_limit, &mut out);
    out
}

fn validate_at(schema: &Value, value: &Value, path: &str, backtrack_limit: usize, out: &mut Vec<Violation>) {
    let Some(schema) = schema.as_object() else {
        return;
    };
    if let Some(types) = schema.get("type")
        && !type_matches(types, value)
    {
        let code = if value.is_null() { "nullable" } else { "type" };
        out.push(Violation::new(
            path,
            code,
            format!("must be of type {}", type_names(types)),
        ));
        return;
    }
    if let Some(allowed) = schema.get("enum").and_then(Value::as_array)
        && !allowed.iter().any(|a| json_eq(a, value))
    {
        out.push(Violation::new(path, "enum", "must be one of the allowed values"));
    }
    if let Some(constant) = schema.get("const")
        && !json_eq(constant, value)
    {
        out.push(Violation::new(path, "enum", format!("must be {constant}")));
    }
    match value {
        Value::Number(_) => numeric(schema, value, path, out),
        Value::String(s) => string(schema, s, path, backtrack_limit, out),
        Value::Array(items) => array(schema, items, path, backtrack_limit, out),
        Value::Object(members) => object(schema, members, path, backtrack_limit, out),
        Value::Null | Value::Bool(_) => {}
    }
}

fn type_matches(types: &Value, value: &Value) -> bool {
    let one = |name: &str| match name {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => is_integer(value),
        _ => false,
    };
    match types {
        Value::String(name) => one(name),
        Value::Array(names) => names.iter().filter_map(Value::as_str).any(one),
        _ => true,
    }
}

fn type_names(types: &Value) -> String {
    match types {
        Value::String(name) => name.clone(),
        Value::Array(names) => names.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" or "),
        _ => String::new(),
    }
}

fn is_integer(value: &Value) -> bool {
    match value {
        Value::Number(n) => n.is_i64() || n.is_u64() || n.as_f64().is_some_and(|f| f.is_finite() && f.fract() == 0.0),
        _ => false,
    }
}

/// JSON equality with numbers compared by value (`1` equals `1.0`).
fn json_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => match (x.as_i64(), y.as_i64()) {
            (Some(x), Some(y)) => x == y,
            _ => x.as_f64() == y.as_f64(),
        },
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(a, b)| json_eq(a, b)),
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| json_eq(v, w)))
        }
        _ => a == b,
    }
}

fn numeric(schema: &Map<String, Value>, value: &Value, path: &str, out: &mut Vec<Violation>) {
    let Some(v) = value.as_f64() else {
        return;
    };
    let bound = |k: &str| schema.get(k).and_then(Value::as_f64);
    if let Some(min) = bound("minimum")
        && v < min
    {
        out.push(Violation::new(path, "minValue", format!("must be at least {min}")));
    }
    if let Some(min) = bound("exclusiveMinimum")
        && v <= min
    {
        out.push(Violation::new(path, "minValue", format!("must be above {min}")));
    }
    if let Some(max) = bound("maximum")
        && v > max
    {
        out.push(Violation::new(path, "maxValue", format!("must be at most {max}")));
    }
    if let Some(max) = bound("exclusiveMaximum")
        && v >= max
    {
        out.push(Violation::new(path, "maxValue", format!("must be below {max}")));
    }
    if let Some(step) = schema.get("multipleOf") {
        let ok = match (value.as_i64(), step.as_i64()) {
            (Some(v), Some(m)) if m > 0 => v % m == 0,
            _ => step.as_f64().is_some_and(|m| {
                let q = v / m;
                (q - q.round()).abs() < 1e-9
            }),
        };
        if !ok {
            out.push(Violation::new(
                path,
                "multipleOf",
                format!("must be a multiple of {step}"),
            ));
        }
    }
}

fn string(schema: &Map<String, Value>, s: &str, path: &str, backtrack_limit: usize, out: &mut Vec<Violation>) {
    let length = s.chars().count() as u64;
    if let Some(min) = schema.get("minLength").and_then(Value::as_u64)
        && length < min
    {
        out.push(Violation::new(
            path,
            "minLength",
            format!("must be at least {min} characters"),
        ));
    }
    if let Some(max) = schema.get("maxLength").and_then(Value::as_u64)
        && length > max
    {
        out.push(Violation::new(
            path,
            "maxLength",
            format!("must be at most {max} characters"),
        ));
    }
    if let Some(source) = schema.get("pattern").and_then(Value::as_str) {
        // JSON Schema patterns are not anchored; a check that hits the backtrack limit fails.
        let matched = compile(source, backtrack_limit)
            .ok()
            .is_some_and(|regex| regex.is_match(s).unwrap_or(false));
        if !matched {
            out.push(Violation::new(path, "pattern", format!("must match {source}")));
        }
    }
    if let Some(format) = schema.get("format").and_then(Value::as_str)
        && !format_matches(format, s)
    {
        out.push(Violation::new(path, "format", format!("must be a valid {format}")));
    }
}

fn array(schema: &Map<String, Value>, items: &[Value], path: &str, backtrack_limit: usize, out: &mut Vec<Violation>) {
    let count = items.len() as u64;
    if let Some(min) = schema.get("minItems").and_then(Value::as_u64)
        && count < min
    {
        out.push(Violation::new(
            path,
            "minItems",
            format!("must have at least {min} items"),
        ));
    }
    if let Some(max) = schema.get("maxItems").and_then(Value::as_u64)
        && count > max
    {
        out.push(Violation::new(
            path,
            "maxItems",
            format!("must have at most {max} items"),
        ));
    }
    if schema.get("uniqueItems").and_then(Value::as_bool) == Some(true)
        && items
            .iter()
            .enumerate()
            .any(|(i, a)| items[i + 1..].iter().any(|b| json_eq(a, b)))
    {
        out.push(Violation::new(path, "uniqueItems", "must not repeat an item"));
    }
    if let Some(item_schema) = schema.get("items") {
        for (i, item) in items.iter().enumerate() {
            validate_at(item_schema, item, &format!("{path}/{i}"), backtrack_limit, out);
        }
    }
}

fn object(
    schema: &Map<String, Value>,
    members: &Map<String, Value>,
    path: &str,
    backtrack_limit: usize,
    out: &mut Vec<Violation>,
) {
    if let Some(max) = schema.get("maxProperties").and_then(Value::as_u64)
        && members.len() as u64 > max
    {
        out.push(Violation::new(
            path,
            "maxProperties",
            format!("must have at most {max} properties"),
        ));
    }
    // Compile once for the object. A malformed pattern or exhausted match budget fails closed.
    let name_pattern = schema.get("propertyNames").map(|names| {
        names
            .get("pattern")
            .and_then(Value::as_str)
            .and_then(|source| compile(source, backtrack_limit).ok())
    });
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for name in required.iter().filter_map(Value::as_str) {
            if !members.contains_key(name) {
                out.push(Violation::new(
                    &format!("{path}/{}", escape(name)),
                    "required",
                    format!("{name} is required"),
                ));
            }
        }
    }
    let properties = schema.get("properties").and_then(Value::as_object);
    for (name, member) in members {
        let at = format!("{path}/{}", escape(name));
        if let Some(pattern) = &name_pattern
            && !pattern
                .as_ref()
                .is_some_and(|pattern| pattern.is_match(name).unwrap_or(false))
        {
            out.push(Violation::new(
                &at,
                "propertyNames",
                "property name does not match the required pattern",
            ));
        }
        match properties.and_then(|p| p.get(name)) {
            Some(member_schema) => validate_at(member_schema, member, &at, backtrack_limit, out),
            None => match schema.get("additionalProperties") {
                Some(Value::Bool(false)) => out.push(Violation::new(
                    &at,
                    "additionalProperties",
                    format!("{name} is not allowed"),
                )),
                Some(extra @ Value::Object(_)) => validate_at(extra, member, &at, backtrack_limit, out),
                _ => {}
            },
        }
    }
}

/// A JSON pointer token (RFC 6901).
fn escape(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

/// Whether `s` is a valid `format`.
pub fn format_matches(format: &str, s: &str) -> bool {
    match format {
        "uri" => url::Url::parse(s).is_ok(),
        "email" => is_email(s),
        "hostname" => is_hostname(s),
        "ipv4" => s.parse::<Ipv4Addr>().is_ok(),
        "ipv6" => s.parse::<Ipv6Addr>().is_ok(),
        "cidr" => is_cidr(s),
        // Catalog schemas only (the audit `detailsSchema`s): a setting definition cannot name these.
        "date-time" => s.parse::<jiff::Timestamp>().is_ok(),
        "uuid" => uuid::Uuid::try_parse(s).is_ok(),
        _ => false,
    }
}

fn is_hostname(s: &str) -> bool {
    let s = s.strip_suffix('.').unwrap_or(s);
    !s.is_empty()
        && s.len() <= 253
        && s.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

fn is_email(s: &str) -> bool {
    match s.rsplit_once('@') {
        Some((local, domain)) => {
            !local.is_empty()
                && local.len() <= 64
                && !local.chars().any(|c| c.is_whitespace() || c == '@')
                && is_hostname(domain)
                && domain.contains('.')
        }
        None => false,
    }
}

fn is_cidr(s: &str) -> bool {
    let Some((address, prefix)) = s.split_once('/') else {
        return false;
    };
    let Ok(prefix) = prefix.parse::<u8>() else {
        return false;
    };
    if address.parse::<Ipv4Addr>().is_ok() {
        prefix <= 32
    } else {
        address.parse::<Ipv6Addr>().is_ok() && prefix <= 128
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    const LIMIT: usize = 1_000_000;

    fn codes(schema: Value, value: Value) -> Vec<(String, &'static str)> {
        validate(&schema, &value, LIMIT)
            .into_iter()
            .map(|v| (v.path, v.code))
            .collect()
    }

    /// C3: every keyword maps to its constraint code.
    #[test]
    fn keyword_to_constraint_map() {
        let one = |schema: Value, value: Value| codes(schema, value).into_iter().map(|(_, c)| c).collect::<Vec<_>>();
        assert_eq!(one(json!({"type": "integer"}), json!("abc")), ["type"]);
        assert_eq!(one(json!({"type": "integer"}), json!(null)), ["nullable"]);
        assert!(one(json!({"type": ["integer", "null"]}), json!(null)).is_empty());
        assert_eq!(one(json!({"enum": ["a", "b"]}), json!("c")), ["enum"]);
        assert_eq!(one(json!({"const": 3}), json!(4)), ["enum"]);
        assert_eq!(one(json!({"minimum": 10}), json!(5)), ["minValue"]);
        assert_eq!(one(json!({"exclusiveMinimum": 10}), json!(10)), ["minValue"]);
        assert_eq!(one(json!({"maximum": 10}), json!(11)), ["maxValue"]);
        assert_eq!(one(json!({"exclusiveMaximum": 10}), json!(10)), ["maxValue"]);
        assert_eq!(one(json!({"multipleOf": 5}), json!(12)), ["multipleOf"]);
        assert_eq!(one(json!({"minLength": 2}), json!("a")), ["minLength"]);
        assert_eq!(one(json!({"maxLength": 2}), json!("abc")), ["maxLength"]);
        assert_eq!(one(json!({"pattern": "^[a-z]+$"}), json!("A")), ["pattern"]);
        assert_eq!(one(json!({"format": "email"}), json!("nope")), ["format"]);
        assert_eq!(one(json!({"format": "date-time"}), json!("yesterday")), ["format"]);
        assert!(one(json!({"format": "date-time"}), json!("2026-11-02T12:00:00.123456Z")).is_empty());
        assert_eq!(one(json!({"format": "uuid"}), json!("nope")), ["format"]);
        assert!(one(json!({"format": "uuid"}), json!("0193a1b2-0000-7000-8000-000000000001")).is_empty());
        assert_eq!(one(json!({"required": ["a"]}), json!({})), ["required"]);
        assert_eq!(
            one(
                json!({"properties": {}, "additionalProperties": false}),
                json!({"x": 1})
            ),
            ["additionalProperties"]
        );
        assert_eq!(one(json!({"minItems": 1}), json!([])), ["minItems"]);
        assert_eq!(one(json!({"maxItems": 1}), json!([1, 2])), ["maxItems"]);
        assert_eq!(one(json!({"uniqueItems": true}), json!([1, 1.0])), ["uniqueItems"]);
        // The example of the spec: an item 5 where items need minimum 10.
        assert_eq!(
            codes(json!({"type": "array", "items": {"minimum": 10}}), json!([10, 11, 5])),
            [("/2".to_owned(), "minValue")]
        );
    }

    /// C3: one violation per failing keyword, at its instance location.
    #[test]
    fn reports_every_failing_keyword() {
        let schema = json!({
            "type": "object",
            "required": ["host"],
            "properties": {
                "name": {"type": "string", "minLength": 5, "pattern": "^[a-z]+$"},
                "ports": {"type": "array", "maxItems": 2, "items": {"type": "integer", "maximum": 100}}
            },
            "additionalProperties": false
        });
        let value = json!({"name": "AB", "ports": [1, 200, "x"], "extra": true});
        let mut got = codes(schema, value);
        got.sort();
        assert_eq!(
            got,
            [
                ("/extra".to_owned(), "additionalProperties"),
                ("/host".to_owned(), "required"),
                ("/name".to_owned(), "minLength"),
                ("/name".to_owned(), "pattern"),
                ("/ports".to_owned(), "maxItems"),
                ("/ports/1".to_owned(), "maxValue"),
                ("/ports/2".to_owned(), "type"),
            ]
        );
    }

    #[test]
    fn integers_and_numbers() {
        assert!(codes(json!({"type": "integer"}), json!(3.0)).is_empty());
        assert_eq!(codes(json!({"type": "integer"}), json!(3.5))[0].1, "type");
        assert!(codes(json!({"type": "number", "multipleOf": 0.1}), json!(0.3)).is_empty());
        assert!(codes(json!({"enum": [1]}), json!(1.0)).is_empty());
    }

    #[test]
    fn formats() {
        for (format, good, bad) in [
            ("uri", "https://example.test/x", "not a uri"),
            ("email", "ops@example.test", "ops@"),
            ("hostname", "api.example.test", "-bad-.test"),
            ("ipv4", "10.0.0.1", "10.0.0.300"),
            ("ipv6", "fd00::1", "fd00:::1:"),
            ("cidr", "10.0.0.0/8", "10.0.0.0/33"),
        ] {
            assert!(format_matches(format, good), "{format} {good}");
            assert!(!format_matches(format, bad), "{format} {bad}");
        }
        assert!(format_matches("cidr", "fd00::/64"));
    }

    #[test]
    fn pattern_hitting_the_backtrack_limit_fails() {
        let schema = json!({"pattern": r"^(a|a)*\1b$"});
        let value = json!("a".repeat(40));
        assert_eq!(validate(&schema, &value, 1_000)[0].code, "pattern");
    }

    /// p8/27 R29: bounded notification params, including precise escaped member pointers.
    #[test]
    fn bounded_property_names_and_counts() {
        let params = json!({
            "type": "object",
            "maxProperties": 20,
            "propertyNames": {"pattern": "^[a-zA-Z][a-zA-Z0-9_]{0,63}$"},
            "additionalProperties": {"type": "string", "maxLength": 200}
        });
        assert!(check_schema(&params, LIMIT).is_empty());
        let schema = json!({"type": "object", "properties": {"params": params}});
        let mut members = Map::new();
        assert!(codes(schema.clone(), json!({"params": members})).is_empty());
        for i in 0..20 {
            members.insert(format!("param_{i}"), json!("v"));
        }
        members.insert("param_0".to_owned(), json!("v".repeat(200)));
        assert!(codes(schema.clone(), json!({"params": members})).is_empty());
        members.insert("a/b~".to_owned(), json!(true));
        let mut violations = codes(schema.clone(), json!({"params": members}));
        violations.sort();
        assert_eq!(
            violations,
            [
                ("/params".to_owned(), "maxProperties"),
                ("/params/a~1b~0".to_owned(), "propertyNames"),
                ("/params/a~1b~0".to_owned(), "type"),
            ]
        );
        let boundary = "a".repeat(64);
        let too_long = "a".repeat(65);
        assert!(codes(schema.clone(), json!({"params": {(boundary): "ok", "A": "ok"}})).is_empty());
        let mut violations = codes(
            schema,
            json!({"params": {(too_long.clone()): "ok", "1bad": "ok", "valid": "x".repeat(201)}}),
        );
        violations.sort();
        assert_eq!(
            violations,
            [
                ("/params/1bad".to_owned(), "propertyNames"),
                (format!("/params/{too_long}"), "propertyNames"),
                ("/params/valid".to_owned(), "maxLength"),
            ]
        );
    }

    #[test]
    fn property_name_matching_fails_closed_at_regex_limit() {
        let schema = json!({"propertyNames": {"pattern": r"^(a|a)*\1b$"}});
        assert!(check_schema(&schema, 1_000).is_empty());
        let key = "a".repeat(40);
        let violations = validate(&schema, &json!({(key.clone()): "value"}), 1_000);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "propertyNames");
        assert_eq!(violations[0].path, format!("/{key}"));
    }

    #[test]
    fn schema_subset_is_enforced() {
        assert!(
            check_schema(
                &json!({"type": "integer", "minimum": 1, "x-kn-widget": "slider"}),
                LIMIT
            )
            .is_empty()
        );
        for (schema, needle) in [
            (json!({"$ref": "#/x"}), "keyword $ref is not allowed"),
            (json!({"oneOf": []}), "keyword oneOf is not allowed"),
            (json!({"type": "int"}), "is not a JSON Schema type"),
            (json!({"minimum": "1"}), "must be a number"),
            (json!({"pattern": "("}), "pattern does not compile"),
            (json!({"maxProperties": -1}), "schema/maxProperties"),
            (json!({"maxProperties": 1.5}), "schema/maxProperties"),
            (json!({"propertyNames": true}), "schema/propertyNames"),
            (
                json!({"propertyNames": {"pattern": "x", "maxLength": 1}}),
                "schema/propertyNames",
            ),
            (json!({"propertyNames": {"pattern": 1}}), "schema/propertyNames"),
            (json!({"propertyNames": {"pattern": "("}}), "pattern does not compile"),
            (json!({"format": "date"}), "must be one of"),
            (json!({"items": {"anyOf": []}}), "schema/items/anyOf"),
            (json!({"minimum": 5, "maximum": 1}), "minimum is above maximum"),
            (json!(true), "a schema must be an object"),
        ] {
            let problems = check_schema(&schema, LIMIT);
            assert!(problems.iter().any(|p| p.contains(needle)), "{schema}: {problems:?}");
        }
    }
}
