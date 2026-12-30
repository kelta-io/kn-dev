//! The write tools' input schemas (kn-dev spec p5/15 C4): kn-protocol's `PlanRequestAttributes`,
//! `ApplyRequestAttributes` (`schemas/config/config-plan.v1`, with `bundle.v1`'s `BundleRequest`)
//! and `config-export.v1`'s `RequestAttributes`, read in place from kn-protocol. Each is bundled
//! once per process with the definitions it shares ([`crate::describe`], kn-dev spec p8/41 R6),
//! without its top-level combinators (the files form or the items form, never both; `closure` only
//! with `roots`): [`plan_form_problem`] and [`export_form_problem`] check those, in words an agent
//! can act on. The caller's type enums are beside the contract ([`type_enums`]).

use std::sync::{Arc, LazyLock};

use serde_json::{Value, json};

use crate::describe::{Contract, bundled};
use crate::schema_deref::Files;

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

/// `$defs/<name>` of `file` in its checked form ([`crate::describe`]), without its top-level
/// combinators.
fn published(file: &'static str, name: &str) -> Value {
    let Some(definition) = document(file).and_then(|doc| doc.pointer(&format!("/$defs/{name}")))
    else {
        return Value::Null;
    };
    let mut definition = definition.clone();
    if let Some(members) = definition.as_object_mut() {
        for keyword in TOP_LEVEL_COMBINATORS {
            members.remove(keyword);
        }
    }
    bundled(&definition, file, &Files(&*DOCUMENTS)).unwrap_or(Value::Null)
}

fn contract(file: &'static str, name: &str) -> Arc<Contract> {
    Arc::new(Contract::new(published(file, name)))
}

static PLAN_INPUT: LazyLock<Arc<Contract>> =
    LazyLock::new(|| contract(PLAN_FILE, "PlanRequestAttributes"));
static APPLY_INPUT: LazyLock<Arc<Contract>> =
    LazyLock::new(|| contract(PLAN_FILE, "ApplyRequestAttributes"));
static EXPORT_INPUT: LazyLock<Arc<Contract>> =
    LazyLock::new(|| contract(EXPORT_FILE, "RequestAttributes"));

/// `plan_config`'s input schema before the caller's enums.
pub fn plan_input() -> &'static Arc<Contract> {
    &PLAN_INPUT
}

/// `apply_config`'s input schema before the caller's enums.
pub fn apply_input() -> &'static Arc<Contract> {
    &APPLY_INPUT
}

/// `export_config`'s input schema.
pub fn export_input() -> &'static Arc<Contract> {
    &EXPORT_INPUT
}

/// The caller's part of the plan and apply inputs: their writable types as the `enum` of each item
/// entry's `configType` and each delete entry's `type` (C2, C4).
pub fn type_enums(writable: &[&str]) -> Value {
    json!({"properties": {
        "items": {"items": {"properties": {"configType": {"enum": writable}}}},
        "deletes": {"items": {"properties": {"type": {"enum": writable}}}},
    }})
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
