//! Telehealth archive canonical JSON (`ArchiveService.toCanonicalJson`), whose SHA-256 is pinned
//! in `telehealth_archive.sha256`. Kelta Next only has to re-hash the stored artifact bytes to
//! check integrity; this serializer exists so new archives keep the same shape.
//!
//! Rules: object keys sorted by Java `String.compareTo` (UTF-16 code units, a `TreeMap`), no
//! whitespace, `"` `\` `\n` `\r` `\t` `\b` `\f` escaped, other controls `\u%04x` (lowercase),
//! everything else (including `/`, U+2028 and non-BMP) written raw.

use std::fmt::Write as _;

use serde_json::Value;

use crate::error::{CryptoError, Result};
use crate::java;

#[derive(Debug, Clone, PartialEq)]
pub enum Canonical {
    Null,
    Bool(bool),
    /// `Integer` / `Long` values (`schemaVersion`, `durationSeconds`). A Java `Double` would print
    /// as `1.0E10`-style text, which this does not reproduce; the archive never holds one.
    Int(i64),
    Str(String),
    List(Vec<Canonical>),
    Map(Vec<(String, Canonical)>),
}

impl Canonical {
    pub fn from_json(v: &Value) -> Result<Self> {
        Ok(match v {
            Value::Null => Self::Null,
            Value::Bool(b) => Self::Bool(*b),
            Value::Number(n) => Self::Int(
                n.as_i64()
                    .ok_or(CryptoError::Unsupported("non-integer number"))?,
            ),
            Value::String(s) => Self::Str(s.clone()),
            Value::Array(a) => Self::List(a.iter().map(Self::from_json).collect::<Result<_>>()?),
            Value::Object(o) => Self::Map(
                o.iter()
                    .map(|(k, v)| Ok((k.clone(), Self::from_json(v)?)))
                    .collect::<Result<_>>()?,
            ),
        })
    }
}

pub fn to_canonical_json(v: &Canonical) -> String {
    let mut out = String::new();
    write_value(&mut out, v);
    out
}

fn write_value(out: &mut String, v: &Canonical) {
    match v {
        Canonical::Null => out.push_str("null"),
        Canonical::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Canonical::Int(i) => {
            let _ = write!(out, "{i}");
        }
        Canonical::Str(s) => write_string(out, s),
        Canonical::List(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(out, item);
            }
            out.push(']');
        }
        Canonical::Map(entries) => {
            // TreeMap.put: a later duplicate key replaces the earlier value.
            let mut sorted: Vec<(&str, &Canonical)> = Vec::new();
            for (k, val) in entries {
                match sorted.iter_mut().find(|(sk, _)| sk == k) {
                    Some(slot) => slot.1 = val,
                    None => sorted.push((k, val)),
                }
            }
            sorted.sort_by(|a, b| java::utf16_cmp(a.0, b.0));
            out.push('{');
            for (i, (k, val)) in sorted.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_string(out, k);
                out.push(':');
                write_value(out, val);
            }
            out.push('}');
        }
    }
}

fn write_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
