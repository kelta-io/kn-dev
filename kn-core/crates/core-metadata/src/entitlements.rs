//! Entitlement values (kn-dev spec p4/13 C4): the one schema and the one meaning. A field of the
//! built-in type [`FIELD_TYPE`] holds an object of at most 200 entitlement keys; each value is
//! `true`, `false`, an integer from 0 to 1000000000, `null` or a list of at most 100 distinct
//! strings. The type's `schema` (kn-protocol `values.v1`'s `$defs/fieldSchema`) carries what core's
//! JSON Schema subset can; the three limits it cannot are checked here, on every write of such a
//! field, with the code of the keyword each stands for.

use serde_json::Value;

/// The catalog type of an entitlements field.
pub const FIELD_TYPE: &str = "ENTITLEMENTS";
/// The most keys a value holds.
pub const MAX_KEYS: usize = 200;
/// The most bytes a value serializes to.
pub const MAX_BYTES: usize = 16 * 1024;

/// Whether `key` is an entitlement key: one to four dot-separated segments of one to 63
/// characters, each a lower-case letter then lower-case letters, digits or `-`.
pub fn key_is_valid(key: &str) -> bool {
    let mut segments = 0;
    for segment in key.split('.') {
        segments += 1;
        let mut chars = segment.chars();
        let first = chars.next();
        if segments > 4
            || segment.len() > 63
            || !first.is_some_and(|c| c.is_ascii_lowercase())
            || !chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return false;
        }
    }
    true
}

/// The server checks of one value: `(code, message)` for each, the code being the keyword's.
/// A value that is not an object is the field type's own `type` error, not judged here.
pub fn problems(value: &Value) -> Vec<(&'static str, String)> {
    let Some(map) = value.as_object() else {
        return Vec::new();
    };
    let mut problems = Vec::new();
    if map.len() > MAX_KEYS {
        problems.push((
            "maxProperties",
            format!("Entitlements hold at most {MAX_KEYS} keys; {} were given", map.len()),
        ));
    }
    if let Some(key) = map.keys().find(|key| !key_is_valid(key)) {
        problems.push((
            "pattern",
            format!("'{key}' is not an entitlement key: one to four dot-separated lower-case segments"),
        ));
    }
    let size = serde_json::to_string(value).map_or(usize::MAX, |text| text.len());
    if size > MAX_BYTES {
        problems.push((
            "maxLength",
            format!("Entitlements serialize to at most {MAX_BYTES} bytes; {size} were given"),
        ));
    }
    problems
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn keys_follow_the_pattern() {
        for ok in ["projects", "exports.pdf", "a-b.c1.d2.e3", "a"] {
            assert!(key_is_valid(ok), "{ok}");
        }
        for bad in [
            "",
            "Projects",
            "1a",
            "a..b",
            "a.b.c.d.e",
            "a_b",
            "-a",
            "a.",
            ".a",
            &"a".repeat(64),
        ] {
            assert!(!key_is_valid(bad), "{bad:?}");
        }
        assert!(key_is_valid(&"a".repeat(63)));
    }

    #[test]
    fn the_three_server_checks() {
        assert!(problems(&json!({"projects": 10, "exports.pdf": true, "ch": ["email"]})).is_empty());
        let codes = |value: Value| problems(&value).into_iter().map(|p| p.0).collect::<Vec<_>>();
        assert_eq!(codes(json!({"Bad": 1})), ["pattern"]);
        let many: serde_json::Map<String, Value> = (0..201).map(|n| (format!("k{n}"), json!(1))).collect();
        assert_eq!(codes(Value::Object(many)), ["maxProperties"]);
        let wide: serde_json::Map<String, Value> = (0..150)
            .map(|n| {
                (
                    format!("k{n}"),
                    json!((0..100).map(|i| format!("{i:0>180}")).collect::<Vec<_>>()),
                )
            })
            .collect();
        assert_eq!(codes(Value::Object(wide)), ["maxLength"]);
        assert!(problems(&json!([1])).is_empty(), "a non-object is the type's own error");
    }
}
