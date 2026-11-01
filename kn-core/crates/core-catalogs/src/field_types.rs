//! The `field-types` catalog (spec p1/03 → Field-type catalog contract; C6). One entry per field
//! type: its key (today's `FieldType` name, R24), storage type and parameters, default
//! validation, input aliases and renderer. Entries are records of the core package
//! (`metadata/system/records/field-types.json`), installed into every tenant (Q18); a catalog
//! is built from them. Phase 1 ships the basic types (Q5).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::storage::{StorageConfig, StorageType};

/// Validation rules: a field's own (`validation` in a package file, `constraints` on a field
/// row) or an entry's defaults.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ValidationRules {
    /// Shortest string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_length: Option<u32>,
    /// Longest string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<u32>,
    /// Smallest number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_value: Option<f64>,
    /// Largest number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_value: Option<f64>,
    /// A pattern the whole string must match (spec p1/03 Q16: `fancy-regex` syntax).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
}

impl ValidationRules {
    /// `true` when no rule is set.
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    /// These rules over `defaults`: a rule set here wins.
    #[must_use]
    pub fn over(&self, defaults: &ValidationRules) -> ValidationRules {
        ValidationRules {
            min_length: self.min_length.or(defaults.min_length),
            max_length: self.max_length.or(defaults.max_length),
            min_value: self.min_value.or(defaults.min_value),
            max_value: self.max_value.or(defaults.max_value),
            pattern: self.pattern.clone().or_else(|| defaults.pattern.clone()),
        }
    }
}

/// The relationship of a reference entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Relationship {
    /// Optional; a deleted target clears it (`ON DELETE SET NULL`).
    Lookup,
    /// Required by default; a deleted target deletes the child (`ON DELETE CASCADE`).
    MasterDetail,
}

impl Relationship {
    /// `LOOKUP` or `MASTER_DETAIL`.
    pub fn as_str(self) -> &'static str {
        match self {
            Relationship::Lookup => "LOOKUP",
            Relationship::MasterDetail => "MASTER_DETAIL",
        }
    }
}

/// Search behavior (Phase 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SearchMode {
    /// Not indexed for search.
    None,
    /// Full-text indexed.
    Fulltext,
    /// Exact-match indexed.
    Exact,
}

/// One `field-types` record (`kn-protocol/schemas/metadata/field-type.v1.schema.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(title = "A field-types record (spec p1/03 → Kernel contract, Field-type catalog contract)")]
pub struct FieldTypeEntry {
    /// The catalog key, today's `FieldType` name; the natural key.
    #[schemars(regex(pattern = r"^[A-Z][A-Z0-9_]*$"), length(max = 50))]
    pub key: String,
    /// Label.
    #[schemars(length(max = 100))]
    pub display_name: String,
    /// What the type is for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 500))]
    pub description: Option<String>,
    /// The storage type it is built on.
    pub storage_type: StorageType,
    /// The storage parameters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_config: Option<StorageConfig>,
    /// Default validation, under a field's own rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation: Option<ValidationRules>,
    /// Input names accepted for this key besides the key itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aliases: Option<Vec<String>>,
    /// On reference entries only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relationship: Option<Relationship>,
    /// UI control key (slice 11's catalog).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderer: Option<String>,
    /// Formatter key (Phase 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formatter: Option<String>,
    /// Masking default (Phase 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub masking: Option<serde_json::Value>,
    /// Search behavior (Phase 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<SearchMode>,
    /// Inactive entries take no new fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
}

impl FieldTypeEntry {
    /// The storage parameters, defaults when none.
    pub fn config(&self) -> StorageConfig {
        self.storage_config.clone().unwrap_or_default()
    }

    /// The default validation, empty when none.
    pub fn default_validation(&self) -> ValidationRules {
        self.validation.clone().unwrap_or_default()
    }

    /// The Postgres column type of a field of this type.
    pub fn column_type(&self) -> String {
        self.storage_type.column_type(&self.config())
    }
}

/// The catalog: entries by key, and every accepted input name.
#[derive(Clone, Debug, Default)]
pub struct FieldTypeCatalog {
    by_key: BTreeMap<String, FieldTypeEntry>,
    inputs: BTreeMap<String, String>,
}

impl FieldTypeCatalog {
    /// A catalog of `entries`. Every problem is listed: a key twice, an alias that is another
    /// key or names two keys, a reference entry without a relationship or a relationship on a
    /// non-reference entry.
    pub fn new(entries: impl IntoIterator<Item = FieldTypeEntry>) -> Result<Self, Vec<String>> {
        let mut problems = Vec::new();
        let mut catalog = Self::default();
        for entry in entries {
            match (entry.storage_type, entry.relationship) {
                (StorageType::Reference, None) => {
                    problems.push(format!(
                        "field type {}: a reference entry needs a relationship",
                        entry.key
                    ));
                }
                (t, Some(_)) if t != StorageType::Reference => {
                    problems.push(format!(
                        "field type {}: only a reference entry has a relationship",
                        entry.key
                    ));
                }
                _ => {}
            }
            if catalog.by_key.contains_key(&entry.key) {
                problems.push(format!("field type {} is listed twice", entry.key));
                continue;
            }
            catalog.by_key.insert(entry.key.clone(), entry);
        }
        for entry in catalog.by_key.values() {
            for alias in entry.aliases.iter().flatten() {
                if alias != &entry.key && catalog.by_key.contains_key(alias) {
                    problems.push(format!("field type {}: alias {alias} is another key", entry.key));
                } else if let Some(other) = catalog.inputs.get(alias)
                    && other != &entry.key
                {
                    problems.push(format!("field type {}: alias {alias} also names {other}", entry.key));
                } else {
                    catalog.inputs.insert(alias.clone(), entry.key.clone());
                }
            }
        }
        if problems.is_empty() {
            Ok(catalog)
        } else {
            Err(problems)
        }
    }

    /// The entry of a canonical key.
    pub fn get(&self, key: &str) -> Option<&FieldTypeEntry> {
        self.by_key.get(key)
    }

    /// The entry an input names: a key as written or one of its aliases (R24: `number` →
    /// `DOUBLE`, `object` and `array` → `JSON`, `reference` → `MASTER_DETAIL`, `string` →
    /// `STRING`). Slice 07's field API resolves `type` with it. Tenant entries join the catalog
    /// in Phase 2.
    pub fn resolve(&self, input: &str) -> Option<&FieldTypeEntry> {
        self.by_key
            .get(input)
            .or_else(|| self.inputs.get(input).and_then(|key| self.by_key.get(key)))
    }

    /// Every entry, by key.
    pub fn entries(&self) -> impl Iterator<Item = &FieldTypeEntry> {
        self.by_key.values()
    }
}

#[cfg(test)]
mod tests;
