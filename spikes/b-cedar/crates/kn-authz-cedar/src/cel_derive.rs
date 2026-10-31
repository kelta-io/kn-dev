//! Custom-rule condition → CEL, ported from `CerbosPolicySyncService` (snapshot ef8810964):
//! `extractCelExpression`, `convertVisualToCel` and the legacy `P.id` rewrite. The port keeps
//! the reference's behaviour **including its bugs** (no escaping of visual values, an `in`
//! with a non-list value pasted raw), because the decision table compares against policies the
//! reference generated. `RESULT.md` lists what Kelta Next should do instead.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::model::Collection;

pub const PRINCIPAL_USER_ID: &str = "P.attr.userId";

/// `extractCelExpression`: `{expression}` wins; else visual `{field, operator, value}`.
pub fn extract_cel(condition: Option<&Value>) -> Option<String> {
    let c = condition?.as_object()?;
    if let Some(expr) = c.get("expression") {
        // `(String) condition.get("expression")`: null → null; a non-string → ClassCastException,
        // caught → null.
        return expr.as_str().map(str::to_string);
    }
    let field = c.get("field")?.as_str()?;
    let operator = c.get("operator")?.as_str()?;
    let value = c.get("value").unwrap_or(&Value::Null);
    Some(convert_visual_to_cel(field, operator, value))
}

/// Java `"" + value` for a Jackson-parsed JSON value.
pub fn java_string(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::String(s) => s.clone(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else {
                java_double(n.as_f64().unwrap_or(f64::NAN))
            }
        }
        Value::Array(a) => format!("[{}]", a.iter().map(java_string).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter().map(|(k, v)| format!("{k}={}", java_string(v))).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// `Double.toString` for the common range (plain notation with at least one fraction digit
/// in [1e-3, 1e7), computerized scientific notation outside it).
fn java_double(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    let a = x.abs();
    if x == 0.0 || (1e-3..1e7).contains(&a) {
        let s = format!("{x:?}");
        if s.contains('.') { s } else { format!("{s}.0") }
    } else {
        let s = format!("{x:e}"); // e.g. 1e20, 1.5e-5
        let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
        let mant = if mant.contains('.') { mant.to_string() } else { format!("{mant}.0") };
        format!("{mant}E{exp}")
    }
}

pub fn convert_visual_to_cel(field: &str, operator: &str, value: &Value) -> String {
    let attr_ref = format!("R.attr.{field}");
    let v = java_string(value);
    match operator {
        "equals" => {
            if value.as_str() == Some("$CURRENT_USER") {
                format!("{attr_ref} == {PRINCIPAL_USER_ID}")
            } else {
                format!("{attr_ref} == \"{v}\"")
            }
        }
        "not_equals" => format!("{attr_ref} != \"{v}\""),
        "in" => match value {
            Value::Array(items) => {
                let items: Vec<String> = items.iter().map(|i| format!("\"{}\"", java_string(i))).collect();
                format!("{attr_ref} in [{}]", items.join(", "))
            }
            _ => format!("{attr_ref} in {v}"),
        },
        "greater_than" => format!("double({attr_ref}) > {v}"),
        "less_than" => format!("double({attr_ref}) < {v}"),
        "contains" => format!("{attr_ref}.contains(\"{v}\")"),
        _ => format!("{attr_ref} == \"{v}\""),
    }
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

fn boundary_before(s: &[u8], i: usize) -> bool {
    i == 0 || !(is_word(s[i - 1]) || s[i - 1] == b'.')
}

fn boundary_after(s: &[u8], i: usize) -> bool {
    i >= s.len() || !(is_word(s[i]) || s[i] == b'.')
}

/// `(?<![\w.])P\.id(?![\w.])`
pub fn has_legacy_principal_id(cel: &str) -> bool {
    let b = cel.as_bytes();
    (0..b.len()).any(|i| b[i..].starts_with(b"P.id") && boundary_before(b, i) && boundary_after(b, i + 4))
}

/// Fields holding a `platform_user.id` UUID: system audit fields plus relationship fields.
pub fn uuid_field_names(collection: Option<&Collection>) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = ["createdBy", "updatedBy"].iter().map(|s| s.to_string()).collect();
    if let Some(c) = collection {
        for f in &c.fields {
            if matches!(f.ty.to_ascii_uppercase().as_str(), "LOOKUP" | "MASTER_DETAIL" | "REFERENCE") {
                names.insert(f.name.clone());
            }
        }
    }
    names
}

fn ident_end(b: &[u8], start: usize) -> Option<usize> {
    if start >= b.len() || !(b[start].is_ascii_alphabetic() || b[start] == b'_') {
        return None;
    }
    let mut i = start + 1;
    while i < b.len() && is_word(b[i]) {
        i += 1;
    }
    Some(i)
}

/// `(\s*[!=]=\s*)` starting at `i` → end index.
fn cmp_op_end(b: &[u8], mut i: usize) -> Option<usize> {
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    if i + 1 < b.len() && (b[i] == b'!' || b[i] == b'=') && b[i + 1] == b'=' {
        i += 2;
    } else {
        return None;
    }
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    Some(i)
}

/// `rewriteLegacyPrincipalId`: `R.attr.<f> ==|!= P.id` (either order) → `P.attr.userId`,
/// only when `<f>` is a UUID field.
pub fn rewrite_legacy_principal_id(cel: &str, uuid_fields: &BTreeSet<String>) -> String {
    // pass 1: R.attr.<f> op P.id
    let b = cel.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i..].starts_with(b"R.attr.") && boundary_before(b, i) {
            if let Some(fe) = ident_end(b, i + 7) {
                if let Some(oe) = cmp_op_end(b, fe) {
                    if b[oe..].starts_with(b"P.id") && boundary_after(b, oe + 4) {
                        let field = &cel[i + 7..fe];
                        out.push_str(&cel[i..oe]);
                        out.push_str(if uuid_fields.contains(field) { PRINCIPAL_USER_ID } else { "P.id" });
                        i = oe + 4;
                        continue;
                    }
                }
            }
        }
        let ch = cel[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    // pass 2: P.id op R.attr.<f>
    let cel = out;
    let b = cel.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i..].starts_with(b"P.id") && boundary_before(b, i) {
            if let Some(oe) = cmp_op_end(b, i + 4) {
                if b[oe..].starts_with(b"R.attr.") {
                    if let Some(fe) = ident_end(b, oe + 7) {
                        if boundary_after(b, fe) {
                            let field = &cel[oe + 7..fe];
                            out.push_str(if uuid_fields.contains(field) { PRINCIPAL_USER_ID } else { "P.id" });
                            out.push_str(&cel[i + 4..fe]);
                            i = fe;
                            continue;
                        }
                    }
                }
            }
        }
        let ch = cel[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// The CEL `syncTenant` derives for a rule (before the generator prefixes the collection
/// match): extraction plus the legacy rewrite against the rule's collection fields.
pub fn derive_rule_cel(condition: Option<&Value>, collection: Option<&Collection>) -> Option<String> {
    let cel = extract_cel(condition)?;
    if has_legacy_principal_id(&cel) {
        Some(rewrite_legacy_principal_id(&cel, &uuid_field_names(collection)))
    } else {
        Some(cel)
    }
}
