//! Canonical JSON and its SHA-256: the content hash of provenance (R28) and the package hash.
//!
//! The form is today's (`W/module/ModuleMetadataProvisioner.java:426-440`): Jackson's compact
//! output of a map sorted at every level, UTF-8. So kn writes keys sorted by code point, no
//! whitespace, strings escaped as Jackson escapes them (`\"`, `\\`, `\b`, `\t`, `\n`, `\f`,
//! `\r`, other control characters as upper-case `\u00XX`, everything else as is), integers as
//! digits and other numbers as Java's `Double.toString` writes them.

use std::fmt::Write as _;

use serde_json::{Number, Value};
use sha2::{Digest, Sha256};

/// `value` as canonical JSON.
pub fn to_canonical_string(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value);
    out
}

/// `value` as canonical JSON in the pretty layout (spec p2/08 → Canonical serialization): the
/// compact text re-indented, two spaces per level, `": "` after a key, `{}` and `[]` when empty,
/// LF line ends and one final newline. Keys, numbers and escapes are the compact form's.
pub fn to_canonical_pretty(value: &Value) -> String {
    let mut out = String::new();
    write_pretty(&mut out, value, 0);
    out.push('\n');
    out
}

fn indent(out: &mut String, depth: usize) {
    out.push('\n');
    for _ in 0..depth {
        out.push_str("  ");
    }
}

fn write_pretty(out: &mut String, value: &Value, depth: usize) {
    match value {
        Value::Array(items) if !items.is_empty() => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                indent(out, depth + 1);
                write_pretty(out, item, depth + 1);
            }
            indent(out, depth);
            out.push(']');
        }
        Value::Object(map) if !map.is_empty() => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                indent(out, depth + 1);
                write_string(out, key);
                out.push_str(": ");
                write_pretty(out, &map[key], depth + 1);
            }
            indent(out, depth);
            out.push('}');
        }
        other => write_value(out, other),
    }
}

/// The lower-case hex SHA-256 of `value`'s canonical JSON.
pub fn content_hash(value: &Value) -> String {
    sha256_hex(to_canonical_string(value).as_bytes())
}

/// The lower-case hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn write_value(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&number(n)),
        Value::String(s) => write_string(out, s),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(out, item);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_string(out, key);
                out.push(':');
                write_value(out, &map[key]);
            }
            out.push('}');
        }
    }
}

fn number(n: &Number) -> String {
    if let Some(i) = n.as_i64() {
        i.to_string()
    } else if let Some(u) = n.as_u64() {
        u.to_string()
    } else {
        java_double(n.as_f64().unwrap_or(f64::NAN))
    }
}

fn write_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{0C}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// `d` as Java's `Double.toString` writes it: `100.0`, `0.5`, `1.0E7`, `1.0E-4`.
pub fn java_double(d: f64) -> String {
    if d.is_nan() {
        return "NaN".to_owned();
    }
    if d.is_infinite() {
        return if d > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    if d == 0.0 {
        return if d.is_sign_negative() { "-0.0" } else { "0.0" }.to_owned();
    }
    let magnitude = d.abs();
    if (1e-3..1e7).contains(&magnitude) {
        let plain = d.to_string();
        if plain.contains('.') {
            plain
        } else {
            format!("{plain}.0")
        }
    } else {
        let scientific = format!("{d:e}");
        let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
        let mantissa = if mantissa.contains('.') {
            mantissa.to_owned()
        } else {
            format!("{mantissa}.0")
        };
        format!("{mantissa}E{exponent}")
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    #[test]
    fn java_double_forms() {
        for (d, text) in [
            (0.0, "0.0"),
            (1.0, "1.0"),
            (100.0, "100.0"),
            (2.5, "2.5"),
            (-3.0, "-3.0"),
            (0.001, "0.001"),
            (1e7, "1.0E7"),
            (1.5e10, "1.5E10"),
            (1e-4, "1.0E-4"),
            (9_999_999.0, "9999999.0"),
        ] {
            assert_eq!(java_double(d), text, "{d}");
        }
    }

    /// kn-protocol `schemas/config/canonical-vectors.json` (vendored under `schemas/config/`):
    /// both layouts of every vector.
    #[test]
    fn vectors() {
        let file: Value = serde_json::from_str(include_str!("../../../schemas/config/canonical-vectors.json")).unwrap();
        let vectors = file["vectors"].as_array().unwrap();
        assert!(!vectors.is_empty());
        for vector in vectors {
            let name = vector["name"].as_str().unwrap();
            let input: Value = serde_json::from_str(vector["input"].as_str().unwrap()).unwrap();
            assert_eq!(
                to_canonical_string(&input),
                vector["compact"].as_str().unwrap(),
                "{name}"
            );
            assert_eq!(
                to_canonical_pretty(&input),
                vector["pretty"].as_str().unwrap(),
                "{name}"
            );
        }
    }

    #[test]
    fn keys_sorted_at_every_level() {
        let value = json!({"b": 1, "a": {"d": [true, null], "c": "x"}});
        assert_eq!(to_canonical_string(&value), r#"{"a":{"c":"x","d":[true,null]},"b":1}"#);
    }

    #[test]
    fn control_characters_escape_like_jackson() {
        let value = json!("a\u{1}b\u{1f}\u{7f}é");
        assert_eq!(to_canonical_string(&value), "\"a\\u0001b\\u001F\u{7f}é\"");
    }
}
