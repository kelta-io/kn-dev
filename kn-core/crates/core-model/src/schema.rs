//! The JSON Schemas of the package format and of a `field-types` record, generated from the
//! Rust types (spec p1/03 → Contracts touched). kn-protocol holds the published copies
//! (`schemas/metadata/package.v1.schema.json`, `schemas/metadata/field-type.v1.schema.json`);
//! `scripts/vendor-protocol-schemas.sh` copies them to `schemas/metadata/` and a test fails when
//! either differs from the generated one (`KN_UPDATE_DOCS=1` writes them, to copy to kn-protocol). Each schema carries the core package's own files
//! as `examples`, so kn-protocol's validator checks them too.

use core_catalogs::FieldTypeEntry;
use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde_json::Value;

use crate::package::{CORE_FILES, PackageDocument};

/// The `$id` prefix of kn-protocol's schemas.
pub const ID_BASE: &str = "https://schemas.kelta.io/kn-protocol/schemas/metadata/";

/// File name of the package schema.
pub const PACKAGE_SCHEMA: &str = "package.v1.schema.json";

/// File name of the `field-types` record schema.
pub const FIELD_TYPE_SCHEMA: &str = "field-type.v1.schema.json";

/// `format` values JSON Schema 2020-12 defines; schemars' numeric ones (`uint32`, `double`)
/// are dropped, because a strict validator refuses unknown formats.
const STANDARD_FORMATS: [&str; 6] = ["date", "date-time", "email", "uri", "uuid", "regex"];

/// `package.v1.schema.json`, pretty-printed with a trailing newline.
pub fn package_schema() -> String {
    let examples: Vec<Value> = CORE_FILES
        .iter()
        .filter_map(|(_, contents)| serde_json::from_str(contents).ok())
        .collect();
    render::<PackageDocument>(PACKAGE_SCHEMA, examples)
}

/// `field-type.v1.schema.json`, pretty-printed with a trailing newline.
pub fn field_type_schema() -> String {
    let examples: Vec<Value> = CORE_FILES
        .iter()
        .find(|(path, _)| *path == "records/field-types.json")
        .and_then(|(_, contents)| serde_json::from_str::<Value>(contents).ok())
        .and_then(|file| file.get("records").and_then(Value::as_array).cloned())
        .unwrap_or_default();
    render::<FieldTypeEntry>(FIELD_TYPE_SCHEMA, examples)
}

fn render<T: JsonSchema>(file: &str, examples: Vec<Value>) -> String {
    let schema = SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<T>();
    let mut value = schema.to_value();
    strip_formats(&mut value);
    let mut ordered = serde_json::Map::new();
    if let Value::Object(map) = &mut value {
        for key in ["$schema", "$id", "title", "description"] {
            match key {
                "$id" => {
                    ordered.insert(key.to_owned(), Value::String(format!("{ID_BASE}{file}")));
                }
                _ => {
                    if let Some(v) = map.remove(key) {
                        ordered.insert(key.to_owned(), v);
                    }
                }
            }
        }
        ordered.append(map);
    }
    if !examples.is_empty() {
        ordered.insert("examples".to_owned(), Value::Array(examples));
    }
    let mut text = serde_json::to_string_pretty(&sorted(Value::Object(ordered))).unwrap_or_default();
    text.push('\n');
    text
}

/// `value` with every object's keys in code-point order, so the published text is the same
/// whether serde_json keeps insertion order (its `preserve_order` feature, which a dependency may
/// turn on in a build) or not.
fn sorted(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|(a, _), (b, _)| a.cmp(b));
            Value::Object(entries.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

fn strip_formats(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if map
                .get("format")
                .and_then(Value::as_str)
                .is_some_and(|f| !STANDARD_FORMATS.contains(&f))
            {
                map.remove("format");
            }
            map.values_mut().for_each(strip_formats);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_formats),
        _ => {}
    }
}
