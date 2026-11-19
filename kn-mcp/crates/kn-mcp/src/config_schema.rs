//! The write tools' input schemas (kn-dev spec p5/15 C4): kn-protocol's `PlanRequestAttributes`,
//! `ApplyRequestAttributes` (`schemas/config/config-plan.v1`, with `bundle.v1`'s `BundleRequest`)
//! and `config-export.v1`'s `RequestAttributes`, read in place from kn-protocol and dereferenced
//! into self-contained copies: every local and external `$ref` is inlined, and the top-level
//! combinators (the files form or the items form, never both; `closure` only with `roots`) are
//! removed and checked by [`form_problem`] instead. Not every MCP client resolves a `$ref` or a
//! top-level combinator in a tool's input schema. The copies are derived once per process from
//! the embedded contract (no tenant data); the caller's type enums are written per request
//! ([`with_type_enums`]).

use std::sync::LazyLock;

use serde_json::{Map, Value, json};

/// kn-protocol `schemas/config/config-plan.v1.schema.json`.
pub const PLAN_SCHEMA: &str = include_str!("../schemas/config-plan.v1.schema.json");
/// kn-protocol `schemas/config/bundle.v1.schema.json`.
pub const BUNDLE_SCHEMA: &str = include_str!("../schemas/bundle.v1.schema.json");
/// kn-protocol `schemas/config/config-export.v1.schema.json`.
pub const EXPORT_SCHEMA: &str = include_str!("../schemas/config-export.v1.schema.json");

const PLAN_FILE: &str = "config-plan.v1.schema.json";
const BUNDLE_FILE: &str = "bundle.v1.schema.json";
const EXPORT_FILE: &str = "config-export.v1.schema.json";

/// The keywords removed from the top of a published copy (C4: checked by kn-mcp instead).
pub const TOP_LEVEL_COMBINATORS: [&str; 7] =
    ["allOf", "anyOf", "oneOf", "not", "if", "then", "else"];

/// A `$ref` nesting deeper than this is a contract error (the contracts nest a few levels).
const MAX_DEPTH: usize = 32;

fn parsed(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

static DOCUMENTS: LazyLock<[(&'static str, Value); 3]> = LazyLock::new(|| {
    [
        (PLAN_FILE, parsed(PLAN_SCHEMA)),
        (BUNDLE_FILE, parsed(BUNDLE_SCHEMA)),
        (EXPORT_FILE, parsed(EXPORT_SCHEMA)),
    ]
});

fn document(file: &str) -> Option<&'static Value> {
    DOCUMENTS
        .iter()
        .find(|(name, _)| *name == file)
        .map(|(_, value)| value)
}

/// `$defs/<name>` of `file`, dereferenced, without its top-level combinators.
fn published(file: &'static str, name: &str) -> Value {
    let Some(definition) = document(file).and_then(|doc| doc.pointer(&format!("/$defs/{name}")))
    else {
        return Value::Null;
    };
    let mut schema = inline(definition, file, 0).unwrap_or(Value::Null);
    if let Some(members) = schema.as_object_mut() {
        for keyword in TOP_LEVEL_COMBINATORS {
            members.remove(keyword);
        }
    }
    schema
}

static PLAN_INPUT: LazyLock<Value> =
    LazyLock::new(|| published(PLAN_FILE, "PlanRequestAttributes"));
static APPLY_INPUT: LazyLock<Value> =
    LazyLock::new(|| published(PLAN_FILE, "ApplyRequestAttributes"));
static EXPORT_INPUT: LazyLock<Value> =
    LazyLock::new(|| published(EXPORT_FILE, "RequestAttributes"));

/// `plan_config`'s input schema before the caller's enums.
pub fn plan_input() -> &'static Value {
    &PLAN_INPUT
}

/// `apply_config`'s input schema before the caller's enums.
pub fn apply_input() -> &'static Value {
    &APPLY_INPUT
}

/// `export_config`'s input schema.
pub fn export_input() -> &'static Value {
    &EXPORT_INPUT
}

/// `node` of `file` with every `$ref` replaced by its target (itself dereferenced in the target's
/// file); the `$ref`'s sibling keywords (a `description`) are kept over the target's. `None` for a
/// reference to a file or a definition the contracts do not hold.
fn inline(node: &Value, file: &'static str, depth: usize) -> Option<Value> {
    if depth > MAX_DEPTH {
        return None;
    }
    match node {
        Value::Object(members) => {
            let mut out = match members.get("$ref").and_then(Value::as_str) {
                Some(reference) => {
                    let (target_file, pointer) = split(reference, file)?;
                    let target = document(target_file)?.pointer(pointer)?;
                    match inline(target, target_file, depth + 1)? {
                        Value::Object(target) => target,
                        _ => return None,
                    }
                }
                None => Map::new(),
            };
            for (key, value) in members {
                if key == "$ref" {
                    continue;
                }
                out.insert(key.clone(), inline(value, file, depth + 1)?);
            }
            Some(Value::Object(out))
        }
        Value::Array(items) => items
            .iter()
            .map(|item| inline(item, file, depth + 1))
            .collect::<Option<Vec<Value>>>()
            .map(Value::Array),
        other => Some(other.clone()),
    }
}

/// The file and the JSON pointer a `$ref` names, relative to `file`.
fn split<'a>(reference: &'a str, file: &'static str) -> Option<(&'static str, &'a str)> {
    let (base, pointer) = reference.split_once('#').unwrap_or((reference, ""));
    let target = if base.is_empty() {
        file
    } else {
        let name = base.rsplit('/').next()?;
        DOCUMENTS
            .iter()
            .map(|(name, _)| *name)
            .find(|known| *known == name)?
    };
    Some((target, pointer))
}

/// `schema` with the caller's writable types as the `enum` of each item entry's `configType` and
/// each delete entry's `type` (C2, C4).
pub fn with_type_enums(schema: &Value, writable: &[&str]) -> Value {
    let mut schema = schema.clone();
    for pointer in [
        "/properties/items/items/properties/configType",
        "/properties/deletes/items/properties/type",
    ] {
        if let Some(Value::Object(property)) = schema.pointer_mut(pointer) {
            property.insert("enum".into(), json!(writable));
        }
    }
    schema
}

fn has(arguments: &Value, key: &str) -> bool {
    arguments.get(key).is_some()
}

/// The plan and apply requests' one-of rule (kn-protocol `config-plan.v1` `ItemsForm`, C4):
/// exactly one of `files` or the items form (`items`, `deletes`), and the items form is always
/// `merge` and carries no `bundle`. `Some((pointer, detail))` for the first broken rule.
pub fn plan_form_problem(arguments: &Value) -> Option<(String, String)> {
    let files = has(arguments, "files");
    let items_form = has(arguments, "items") || has(arguments, "deletes");
    if files && items_form {
        return Some((
            "/files".into(),
            "files (a tree) and items or deletes (the items form) are two forms of a request: send one of them".into(),
        ));
    }
    if !files && !items_form {
        return Some((
            String::new(),
            "send files (a tree, as export_config answers it), or items and/or deletes (the items form)".into(),
        ));
    }
    if items_form && has(arguments, "bundle") {
        return Some((
            "/bundle".into(),
            "a bundle is sent with its sealed files, never with items or deletes".into(),
        ));
    }
    if items_form && arguments.get("mode").and_then(Value::as_str) == Some("full") {
        return Some((
            "/mode".into(),
            "the items form is always merge: leave mode out or send merge".into(),
        ));
    }
    None
}

/// The export request's rule (kn-protocol `config-export.v1` `RequestAttributes`): a `closure`
/// needs `roots`.
pub fn export_form_problem(arguments: &Value) -> Option<(String, String)> {
    (has(arguments, "closure") && !has(arguments, "roots")).then(|| {
        (
            "/closure".into(),
            "closure applies to roots: send roots with it, or leave both out for the whole tree"
                .into(),
        )
    })
}
