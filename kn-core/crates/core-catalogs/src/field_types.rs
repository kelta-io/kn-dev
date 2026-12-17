//! The `field-types` catalog (spec p1/03 → Field-type catalog contract; C6; spec p2/05 → Catalog
//! entry contract). One entry per field type: its key (today's `FieldType` name, R24), storage
//! type and parameters, type rules (`validation`, `schema`), companions, entry-level `unique`,
//! input aliases, renderer and search behavior. Core entries are records of the core package
//! (`metadata/system/records/field-types.json`), installed into every tenant (Q18); a tenant
//! adds its own `CUSTOM_` entries (spec p2/05 → Tenant field types contract). A catalog is built
//! from them; every entry is checked the same way ([`FieldTypeEntry::problems`]).

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::codec::Codec;
use crate::json_schema;
use crate::storage::{StorageConfig, StorageType};

/// The backtrack limit of the catalog's own checks: patterns and schemas compile once here, and
/// a field checks values under the live limit (spec p1/03 Q16).
const CHECK_BACKTRACK_LIMIT: usize = 1_000_000;

/// At most this many companions per entry (spec p2/05 D2).
pub const MAX_COMPANIONS: usize = 4;

/// The storage types a companion may have (spec p2/05 → Catalog entry contract).
pub const COMPANION_STORAGE: [StorageType; 9] = [
    StorageType::String,
    StorageType::Text,
    StorageType::Integer,
    StorageType::Float,
    StorageType::Decimal,
    StorageType::Boolean,
    StorageType::Date,
    StorageType::Datetime,
    StorageType::Uuid,
];

/// Validation rules: a field's own (`validation` in a package file, `constraints` on a field
/// row) or an entry's type rules (spec p2/05 C1).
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

    /// The problems of these rules on a value of `storage` (spec p2/05: lengths and `pattern` on
    /// `string` and `text`, values on `integer`, `float` and `decimal`; a pattern compiles).
    pub fn problems(&self, storage: StorageType) -> Vec<String> {
        let mut problems = Vec::new();
        let text = matches!(storage, StorageType::String | StorageType::Text);
        let number = matches!(
            storage,
            StorageType::Integer | StorageType::Float | StorageType::Decimal
        );
        if !text && (self.min_length.is_some() || self.max_length.is_some() || self.pattern.is_some()) {
            problems.push(format!(
                "minLength, maxLength and pattern apply to string and text, not {storage}"
            ));
        }
        if !number && (self.min_value.is_some() || self.max_value.is_some()) {
            problems.push(format!(
                "minValue and maxValue apply to integer, float and decimal, not {storage}"
            ));
        }
        if let Some(pattern) = &self.pattern
            && let Err(e) = compile_pattern(pattern, CHECK_BACKTRACK_LIMIT)
        {
            problems.push(format!("pattern does not compile: {e}"));
        }
        problems
    }
}

/// A pattern that must match the whole value, as Java's `matches()` does (spec p1/03 Q16).
pub fn compile_pattern(source: &str, backtrack_limit: usize) -> Result<fancy_regex::Regex, String> {
    fancy_regex::RegexBuilder::new(&format!(r"\A(?:{source})\z"))
        .backtrack_limit(backtrack_limit)
        .build()
        .map_err(|e| e.to_string())
}

/// A value a field type stores in its own column beside the field's value (spec p2/05 → Companion
/// contract): column `<column>_<suffix>`, served as the attribute `<field>_<suffix>`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Companion {
    /// The column and attribute suffix, unique within the entry.
    #[schemars(regex(pattern = r"^[a-z][a-z0-9_]{0,19}$"))]
    pub suffix: String,
    /// Label.
    #[schemars(length(max = 100))]
    pub display_name: String,
    /// The storage type of the companion column: not `json`, `vector`, `bytes` or `reference`.
    pub storage_type: StorageType,
    /// The storage parameters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_config: Option<StorageConfig>,
    /// The companion's type rules; a failure answers `400 type`, detail `Invalid type, expected
    /// <KEY>.<suffix>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation: Option<ValidationRules>,
}

impl Companion {
    /// The storage parameters, defaults when none.
    pub fn config(&self) -> StorageConfig {
        self.storage_config.clone().unwrap_or_default()
    }
}

/// `^[a-z][a-z0-9_]{0,19}$`.
fn is_suffix(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && s.len() <= 20
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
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

/// The one behavior code recognises in a field type (kn-dev spec p10/11 C3): a closed enum, so
/// a tenant's choices stay data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Behavior {
    /// No behavior beyond the storage and the rules.
    None,
    /// `DEFINED_VALUES`: the value is `{set, values}` judged against a definition set.
    DefinedValues,
}

/// One `field-types` record (`kn-protocol/schemas/metadata/field-type.v1.schema.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(title = "A field-types record (spec p1/03 → Kernel contract, Field-type catalog contract)")]
#[schemars(extend(
    "if" = serde_json::json!({"required":["computed"],"properties":{"computed":{"const":true}}}),
    "then" = serde_json::json!({
        "not":{"required":["storageType"]},
        "properties":{
            "storageConfig":{"type":"null"}, "validation":{"type":"null"}, "schema":{"type":"null"}, "codec":{"type":"null"},
            "companions":{"type":["array","null"],"maxItems":0}, "relationship":{"type":"null"},
            "unique":{"enum":[false,null]}, "search":{"enum":["none",null]}
        }
    }),
    "else" = serde_json::json!({"required":["storageType"]})
))]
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
    /// A computed logical entry has no physical storage type.
    #[serde(default, skip_serializing_if = "is_false")]
    pub computed: bool,
    /// The platform derives the value: record history keeps it out of snapshots, `changedFields`
    /// and `_diff` (spec p2/30). True on computed entries and on stored rollups, which `computed`
    /// does not cover.
    #[serde(default, skip_serializing_if = "is_false")]
    pub platform_derived: bool,
    /// The physical storage type; absent only for a computed entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "StorageType")]
    pub storage_type: Option<StorageType>,
    /// The storage parameters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_config: Option<StorageConfig>,
    /// Type rules: checked on every value of every field of the type, before and independently
    /// of the field's own rules (spec p2/05 C1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation: Option<ValidationRules>,
    /// Extra columns a field of the type stores beside its value, each served as its own
    /// attribute (spec p2/05 → Companion contract).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 4))]
    pub companions: Option<Vec<Companion>>,
    /// Every field of the type gets a unique index, whatever its own `uniqueConstraint`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique: Option<bool>,
    /// On a `json` entry: a JSON Schema of spec p1/04's subset every value must meet (a type
    /// rule, spec p2/05 D16).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<Value>,
    /// On a `json` entry without `schema`: the value codec that imports, checks, serves and
    /// gives the text of its values (kn-dev spec ops/ui-portability R27, R29).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec: Option<Codec>,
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
    /// The behavior code recognises (kn-dev spec p10/11 C3), `none` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behavior: Option<Behavior>,
}

impl FieldTypeEntry {
    /// Whether the platform derives the value (spec p2/30): a computed entry always does.
    pub fn is_platform_derived(&self) -> bool {
        self.computed || self.platform_derived
    }

    /// The storage parameters, defaults when none.
    pub fn config(&self) -> StorageConfig {
        self.storage_config.clone().unwrap_or_default()
    }

    /// The type rules, empty when none.
    pub fn type_rules(&self) -> ValidationRules {
        self.validation.clone().unwrap_or_default()
    }

    /// The companions, in order.
    pub fn companions(&self) -> &[Companion] {
        self.companions.as_deref().unwrap_or_default()
    }

    /// Whether every field of the type is unique.
    pub fn is_unique(&self) -> bool {
        self.unique == Some(true)
    }

    /// Whether the type holds defined values (kn-dev spec p10/11 R9).
    pub fn is_defined_values(&self) -> bool {
        self.behavior == Some(Behavior::DefinedValues)
    }

    /// Whether new fields may take the type.
    pub fn is_active(&self) -> bool {
        self.active != Some(false)
    }

    /// The problems of this entry, core or tenant alike (spec p2/05 → Catalog entry contract):
    /// `storageConfig` keys fit the storage type, the type rules fit it and compile, `schema`
    /// only on a `json` entry and compiling against the subset, and the same for each companion.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.computed {
            if self.storage_type.is_some() {
                problems.push("computed entries have no storageType".to_owned());
            }
            if self.storage_config.is_some() {
                problems.push("computed entries have no storageConfig".to_owned());
            }
            if !self.companions().is_empty() {
                problems.push("computed entries have no companions".to_owned());
            }
            if self.relationship.is_some() {
                problems.push("computed entries have no relationship".to_owned());
            }
            if self.is_unique() {
                problems.push("computed entries cannot be unique".to_owned());
            }
            if self.search.is_some_and(|mode| mode != SearchMode::None) {
                problems.push("computed entries cannot be searched".to_owned());
            }
            if self.validation.is_some() || self.schema.is_some() || self.codec.is_some() {
                problems.push("computed entries have no storage validation, schema or codec".to_owned());
            }
        } else if self.storage_type.is_none() {
            problems.push("stored entries require storageType".to_owned());
        }
        for p in self
            .storage_type
            .into_iter()
            .flat_map(|storage| config_problems(storage, self.storage_config.as_ref()))
        {
            problems.push(format!("storageConfig: {p}"));
        }
        for p in self
            .storage_type
            .into_iter()
            .flat_map(|storage| self.type_rules().problems(storage))
        {
            problems.push(format!("validation: {p}"));
        }
        if let Some(schema) = &self.schema {
            if self.storage_type == Some(StorageType::Json) {
                for p in json_schema::check_schema(schema, CHECK_BACKTRACK_LIMIT) {
                    problems.push(p);
                }
            } else {
                problems.push("schema: only a json entry has a schema".to_owned());
            }
        }
        if self.codec.is_some() {
            if self.storage_type != Some(StorageType::Json) {
                problems.push("codec: only a json entry has a codec".to_owned());
            }
            if self.schema.is_some() {
                problems.push("codec: an entry with a codec has no schema; the codec checks its values".to_owned());
            }
            if !self.companions().is_empty() {
                problems.push("codec: an entry with a codec has no companions".to_owned());
            }
        }
        if self.companions().len() > MAX_COMPANIONS {
            problems.push(format!("companions: at most {MAX_COMPANIONS}"));
        }
        let mut suffixes = BTreeSet::new();
        for companion in self.companions() {
            let at = format!("companion {}", companion.suffix);
            if !is_suffix(&companion.suffix) {
                problems.push(format!("{at}: the suffix must match ^[a-z][a-z0-9_]{{0,19}}$"));
            }
            if !suffixes.insert(companion.suffix.as_str()) {
                problems.push(format!("{at}: the suffix is listed twice"));
            }
            if companion.display_name.chars().count() > 100 {
                problems.push(format!("{at}: displayName is longer than 100"));
            }
            if !COMPANION_STORAGE.contains(&companion.storage_type) {
                problems.push(format!(
                    "{at}: storage type {} cannot be a companion's",
                    companion.storage_type
                ));
            }
            for p in config_problems(companion.storage_type, companion.storage_config.as_ref()) {
                problems.push(format!("{at}: storageConfig: {p}"));
            }
            for p in companion
                .validation
                .clone()
                .unwrap_or_default()
                .problems(companion.storage_type)
            {
                problems.push(format!("{at}: validation: {p}"));
            }
        }
        problems
    }
}

/// The problems of `config` on `storage`: `maxLength` and `many` on `string`, `bits` 32 or 64 on
/// `integer`, `precision` 1–38 and `scale` 0–`precision` on `decimal`, `dimension` on `vector`.
fn config_problems(storage: StorageType, config: Option<&StorageConfig>) -> Vec<String> {
    let Some(config) = config else {
        return Vec::new();
    };
    let mut problems = Vec::new();
    let only = |set: bool, name: &str, on: StorageType, problems: &mut Vec<String>| {
        if set && storage != on {
            problems.push(format!("{name} applies to {on}, not {storage}"));
        }
    };
    only(
        config.max_length.is_some(),
        "maxLength",
        StorageType::String,
        &mut problems,
    );
    only(config.many, "many", StorageType::String, &mut problems);
    only(config.bits.is_some(), "bits", StorageType::Integer, &mut problems);
    only(
        config.precision.is_some(),
        "precision",
        StorageType::Decimal,
        &mut problems,
    );
    only(config.scale.is_some(), "scale", StorageType::Decimal, &mut problems);
    only(
        config.dimension.is_some(),
        "dimension",
        StorageType::Vector,
        &mut problems,
    );
    if let Some(bits) = config.bits
        && bits != 32
        && bits != 64
    {
        problems.push("bits must be 32 or 64".to_owned());
    }
    if storage == StorageType::Decimal {
        let (precision, scale) = (config.precision(), config.scale());
        if !(1..=38).contains(&precision) {
            problems.push("precision must be 1 to 38".to_owned());
        }
        if scale > precision {
            problems.push("scale must be 0 to precision".to_owned());
        }
    }
    problems
}

impl FieldTypeEntry {
    /// The Postgres column type of a field of this type.
    pub fn column_type(&self) -> Option<String> {
        self.storage_type.map(|storage| storage.column_type(&self.config()))
    }
}

/// The catalog: entries by key, and every accepted input name.
#[derive(Clone, Debug, Default)]
pub struct FieldTypeCatalog {
    by_key: BTreeMap<String, FieldTypeEntry>,
    inputs: BTreeMap<String, String>,
    /// The currencies of the tenant whose fields resolve against this catalog (kn-dev spec p10/03
    /// R12), read with its definitions; `None` is the pod's packaged table.
    currencies: Option<std::sync::Arc<crate::money::CurrencyTable>>,
}

impl FieldTypeCatalog {
    /// A catalog of `entries`. Every problem is listed: a key twice, an alias that is another
    /// key or names two keys, a reference entry without a relationship or a relationship on a
    /// non-reference entry, and each entry's own [`FieldTypeEntry::problems`].
    pub fn new(entries: impl IntoIterator<Item = FieldTypeEntry>) -> Result<Self, Vec<String>> {
        let mut problems = Vec::new();
        let mut catalog = Self::default();
        for entry in entries {
            for p in entry.problems() {
                problems.push(format!("field type {}: {p}", entry.key));
            }
            match (entry.storage_type, entry.relationship) {
                (Some(StorageType::Reference), None) => {
                    problems.push(format!(
                        "field type {}: a reference entry needs a relationship",
                        entry.key
                    ));
                }
                (t, Some(_)) if t != Some(StorageType::Reference) => {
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

    /// This catalog with the tenant's currencies (kn-dev spec p10/03 R12): its MONEY fields
    /// read their exponents from them.
    #[must_use]
    pub fn with_currencies(&self, table: std::sync::Arc<crate::money::CurrencyTable>) -> Self {
        let mut catalog = self.clone();
        catalog.currencies = Some(table);
        catalog
    }

    /// The tenant's currencies, when this catalog carries them ([`Self::with_currencies`]).
    pub fn currencies(&self) -> Option<std::sync::Arc<crate::money::CurrencyTable>> {
        self.currencies.clone()
    }

    /// This catalog with a tenant's own entries added (spec p2/05 → Tenant field types contract:
    /// keys start with `CUSTOM_`, so they never take a core key; they have no aliases). An entry
    /// whose key is already in the catalog is ignored.
    #[must_use]
    pub fn with_tenant_entries(&self, entries: impl IntoIterator<Item = FieldTypeEntry>) -> Self {
        let mut catalog = self.clone();
        for entry in entries {
            catalog.by_key.entry(entry.key.clone()).or_insert(entry);
        }
        catalog
    }
}

#[cfg(test)]
mod tests;

fn is_false(value: &bool) -> bool {
    !*value
}
