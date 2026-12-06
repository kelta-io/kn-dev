//! Validator messages: one table keyed by code (spec p1/03 Q24), the seed of the Phase 2
//! `error-messages` catalog. Phase 1 serves today's text unchanged (R9,
//! `RC/validation/FieldError.java:48-190`). `{name}` placeholders are filled by [`render`].

/// Code → template.
pub const MESSAGES: &[(&str, &str)] = &[
    ("nullable", "Field is required"),
    ("type", "Invalid type, expected {type}"),
    ("minValue", "Value must be >= {n}"),
    ("maxValue", "Value must be <= {n}"),
    ("minLength", "Length must be >= {n}"),
    ("maxLength", "Length must be <= {n}"),
    ("pattern", "Value does not match required pattern"),
    ("enum", "Value must be one of: {values}"),
    ("picklist", "Value '{value}' is not a valid picklist option"),
    ("unique", "Value must be unique"),
    ("immutable", "Field is immutable and cannot be updated"),
    (
        "reference",
        "Referenced record '{value}' does not exist in collection '{collection}' (field {field})",
    ),
    (
        "referenceTargetMissing",
        "Referenced collection does not exist: {collection}",
    ),
    (
        "unknownAttribute",
        "Collection '{collection}' has no attribute '{field}'",
    ),
    (
        "systemMaintained",
        "Field '{field}' on collection '{collection}' is system-maintained and cannot be written through the API",
    ),
    // Kn-dev spec p8/14 R4.
    ("iconUnknown", "'{value}' is not an icon of the set"),
];

/// The message of `key` with `args` filled in, in one pass (a value is never re-read as a
/// placeholder). An unknown key renders as itself.
pub fn render(key: &str, args: &[(&str, &str)]) -> String {
    let template = MESSAGES.iter().find(|(k, _)| *k == key).map_or(key, |(_, t)| *t);
    let mut out = String::with_capacity(template.len() + 32);
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('}') {
            Some(end) => {
                let name = &after[..end];
                match args.iter().find(|(n, _)| *n == name) {
                    Some((_, value)) => out.push_str(value),
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}
