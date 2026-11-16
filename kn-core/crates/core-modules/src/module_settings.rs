//! Module settings (kn-dev spec p4/04 C19–C21): the definitions a package ships in
//! `module-settings.json`, an install's own values, and the resolved object every call carries.
//!
//! Definitions are install-scoped: they never become rows of the platform's
//! `setting-definitions`, because a tenant-tier package may hold no platform content (spec p4/01
//! C8). The apply that installs or upgrades a version writes each definition's default to
//! `tenant_module.setting_defaults`, so [`resolve`] needs only the install row, which every call
//! already reads (C21): no call reads the package.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use core_catalogs::json_schema;
use serde_json::{Map, Value, json};

use crate::installs::Finding;

/// The package file that holds a module's setting definitions.
pub const FILE: &str = "module-settings.json";

/// kn-protocol's schema of [`FILE`], vendored.
pub const SCHEMA: &str = include_str!("../../../schemas/modules/module-settings.v1.schema.json");

/// One definition of [`FILE`].
#[derive(Clone, Debug, PartialEq)]
pub struct Definition {
    /// The key, local to the module.
    pub key: String,
    /// The label an admin sees.
    pub display_name: String,
    /// The value's schema, in the settings subset.
    pub schema: Value,
    /// The value an install without its own gets.
    pub default: Value,
}

/// Why a settings file or a value is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The definition at fault, when one is.
    pub key: Option<String>,
    /// The constraint code (kn-protocol `errors.yaml` → constraints).
    pub code: &'static str,
    /// What is wrong, for a person; never a value.
    pub detail: String,
}

impl Problem {
    fn file(detail: impl Into<String>) -> Self {
        Self {
            key: None,
            code: "format",
            detail: detail.into(),
        }
    }

    fn of(key: &str, code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            key: Some(key.to_owned()),
            code,
            detail: detail.into(),
        }
    }
}

fn validator() -> Result<&'static jsonschema::Validator, Problem> {
    static VALIDATOR: OnceLock<Result<jsonschema::Validator, String>> = OnceLock::new();
    VALIDATOR
        .get_or_init(|| {
            let schema: Value = serde_json::from_str(SCHEMA).map_err(|e| e.to_string())?;
            jsonschema::draft202012::options()
                .build(&schema)
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|_| Problem::file("the vendored module settings schema does not compile"))
}

const BACKTRACK: usize = core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;

/// The definitions of a `module-settings.json` (C19): the file's schema, unique keys, each
/// `schema` in the settings subset, each `default` valid against it, and the serialized defaults
/// within `max_bytes`.
///
/// # Errors
/// The first problem.
pub fn parse(content: &str, max_bytes: usize) -> Result<Vec<Definition>, Problem> {
    let document: Value = serde_json::from_str(content)
        .map_err(|e| Problem::file(format!("not JSON at line {} column {}", e.line(), e.column())))?;
    if let Some(error) = validator()?.iter_errors(&document).next() {
        return Err(Problem::file(format!(
            "{} does not match module-settings.v1",
            if error.instance_path().as_str().is_empty() {
                "the file"
            } else {
                error.instance_path().as_str()
            }
        )));
    }
    let mut seen = BTreeSet::new();
    let mut definitions = Vec::new();
    for entry in document["settings"].as_array().map_or(&[][..], Vec::as_slice) {
        let key = entry["key"].as_str().unwrap_or_default();
        if !seen.insert(key) {
            return Err(Problem::of(key, "unique", format!("the key {key} is defined twice")));
        }
        let schema = &entry["schema"];
        if let Some(problem) = json_schema::check_schema(schema, BACKTRACK).into_iter().next() {
            return Err(Problem::of(key, "format", problem));
        }
        let default = &entry["default"];
        if let Some(violation) = json_schema::validate(schema, default, BACKTRACK).into_iter().next() {
            return Err(Problem::of(
                key,
                violation.code,
                format!("the default does not fit its schema: {}", violation.message),
            ));
        }
        definitions.push(Definition {
            key: key.to_owned(),
            display_name: entry["displayName"].as_str().unwrap_or_default().to_owned(),
            schema: schema.clone(),
            default: default.clone(),
        });
    }
    let size = serde_json::to_vec(&Value::Object(defaults(&definitions))).map_or(usize::MAX, |bytes| bytes.len());
    if size > max_bytes {
        return Err(Problem {
            key: None,
            code: "maxBytes",
            detail: format!("the defaults take {size} bytes; the limit is {max_bytes}"),
        });
    }
    Ok(definitions)
}

/// Each definition's default, by key: what the apply writes to `tenant_module.setting_defaults`.
pub fn defaults(definitions: &[Definition]) -> Map<String, Value> {
    definitions.iter().map(|d| (d.key.clone(), d.default.clone())).collect()
}

/// The resolved settings (C21): each default, overlaid by the install's own value.
pub fn resolve(defaults: &Value, own: &Value) -> Value {
    let mut resolved = defaults.as_object().cloned().unwrap_or_default();
    for (key, value) in own.as_object().into_iter().flatten() {
        if resolved.contains_key(key) {
            resolved.insert(key.clone(), value.clone());
        }
    }
    Value::Object(resolved)
}

/// The problems of an install's `values` under `definitions` (C20): a key no definition has is
/// `unknownKey`; a value outside its schema reports the schema's first failing constraint.
pub fn check_values(definitions: &[Definition], values: &Map<String, Value>) -> Vec<Problem> {
    let mut problems = Vec::new();
    for (key, value) in values {
        let Some(definition) = definitions.iter().find(|d| &d.key == key) else {
            problems.push(Problem::of(
                key,
                "unknownKey",
                format!("The module has no setting {key}"),
            ));
            continue;
        };
        if let Some(violation) = json_schema::validate(&definition.schema, value, BACKTRACK)
            .into_iter()
            .next()
        {
            problems.push(Problem::of(key, violation.code, violation.message));
        }
    }
    problems
}

/// The values of `own` the definitions keep: an upgrade's apply drops the keys the new version no
/// longer defines (C20).
pub fn kept(definitions: &[Definition], own: &Map<String, Value>) -> Map<String, Value> {
    own.iter()
        .filter(|(key, _)| definitions.iter().any(|d| &d.key == *key))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

/// A plan's `settings` section and its blockers (C20): each definition of the target version with
/// its default and the install's own value, then each key the install holds that the target
/// drops. A value the target's schema refuses is `MODULE_SETTING_VALUE_INVALID`.
pub fn section(definitions: &[Definition], own: &Map<String, Value>) -> (Vec<Value>, Vec<Finding>) {
    let mut entries = Vec::new();
    let mut blockers = Vec::new();
    for definition in definitions {
        let value = own.get(&definition.key);
        entries.push(json!({
            "key": definition.key,
            "displayName": definition.display_name,
            "default": definition.default,
            "set": value.is_some(),
            "value": value.cloned().unwrap_or(Value::Null),
            "dropped": false,
        }));
        if let Some(value) = value
            && let Some(violation) = json_schema::validate(&definition.schema, value, BACKTRACK)
                .into_iter()
                .next()
        {
            blockers.push(
                Finding::new(
                    "MODULE_SETTING_VALUE_INVALID",
                    format!(
                        "The value of setting {} does not fit the new version: {}",
                        definition.key, violation.message
                    ),
                )
                .with_meta(json!({"key": definition.key, "constraint": violation.code})),
            );
        }
    }
    for (key, value) in own {
        if definitions.iter().all(|d| &d.key != key) {
            entries.push(json!({
                "key": key,
                "displayName": Value::Null,
                "default": Value::Null,
                "set": true,
                "value": value,
                "dropped": true,
            }));
        }
    }
    (entries, blockers)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const FILE_TEXT: &str = r#"{"formatVersion": 1, "settings": [
        {"key": "region", "displayName": "Region", "schema": {"enum": ["eu", "us"]}, "default": "eu"},
        {"key": "batch.size", "displayName": "Batch size",
         "schema": {"type": "integer", "minimum": 1, "maximum": 500}, "default": 50}]}"#;

    fn definitions() -> Vec<Definition> {
        parse(FILE_TEXT, 16_384).unwrap()
    }

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    #[test]
    fn a_file_parses_to_its_definitions() {
        let found = definitions();
        assert_eq!(found.len(), 2);
        assert_eq!(found[1].key, "batch.size");
        assert_eq!(
            Value::Object(defaults(&found)),
            json!({"region": "eu", "batch.size": 50})
        );
    }

    #[test]
    fn a_bad_file_is_refused_with_its_key() {
        let twice = FILE_TEXT.replace("batch.size", "region");
        assert_eq!(parse(&twice, 16_384).unwrap_err().code, "unique");
        let default = FILE_TEXT.replace("\"default\": 50", "\"default\": 0");
        let problem = parse(&default, 16_384).unwrap_err();
        assert_eq!((problem.key.as_deref(), problem.code), (Some("batch.size"), "minValue"));
        let keyword = FILE_TEXT.replace("\"minimum\": 1", "\"$ref\": \"#\"");
        assert_eq!(parse(&keyword, 16_384).unwrap_err().key.as_deref(), Some("batch.size"));
        let secret = FILE_TEXT.replace(
            "\"displayName\": \"Region\"",
            "\"displayName\": \"Region\", \"secret\": true",
        );
        assert_eq!(
            parse(&secret, 16_384).unwrap_err().key,
            None,
            "a definition marks nothing secret"
        );
        assert_eq!(parse("{", 16_384).unwrap_err().code, "format");
        assert_eq!(parse(FILE_TEXT, 8).unwrap_err().code, "maxBytes");
    }

    /// Spec p4/04 C21.
    #[test]
    fn resolve_overlays_defaults() {
        let defaults = json!({"region": "eu", "batch.size": 50});
        assert_eq!(resolve(&defaults, &json!({})), defaults);
        assert_eq!(
            resolve(&defaults, &json!({"region": "us"})),
            json!({"region": "us", "batch.size": 50})
        );
        // A value whose definition is gone is never sent.
        assert_eq!(resolve(&defaults, &json!({"gone": 1})), defaults);
        assert_eq!(resolve(&Value::Null, &Value::Null), json!({}));
    }

    #[test]
    fn values_are_checked_against_their_definitions() {
        let found = definitions();
        assert!(check_values(&found, &object(json!({"region": "us", "batch.size": 500}))).is_empty());
        let problems = check_values(&found, &object(json!({"region": "asia", "nope": 1, "batch.size": "x"})));
        let codes: Vec<(&str, &str)> = problems.iter().map(|p| (p.key.as_deref().unwrap(), p.code)).collect();
        assert_eq!(
            codes,
            [("region", "enum"), ("nope", "unknownKey"), ("batch.size", "type")]
        );
        assert!(
            problems.iter().all(|p| !p.detail.contains("asia")),
            "a detail never holds the value"
        );
    }

    /// Spec p4/04 C20.
    #[test]
    fn an_upgrade_drops_removed_keys() {
        let found = definitions();
        let own = object(json!({"region": "us", "legacy": true}));
        assert_eq!(Value::Object(kept(&found, &own)), json!({"region": "us"}));
        let (entries, blockers) = section(&found, &own);
        assert!(blockers.is_empty());
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0]["set"], json!(true));
        assert_eq!(
            entries[1],
            json!({"key": "batch.size", "displayName": "Batch size", "default": 50, "set": false, "value": null, "dropped": false})
        );
        assert_eq!(entries[2]["key"], json!("legacy"));
        assert_eq!(entries[2]["dropped"], json!(true));
    }

    /// Spec p4/04 C20.
    #[test]
    fn a_refused_value_blocks_the_upgrade() {
        let found = definitions();
        let (_, blockers) = section(&found, &object(json!({"batch.size": 1000})));
        assert_eq!(blockers.len(), 1);
        assert_eq!(blockers[0].code, "MODULE_SETTING_VALUE_INVALID");
        assert_eq!(
            blockers[0].meta,
            Some(json!({"key": "batch.size", "constraint": "maxValue"}))
        );
    }
}
