//! Defined values (kn-dev spec p10/11): the pure rules of a `DEFINED_VALUES` field. A set's items
//! (one per key) say what each value of a record is; this module judges `values` against them with
//! the same validator a column field uses ([`crate::validate::check_value`], R17), applies the
//! item conditions (R19), defaults (R20) and the per-key gates (R24–R26), and picks the set a
//! record resolves to (R11). It reads no database: the pipeline stage loads the set and its items
//! and calls it.
//!
//! **Security path** (spec p10/11): the per-key read and write gate lives here.

use std::collections::BTreeSet;

use core_catalogs::{FieldTypeCatalog, FieldTypeEntry, StorageType};
use core_model::{Field, FieldSpec, Pattern};
use serde_json::{Map, Value, json};

use crate::error::FieldError;
use crate::validate::check_value;

/// The `behavior` of the `DEFINED_VALUES` catalog entry (R9, C3).
pub const BEHAVIOR: &str = "defined-values";
/// The catalog key of the field type.
pub const FIELD_TYPE: &str = "DEFINED_VALUES";

/// `400` at the field: a key the set does not define, or one that does not apply (R18, R19).
pub const KEY_UNKNOWN: &str = "definedKeyUnknown";
/// `400` at the field: no set resolves (R11).
pub const NO_SET: &str = "definedNoSet";
/// `400` at `<f>/set`: the client named another set than the server resolved (R13).
pub const SET_MISMATCH: &str = "definedSetMismatch";
/// `400` at the field: the serialized `values` are too large (R4).
pub const VALUES_TOO_LARGE: &str = "definedValuesTooLarge";
/// `400` at an item's `type`: a type an item cannot take (R3).
pub const ITEM_TYPE: &str = "definedItemType";
/// `409` on publish: the set has no item (R6).
pub const SET_EMPTY: &str = "definedSetEmpty";
/// `409` on publish: an item of a filter key has another type than the field declares (R6, R34).
pub const KEY_TYPE_CONFLICT: &str = "definedKeyTypeConflict";

/// Entries whose value the platform assigns, so a client-written key cannot hold one (R3).
const PLATFORM_ASSIGNED: [&str; 1] = ["AUTO_NUMBER"];

/// Whether an item may take a field type (R3): a scalar storage type with a value shape the JSON
/// object carries, not computed, not a reference, not encrypted or secret (R37).
pub fn item_type_allowed(entry: &FieldTypeEntry) -> bool {
    !entry.computed
        && !entry.platform_derived
        && entry.relationship.is_none()
        && entry.codec.is_none()
        && !PLATFORM_ASSIGNED.contains(&entry.key.as_str())
        && matches!(
            entry.storage_type,
            Some(
                StorageType::String
                    | StorageType::Text
                    | StorageType::Integer
                    | StorageType::Float
                    | StorageType::Decimal
                    | StorageType::Boolean
                    | StorageType::Date
                    | StorageType::Datetime
            )
        )
}

/// A condition on the submitted `values` (R19): data, not a formula.
#[derive(Clone, Debug, PartialEq)]
pub enum Condition {
    /// `{key, op, value}`.
    Test {
        /// Another item's key.
        key: String,
        /// How it is compared.
        op: Op,
        /// What it is compared with (`eq`, `neq`, `in`: an array).
        value: Value,
    },
    /// Every one holds.
    All(Vec<Condition>),
    /// At least one holds.
    Any(Vec<Condition>),
}

/// A condition's operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// Equal.
    Eq,
    /// Not equal.
    Neq,
    /// One of a list.
    In,
    /// Present and not null.
    NotNull,
}

/// The most conditions an `all` or `any` list holds (R19).
pub const MAX_CONDITIONS: usize = 5;

impl Condition {
    /// Reads a condition from its JSON form; the problem when it is malformed.
    pub fn parse(value: &Value) -> Result<Self, String> {
        let object = value.as_object().ok_or("a condition is an object")?;
        for (name, make) in [
            ("all", Condition::All as fn(Vec<Condition>) -> Condition),
            ("any", Condition::Any),
        ] {
            if let Some(list) = object.get(name) {
                let list = list.as_array().ok_or("all and any take a list")?;
                if list.is_empty() || list.len() > MAX_CONDITIONS {
                    return Err(format!("all and any take 1 to {MAX_CONDITIONS} conditions"));
                }
                return list.iter().map(Self::parse).collect::<Result<_, _>>().map(make);
            }
        }
        let key = object
            .get("key")
            .and_then(Value::as_str)
            .ok_or("a condition names a key")?
            .to_owned();
        let op = match object.get("op").and_then(Value::as_str) {
            Some("eq") => Op::Eq,
            Some("neq") => Op::Neq,
            Some("in") => Op::In,
            Some("notNull") => Op::NotNull,
            _ => return Err("op is one of eq, neq, in, notNull".to_owned()),
        };
        let value = object.get("value").cloned().unwrap_or(Value::Null);
        if op == Op::In && !value.is_array() {
            return Err("in takes a list".to_owned());
        }
        Ok(Self::Test { key, op, value })
    }

    /// Every key the condition reads.
    pub fn keys<'a>(&'a self, out: &mut BTreeSet<&'a str>) {
        match self {
            Self::Test { key, .. } => {
                out.insert(key);
            }
            Self::All(list) | Self::Any(list) => list.iter().for_each(|c| c.keys(out)),
        }
    }

    /// Whether it holds over `values` (a missing key is null).
    pub fn holds(&self, values: &Map<String, Value>) -> bool {
        match self {
            Self::All(list) => list.iter().all(|c| c.holds(values)),
            Self::Any(list) => list.iter().any(|c| c.holds(values)),
            Self::Test { key, op, value } => {
                let found = values.get(key).unwrap_or(&Value::Null);
                match op {
                    Op::Eq => same(found, value),
                    Op::Neq => !same(found, value),
                    Op::In => value.as_array().is_some_and(|list| list.iter().any(|v| same(found, v))),
                    Op::NotNull => !found.is_null(),
                }
            }
        }
    }
}

/// Equality of two JSON values with numbers compared as numbers (an item's own type has coerced
/// the submitted one, a condition's literal may be written either way).
fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) if a.is_number() && b.is_number() => x == y,
        _ => a == b,
    }
}

/// One definition (`field-definitions` row) as validation reads it.
#[derive(Clone, Debug)]
pub struct Item {
    /// The key in `values`.
    pub key: String,
    /// The field type key.
    pub type_key: String,
    /// Always required.
    pub required: bool,
    /// The default of a create.
    pub default: Option<Value>,
    /// The item's rules and options, as a field spec's (`validation`, `enumValues`).
    pub spec: FieldSpec,
    /// `visibleWhen`.
    pub visible_when: Option<Condition>,
    /// `requiredWhen`.
    pub required_when: Option<Condition>,
    /// The permission that reads the key; none: the field's own grant.
    pub read_permission: Option<String>,
    /// The permission that writes the key.
    pub write_permission: Option<String>,
    /// Indexed in the search document (R33).
    pub searchable: bool,
}

impl Item {
    /// Reads an item from its record attributes; the problem when it is malformed.
    pub fn from_record(record: &Map<String, Value>) -> Result<Self, String> {
        let text = |name: &str| record.get(name).and_then(Value::as_str).map(str::to_owned);
        let key = text("key").ok_or("an item has a key")?;
        let type_key = text("type").ok_or("an item has a type")?;
        let mut spec = FieldSpec::new(&key, &type_key);
        let mut rules = Map::new();
        for name in ["minLength", "maxLength", "minValue", "maxValue", "pattern"] {
            if let Some(v) = record.get(name).filter(|v| !v.is_null()) {
                rules.insert(name.to_owned(), v.clone());
            }
        }
        if !rules.is_empty() {
            spec.validation = Some(serde_json::from_value(Value::Object(rules)).map_err(|e| e.to_string())?);
        }
        if let Some(options) = record.get("options").and_then(Value::as_array) {
            let values: Vec<String> = options
                .iter()
                .filter(|o| o.get("active").and_then(Value::as_bool).unwrap_or(true))
                .filter_map(|o| o.get("value").and_then(Value::as_str).map(str::to_owned))
                .collect();
            if !values.is_empty() {
                spec.enum_values = Some(values);
            }
        }
        let condition = |name: &str| match record.get(name).filter(|v| !v.is_null()) {
            Some(v) => Condition::parse(v).map(Some).map_err(|e| format!("{name}: {e}")),
            None => Ok(None),
        };
        Ok(Self {
            required: record.get("required").and_then(Value::as_bool).unwrap_or(false),
            default: record.get("defaultValue").filter(|v| !v.is_null()).cloned(),
            visible_when: condition("visibleWhen")?,
            required_when: condition("requiredWhen")?,
            read_permission: text("readPermission"),
            write_permission: text("writePermission"),
            searchable: record.get("searchable").and_then(Value::as_bool).unwrap_or(false),
            key,
            type_key,
            spec,
        })
    }

    /// The column-field form of the item, named by its pointer under `field` so every error
    /// carries `source.pointer` `/data/attributes/<field>/values/<key>` (R18). `required` is the
    /// item's own business (R19), never the validator's: it judges the value a key holds.
    pub fn as_field(&self, field: &str, catalog: &FieldTypeCatalog, backtrack_limit: usize) -> Result<Field, String> {
        let entry = catalog
            .get(&self.type_key)
            .ok_or_else(|| format!("unknown field type {}", self.type_key))?;
        if !item_type_allowed(entry) {
            return Err(format!("{} cannot be an item type", self.type_key));
        }
        let rules = self.spec.rules();
        let pattern = rules
            .pattern
            .as_deref()
            .map(|p| Pattern::compile(p, backtrack_limit))
            .transpose()?;
        let type_rules = entry.type_rules();
        let type_pattern = type_rules
            .pattern
            .as_deref()
            .map(|p| Pattern::compile(p, backtrack_limit))
            .transpose()?;
        let mut spec = self.spec.clone();
        spec.name = format!("{field}/values/{}", self.key);
        Ok(Field {
            id: None,
            spec,
            entry: entry.clone(),
            required: false,
            rules,
            pattern,
            type_rules,
            type_pattern,
            type_schema: entry.schema.clone(),
            column: self.key.clone(),
            audit: false,
            companion_of: None,
            applicable_when: None,
            derive: None,
            currencies: None,
        })
    }

    /// Whether the item applies to `values` (R19).
    pub fn visible(&self, values: &Map<String, Value>) -> bool {
        self.visible_when.as_ref().is_none_or(|c| c.holds(values))
    }

    /// Whether a value is required of `values` (R19).
    pub fn is_required(&self, values: &Map<String, Value>) -> bool {
        self.required || self.required_when.as_ref().is_some_and(|c| c.holds(values))
    }
}

/// A caller's per-key permissions (R24): which named system permissions its profile holds.
pub trait Holds {
    /// Whether the caller holds the catalog permission `name`.
    fn holds(&self, name: &str) -> bool;
}

impl<F: Fn(&str) -> bool> Holds for F {
    fn holds(&self, name: &str) -> bool {
        self(name)
    }
}

/// The value as written: `{set?, values}` (R10), split into the pin the client sent and `values`.
pub fn split(value: &Value) -> Option<(Option<&str>, &Map<String, Value>)> {
    let object = value.as_object()?;
    let values = object.get("values")?.as_object()?;
    Some((object.get("set").and_then(Value::as_str), values))
}

/// The stored form of a field value (R10).
pub fn join(set: Option<&str>, values: Map<String, Value>) -> Value {
    match set {
        Some(set) => json!({"set": set, "values": values}),
        None => json!({"values": values}),
    }
}

/// What judging `values` against a set came to.
#[derive(Debug, Default)]
pub struct Judged {
    /// The values to store: coerced, defaults applied, inapplicable keys dropped.
    pub values: Map<String, Value>,
    /// One entry per failing key (R18).
    pub errors: Vec<FieldError>,
}

/// Validates `submitted` against `items` for the field `field` (R15, R17–R20). `create` applies
/// defaults. Every failing key is reported, in key order, none stops the others.
pub fn judge(
    field: &str,
    items: &[Item],
    catalog: &FieldTypeCatalog,
    backtrack_limit: usize,
    submitted: &Map<String, Value>,
    create: bool,
) -> Judged {
    let mut out = Judged::default();
    let pointer = |key: &str| format!("{field}/values/{key}");
    // Coerce first: conditions read the item's own type (R19).
    let mut fields = std::collections::BTreeMap::new();
    for item in items {
        match item.as_field(field, catalog, backtrack_limit) {
            Ok(f) => {
                fields.insert(item.key.as_str(), f);
            }
            Err(message) => out
                .errors
                .push(FieldError::new(&pointer(&item.key), ITEM_TYPE, message)),
        }
    }
    let mut coerced = Map::new();
    for (key, value) in submitted {
        match fields.get(key.as_str()) {
            Some(f) => {
                coerced.insert(key.clone(), f.coerce(value.clone()));
            }
            None => {
                coerced.insert(key.clone(), value.clone());
            }
        }
    }
    if create {
        for item in items {
            if let (false, Some(default)) = (coerced.contains_key(&item.key), &item.default)
                && let Some(f) = fields.get(item.key.as_str())
            {
                coerced.insert(item.key.clone(), f.coerce(default.clone()));
            }
        }
    }
    let known: BTreeSet<&str> = items.iter().map(|i| i.key.as_str()).collect();
    for key in submitted.keys().filter(|k| !known.contains(k.as_str())) {
        out.errors.push(FieldError::new(
            &pointer(key),
            KEY_UNKNOWN,
            "The set does not define this key",
        ));
    }
    for item in items {
        let key = item.key.as_str();
        let sent = coerced.get(key).filter(|v| !v.is_null());
        if !item.visible(&coerced) {
            if submitted.get(key).is_some_and(|v| !v.is_null()) {
                out.errors.push(FieldError::new(
                    &pointer(key),
                    KEY_UNKNOWN,
                    "This key does not apply to these values",
                ));
            }
            continue;
        }
        let Some(value) = sent else {
            if item.is_required(&coerced) {
                out.errors
                    .push(FieldError::new(&pointer(key), "nullable", "A value is required"));
            }
            continue;
        };
        let Some(f) = fields.get(key) else { continue };
        let before = out.errors.len();
        check_value(f, value, &mut out.errors);
        if out.errors.len() == before {
            out.values.insert(item.key.clone(), value.clone());
        }
    }
    out
}

/// The keys of `values` the caller may read (R25): the others are absent as if the set did not
/// define them.
pub fn readable(items: &[Item], values: &Map<String, Value>, may: &dyn Holds) -> Map<String, Value> {
    values
        .iter()
        .filter(|(key, _)| {
            items
                .iter()
                .find(|i| &i.key == *key)
                .is_none_or(|i| i.read_permission.as_deref().is_none_or(|p| may.holds(p)))
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// The keys `submitted` sends that the caller may not write (R26): the write is refused whole, a
/// value equal to the stored one included.
pub fn forbidden_keys(items: &[Item], submitted: &Map<String, Value>, may: &dyn Holds) -> Vec<String> {
    submitted
        .keys()
        .filter(|key| {
            items
                .iter()
                .find(|i| &i.key == *key)
                .and_then(|i| i.write_permission.as_deref())
                .is_some_and(|p| !may.holds(p))
        })
        .cloned()
        .collect()
}

/// An update's `submitted` with the keys the caller cannot read merged back from `stored`, before
/// validation (R26): a caller cannot erase a key by being unable to see it.
pub fn merge_back_unreadable(
    items: &[Item],
    stored: &Map<String, Value>,
    submitted: &Map<String, Value>,
    may: &dyn Holds,
) -> Map<String, Value> {
    let mut merged = submitted.clone();
    for item in items {
        if item.read_permission.as_deref().is_some_and(|p| !may.holds(p))
            && let Some(value) = stored.get(&item.key)
        {
            merged.insert(item.key.clone(), value.clone());
        }
    }
    merged
}

/// The keys whose value or presence differs between two `values` (R32, `_diff` `meta.keys`).
pub fn changed_keys(before: &Map<String, Value>, after: &Map<String, Value>) -> Vec<String> {
    let all: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    all.into_iter()
        .filter(|k| before.get(*k) != after.get(*k))
        .cloned()
        .collect()
}

/// The text of the searchable keys of `values`, in key order (R33).
pub fn search_text(items: &[Item], values: &Map<String, Value>) -> String {
    let mut parts = Vec::new();
    for item in items.iter().filter(|i| i.searchable) {
        match values.get(&item.key) {
            Some(Value::String(s)) => parts.push(s.clone()),
            Some(Value::Null) | None => {}
            Some(other) => parts.push(other.to_string()),
        }
    }
    parts.join(" ")
}

/// One published set that could resolve a record (R11).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// The set's id.
    pub set: String,
    /// `{key: value}` it serves.
    pub selector: std::collections::BTreeMap<String, String>,
    /// First day (ISO date).
    pub from: String,
    /// Last day, empty: open.
    pub to: Option<String>,
    /// Its version.
    pub version: i64,
    /// Closure depth from the record's node to the set's node: `0` is the node itself; `None`
    /// when the set sits at no ancestor-or-self (never a candidate under `nearest`).
    pub depth: Option<i32>,
}

/// The set a record resolves to (R11): the exact selector (then, with `fallback`, the empty one),
/// effective at `as_of`, the nearest node's, then the highest version. ISO dates compare as text.
pub fn resolve<'a>(
    candidates: &'a [Candidate],
    selector: &std::collections::BTreeMap<String, String>,
    as_of: &str,
    fallback: bool,
    inherit_nearest: bool,
    root_depth_only: impl Fn(&Candidate) -> bool,
) -> Option<&'a Candidate> {
    let pick = |wanted: &std::collections::BTreeMap<String, String>| {
        candidates
            .iter()
            .filter(|c| &c.selector == wanted)
            .filter(|c| c.from.as_str() <= as_of && c.to.as_deref().is_none_or(|to| to >= as_of))
            .filter(|c| {
                if inherit_nearest {
                    c.depth.is_some()
                } else {
                    root_depth_only(c)
                }
            })
            .min_by(|a, b| {
                a.depth
                    .unwrap_or(i32::MAX)
                    .cmp(&b.depth.unwrap_or(i32::MAX))
                    .then(b.version.cmp(&a.version))
            })
    };
    pick(selector).or_else(|| {
        if fallback && !selector.is_empty() {
            pick(&std::collections::BTreeMap::new())
        } else {
            None
        }
    })
}

/// The version a newly published set takes (R6): one above the highest of its `(field, selector)`.
pub fn next_version(existing: impl IntoIterator<Item = i64>) -> i64 {
    existing.into_iter().max().unwrap_or(0) + 1
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn catalog() -> FieldTypeCatalog {
        let mut package = core_model::package::core().unwrap();
        package.platform.clear();
        let registry = core_model::SystemCollectionRegistry::build(
            package,
            Vec::new(),
            &[],
            core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
        )
        .unwrap();
        registry.catalog().clone()
    }

    fn item(value: Value) -> Item {
        Item::from_record(value.as_object().unwrap()).unwrap()
    }

    fn items() -> Vec<Item> {
        vec![
            item(
                json!({"key": "taxId", "type": "STRING", "required": true, "pattern": "[0-9]{3}", "readPermission": "VIEW_SETUP"}),
            ),
            item(json!({"key": "age", "type": "INTEGER", "minValue": 18})),
            item(
                json!({"key": "state", "type": "PICKLIST", "options": [{"value": "CA"}, {"value": "NY"}], "visibleWhen": {"key": "country", "op": "eq", "value": "US"}}),
            ),
            item(json!({"key": "country", "type": "STRING", "defaultValue": "US"})),
            item(
                json!({"key": "reason", "type": "TEXT", "requiredWhen": {"key": "age", "op": "notNull"}, "writePermission": "MANAGE_USERS"}),
            ),
        ]
    }

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    /// R17, R18: one entry per failing key, at its pointer, with the column validator's code.
    #[test]
    fn defined_item_uses_the_column_validator() {
        let judged = judge(
            "details",
            &items(),
            &catalog(),
            1000,
            &obj(json!({"taxId": "12", "age": "17", "bogus": 1})),
            true,
        );
        let mut got: Vec<(String, String)> = judged
            .errors
            .iter()
            .map(|e| (e.field.clone().unwrap(), e.code.clone().unwrap()))
            .collect();
        got.sort();
        assert_eq!(
            got,
            [
                ("details/values/age".to_owned(), "minValue".to_owned()),
                ("details/values/bogus".to_owned(), KEY_UNKNOWN.to_owned()),
                ("details/values/reason".to_owned(), "nullable".to_owned()),
                ("details/values/taxId".to_owned(), "pattern".to_owned()),
            ]
        );
    }

    /// R17, R20: coercion stores the item's type; a default applies on create only.
    #[test]
    fn coerces_and_defaults_on_create_only() {
        let judged = judge(
            "d",
            &items(),
            &catalog(),
            1000,
            &obj(json!({"taxId": "123", "age": "30", "reason": "x"})),
            true,
        );
        assert!(judged.errors.is_empty(), "{:?}", judged.errors);
        assert_eq!(judged.values["age"], json!(30));
        assert_eq!(judged.values["country"], json!("US"));
        let update = judge("d", &items(), &catalog(), 1000, &obj(json!({"taxId": "123"})), false);
        assert!(!update.values.contains_key("country"));
    }

    /// R19: a hidden key may not be sent; a visible one is judged.
    #[test]
    fn visible_when_refuses_a_hidden_key() {
        let hidden = judge(
            "d",
            &items(),
            &catalog(),
            1000,
            &obj(json!({"taxId": "123", "country": "DE", "state": "CA"})),
            true,
        );
        assert_eq!(hidden.errors.len(), 1);
        assert_eq!(hidden.errors[0].code.as_deref(), Some(KEY_UNKNOWN));
        let shown = judge(
            "d",
            &items(),
            &catalog(),
            1000,
            &obj(json!({"taxId": "123", "state": "TX"})),
            true,
        );
        assert_eq!(shown.errors[0].code.as_deref(), Some("enum"));
    }

    /// R24–R26: reads omit; writes name the forbidden keys; unreadable keys merge back.
    #[test]
    fn merge_back_unreadable_keys() {
        let items = items();
        let may = |name: &str| name == "NONE";
        let stored = obj(json!({"taxId": "123", "age": 40}));
        assert_eq!(readable(&items, &stored, &may), obj(json!({"age": 40})));
        assert_eq!(
            forbidden_keys(&items, &obj(json!({"reason": "r", "age": 1})), &may),
            ["reason"]
        );
        let merged = merge_back_unreadable(&items, &stored, &obj(json!({"age": 41})), &may);
        assert_eq!(merged, obj(json!({"age": 41, "taxId": "123"})));
    }

    /// R3: only scalar entries are item types.
    #[test]
    fn allowed_item_types() {
        let catalog = catalog();
        for ok in [
            "STRING",
            "TEXT",
            "INTEGER",
            "LONG",
            "DOUBLE",
            "RATE",
            "BOOLEAN",
            "DATE",
            "DATETIME",
            "PICKLIST",
            "MULTI_PICKLIST",
            "EMAIL",
            "PHONE",
            "URL",
            "PERCENT",
            "EXTERNAL_ID",
        ] {
            assert!(item_type_allowed(catalog.get(ok).unwrap()), "{ok}");
        }
        for no in [
            "LOOKUP",
            "MASTER_DETAIL",
            "FORMULA",
            "AUTO_NUMBER",
            "MONEY",
            "GEOLOCATION",
            "JSON",
            "RICH_TEXT",
            "ROLLUP_SUMMARY",
        ] {
            assert!(!item_type_allowed(catalog.get(no).unwrap()), "{no}");
        }
    }

    fn cand(
        set: &str,
        sel: &[(&str, &str)],
        from: &str,
        to: Option<&str>,
        version: i64,
        depth: Option<i32>,
    ) -> Candidate {
        Candidate {
            set: set.to_owned(),
            selector: sel.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect(),
            from: from.to_owned(),
            to: to.map(str::to_owned),
            version,
            depth,
        }
    }

    /// R11: exact selector, then the default, by period, nearest node, highest version.
    #[test]
    fn resolution_order() {
        let de = [("country", "DE")];
        let sets = vec![
            cand("de1", &de, "2026-01-01", Some("2026-12-31"), 1, Some(0)),
            cand("de2", &de, "2027-01-01", None, 2, Some(0)),
            cand("def", &[], "2026-01-01", None, 1, Some(0)),
            cand("de-far", &de, "2026-01-01", Some("2026-12-31"), 3, Some(2)),
        ];
        let want: BTreeMap<String, String> = [("country".to_owned(), "DE".to_owned())].into();
        let at = |as_of: &str, fallback: bool, selector: &BTreeMap<String, String>| {
            resolve(&sets, selector, as_of, fallback, true, |_| true).map(|c| c.set.as_str())
        };
        assert_eq!(at("2026-06-01", true, &want), Some("de1"), "the nearest node wins");
        assert_eq!(at("2027-06-01", true, &want), Some("de2"));
        let fr: BTreeMap<String, String> = [("country".to_owned(), "FR".to_owned())].into();
        assert_eq!(at("2026-06-01", true, &fr), Some("def"), "the default is the fallback");
        assert_eq!(at("2026-06-01", false, &fr), None);
        assert_eq!(at("2025-06-01", true, &want), None, "before every period");
        assert_eq!(next_version([1, 3, 2]), 4);
        assert_eq!(next_version([]), 1);
    }

    #[test]
    fn conditions_parse_and_hold() {
        let c = Condition::parse(
            &json!({"all": [{"key": "a", "op": "in", "value": [1, 2]}, {"key": "b", "op": "notNull"}]}),
        )
        .unwrap();
        assert!(c.holds(&obj(json!({"a": 2, "b": "x"}))));
        assert!(!c.holds(&obj(json!({"a": 3, "b": "x"}))));
        assert!(Condition::parse(&json!({"key": "a", "op": "in", "value": 1})).is_err());
        assert!(Condition::parse(&json!({"all": []})).is_err());
    }
}
