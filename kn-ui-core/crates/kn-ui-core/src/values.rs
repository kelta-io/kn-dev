//! The closed JSON Schema subset the state dialect and the props dialect share (`valueProblem`).

use serde_json::Value;

use crate::json::{as_f64, is_safe_integer, own_value, same_json};

pub(crate) use core_views::pattern::{Patterns, bounded_regex};

fn matches_type(kind: &str, value: &Value) -> bool {
    match kind {
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "integer" => is_safe_integer(value),
        "number" => as_f64(value).is_some_and(f64::is_finite),
        "null" => value.is_null(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        _ => false,
    }
}

/// The first place `value` breaks `schema`, as a pointer relative to the value (`""` is the value
/// itself), or `None` when it conforms.
pub(crate) fn value_problem(patterns: &Patterns, schema: &Value, value: &Value) -> Option<String> {
    problem_at(patterns, schema, value, String::new())
}

fn problem_at(
    patterns: &Patterns,
    schema: &Value,
    value: &Value,
    pointer: String,
) -> Option<String> {
    if let Some(options) = schema.get("anyOf").and_then(Value::as_array) {
        return if options
            .iter()
            .any(|option| value_problem(patterns, option, value).is_none())
        {
            None
        } else {
            Some(pointer)
        };
    }
    if let Some(kind) = schema.get("type") {
        let fits = match kind {
            Value::String(name) => matches_type(name, value),
            Value::Array(names) => names
                .iter()
                .filter_map(Value::as_str)
                .any(|name| matches_type(name, value)),
            _ => false,
        };
        if !fits {
            return Some(pointer);
        }
    }
    if let Some(options) = schema.get("enum").and_then(Value::as_array)
        && !options.iter().any(|option| same_json(option, value))
    {
        return Some(pointer);
    }
    if let Some(constant) = schema.get("const")
        && !same_json(constant, value)
    {
        return Some(pointer);
    }
    if let Value::String(text) = value {
        let size = text.chars().count() as f64;
        let over = schema
            .get("maxLength")
            .and_then(as_f64_ref)
            .is_some_and(|max| size > max);
        let under = schema
            .get("minLength")
            .and_then(as_f64_ref)
            .is_some_and(|min| size < min);
        let pattern = schema
            .get("pattern")
            .and_then(Value::as_str)
            .is_some_and(|p| !patterns.matches(p, text));
        if over || under || pattern {
            return Some(pointer);
        }
    }
    if value.is_number() {
        let number = as_f64(value).unwrap_or(f64::NAN);
        let under = schema
            .get("minimum")
            .and_then(as_f64_ref)
            .is_some_and(|min| number < min);
        let over = schema
            .get("maximum")
            .and_then(as_f64_ref)
            .is_some_and(|max| number > max);
        if under || over {
            return Some(pointer);
        }
    }
    if let Value::Array(items) = value {
        let size = items.len() as f64;
        let over = schema
            .get("maxItems")
            .and_then(as_f64_ref)
            .is_some_and(|max| size > max);
        let under = schema
            .get("minItems")
            .and_then(as_f64_ref)
            .is_some_and(|min| size < min);
        if over || under {
            return Some(pointer);
        }
        if let Some(inner) = schema.get("items") {
            for (index, item) in items.iter().enumerate() {
                if let Some(problem) =
                    problem_at(patterns, inner, item, format!("{pointer}/{index}"))
                {
                    return Some(problem);
                }
            }
        }
    }
    if let Value::Object(map) = value {
        for name in schema
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !map.contains_key(name) {
                return Some(format!("{pointer}/{name}"));
            }
        }
        let properties = schema.get("properties");
        let additional = schema.get("additionalProperties");
        for (name, member) in map {
            let declared =
                properties.and_then(|declared| own_value(declared, &Value::String(name.clone())));
            if let Some(declared) = declared {
                if let Some(problem) =
                    problem_at(patterns, declared, member, format!("{pointer}/{name}"))
                {
                    return Some(problem);
                }
            } else if additional == Some(&Value::Bool(false)) {
                return Some(format!("{pointer}/{name}"));
            } else if let Some(inner) = additional.filter(|inner| inner.is_object())
                && let Some(problem) =
                    problem_at(patterns, inner, member, format!("{pointer}/{name}"))
            {
                return Some(problem);
            }
        }
    }
    None
}

fn as_f64_ref(value: &Value) -> Option<f64> {
    as_f64(value)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use core_views::pattern::MAX_TOTAL_PATTERN_BYTES;

    use super::{Patterns, bounded_regex, value_problem};

    #[test]
    fn the_subset_reports_the_first_place() {
        let schema = json!({"type": "object", "required": ["a"], "properties": {"a": {"type": "string", "maxLength": 2}}});
        assert_eq!(
            value_problem(&Patterns::default(), &schema, &json!({"a": "ok"})),
            None
        );
        assert_eq!(
            value_problem(&Patterns::default(), &schema, &json!({"a": "long"})).as_deref(),
            Some("/a")
        );
        assert_eq!(
            value_problem(&Patterns::default(), &schema, &json!({})).as_deref(),
            Some("/a")
        );
        assert_eq!(
            value_problem(
                &Patterns::default(),
                &json!({"type": "integer"}),
                &json!(1.0)
            ),
            None
        );
        assert_eq!(
            value_problem(
                &Patterns::default(),
                &json!({"anyOf": [{"type": "null"}, {"type": "string"}]}),
                &json!(3)
            )
            .as_deref(),
            Some("")
        );
    }

    /// Kn-dev spec p8/37 R17b: each session has its own patterns; nothing is kept beside it.
    #[test]
    fn a_session_leaves_no_pattern() {
        let source = include_str!("../../../../kn-core/crates/core-views/src/pattern.rs");
        let code = source.split("#[cfg(test)]").next().unwrap();
        assert!(!code.contains("thread_local!") && !code.contains("static "));
        let session = Patterns::default();
        assert!(session.matches("^a+$", "aaa"));
        assert!(session.matches("^a+$", "a") && !session.matches("^a+$", "b"));
        assert_eq!(session.len(), 1);
        assert_eq!(Patterns::default().len(), 0);
    }

    /// R17b: a pattern larger than the bound matches nothing, as one that does not compile.
    #[test]
    fn a_pattern_over_the_bound_matches_nothing() {
        let session = Patterns::default();
        assert!(!session.matches("(", "("));
        let large = r"^\w{100}$";
        assert!(
            regex::Regex::new(large).is_ok(),
            "the default bound takes it"
        );
        assert!(!session.matches(large, &"a".repeat(100)));
        let schema = json!({"type": "string", "pattern": large});
        let text = json!("a".repeat(100));
        assert_eq!(value_problem(&session, &schema, &text).as_deref(), Some(""));
    }

    /// R17b: past the session's total a further pattern matches nothing; those held still match.
    #[test]
    fn a_session_holds_at_most_its_total() {
        let session = Patterns::default();
        let pattern = |n: usize| format!(r"^{n}\w{{20}}$");
        let text = |n: usize| format!("{n}{}", "a".repeat(20));
        let taken = (0..1000)
            .take_while(|n| session.matches(&pattern(*n), &text(*n)))
            .count();
        assert!((2..1000).contains(&taken), "{taken}");
        assert!(session.bytes() <= MAX_TOTAL_PATTERN_BYTES);
        assert!(session.matches(&pattern(0), &text(0)));
        assert!(!session.matches(&pattern(taken), &text(taken)));
        // The text of refused patterns is counted too.
        for n in 0..20 {
            session.matches(&format!("({}{n}", "a".repeat(1 << 19)), "");
        }
        assert!(session.bytes() <= MAX_TOTAL_PATTERN_BYTES);
    }

    fn patterns_of(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::Object(map) => {
                if let Some(Value::String(pattern)) = map.get("pattern") {
                    out.push(pattern.clone());
                }
                map.values().for_each(|value| patterns_of(value, out));
            }
            Value::Array(items) => items.iter().for_each(|value| patterns_of(value, out)),
            _ => {}
        }
    }

    /// R17b, C8: every pattern of the seeded packages, the shared schemas and the corpora compiles
    /// within the bound, and those of one file fit one session.
    #[test]
    fn every_seeded_and_corpus_pattern_is_within_the_bound() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let mut waiting = vec![
            root.join("kn-protocol/schemas/ui"),
            root.join("kn-protocol/ui"),
            root.join("kn-protocol/modules"),
            root.join("kn-core/metadata"),
            root.join("kn-shell/catalog"),
        ];
        let (mut files, mut patterns) = (0, 0);
        while let Some(path) = waiting.pop() {
            if path.is_symlink() {
                continue;
            }
            if path.is_dir() {
                let entries = std::fs::read_dir(&path).unwrap();
                waiting.extend(entries.map(|entry| entry.unwrap().path()));
                continue;
            }
            if path.extension().is_none_or(|kind| kind != "json") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let mut found = Vec::new();
            patterns_of(&serde_json::from_str(&text).unwrap(), &mut found);
            files += 1;
            for pattern in &found {
                // The corpora name some patterns that no engine compiles.
                if regex::Regex::new(pattern).is_ok() {
                    let within = bounded_regex(pattern).is_some();
                    assert!(within, "{}: {pattern}", path.display());
                    patterns += 1;
                }
            }
        }
        assert!(
            files > 20 && patterns > 20,
            "{files} files, {patterns} patterns"
        );
    }
}
