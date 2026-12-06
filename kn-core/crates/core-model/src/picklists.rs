//! Picklist configuration and record validation (spec p2/15). Values are exact machine
//! strings; labels and presentation never enter record storage.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

// Global natural keys accept both tenant underscores and system hyphens (protocol typeName).
fn source_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(),Some(c) if c.is_ascii_lowercase())
        && name.len() <= 100
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
}

fn yes() -> bool {
    true
}

/// One ordered option. Defaults are resolved without rewriting the configuration item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OptionValue {
    /// Stable machine value.
    pub value: String,
    /// Display label; missing means the machine value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Whether a record may newly select this option.
    #[serde(default = "yes")]
    pub active: bool,
    /// Optional presentation color, drawn as the badge's dot only (kn-dev spec ops/ui-ledger C5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Optional status tone: the badge's tint and text (kn-dev spec ops/ui-ledger R5, C5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<Tone>,
    /// Optional icon of the set (kn-dev spec p8/14 R11), drawn before the label in place of the
    /// dot. Checked on write (`iconUnknown`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// A picklist value's status tone (kn-dev spec ops/ui-ledger R5): a closed set, so contrast
/// always holds; `@kn/ui`'s `TONES`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    /// Done, won, healthy.
    Success,
    /// In progress.
    Info,
    /// Needs attention.
    Warning,
    /// Failed, lost, blocked.
    Danger,
    /// No status meaning.
    Neutral,
}

/// A dependency whitelist controlled by a scalar field of this collection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    /// Controller name, scoped through the field's collection reference.
    pub field: String,
    /// Controller machine value to allowed dependent values.
    pub mapping: BTreeMap<String, Vec<String>>,
}

/// The embedded configuration. Semantic validation checks source exclusivity and defaults.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Picklist {
    /// Field-owned options, in display order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<OptionValue>>,
    /// Shared tenant natural key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global: Option<String>,
    /// Unknown strings are refused by default; global references cannot override this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restricted: Option<bool>,
    /// Optional controller whitelist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dependency: Option<Dependency>,
    /// The field is the record's stage or status (kn-dev spec ops/ui-ledger R23): the default
    /// record page draws it as a badge and a stage path. Presentation only; no record rule reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<bool>,
}

/// The first option configuration defect. Unicode scalar counts match JSON Schema lengths.
pub fn options_error(options: &[OptionValue]) -> Option<String> {
    let mut seen = BTreeSet::new();
    for option in options {
        if !(1..=255).contains(&option.value.chars().count()) {
            return Some("Option value must contain 1–255 Unicode scalar values".into());
        }
        if !seen.insert(&option.value) {
            return Some("Duplicate option machine value".into());
        }
        if option
            .label
            .as_ref()
            .is_some_and(|v| !(1..=255).contains(&v.chars().count()))
        {
            return Some("Option label must contain 1–255 Unicode scalar values".into());
        }
        if option.color.as_ref().is_some_and(|v| {
            v.len() != 7 || !v.starts_with('#') || !v.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
        }) {
            return Some("Option color must be # followed by six hexadecimal digits".into());
        }
    }
    None
}

impl Picklist {
    /// Local syntax/semantics; references and dependency cycles are checked transactionally.
    pub fn config_error(&self) -> Option<String> {
        if self.values.is_some() == self.global.is_some() {
            return Some("Picklist requires exactly one of values or global".into());
        }
        if self.global.as_deref().is_some_and(|name| !source_name(name)) {
            return Some("Global picklist name must use the collection-name grammar".into());
        }
        if self.global.is_some() && self.restricted.is_some() {
            return Some("Global picklists do not allow local overrides".into());
        }
        if let Some(options) = &self.values
            && let Some(error) = options_error(options)
        {
            return Some(error);
        }
        if let Some(dependency) = &self.dependency {
            if !crate::registry::is_field_name(&dependency.field) {
                return Some("Controller must use the field-name grammar".into());
            }
            for values in dependency.mapping.values() {
                let mut seen = BTreeSet::new();
                if values.iter().any(|v| !seen.insert(v)) {
                    return Some("Duplicate dependency mapping item".into());
                }
            }
        }
        None
    }

    /// Record membership; retirement exemption is limited to exact values on this record.
    /// The caller checks JSON types before calling this method.
    pub fn selection_error(
        &self,
        value: &Value,
        before: Option<&Value>,
        many: bool,
        required: bool,
    ) -> Option<&'static str> {
        if value.is_null() {
            return required.then_some("A value is required");
        }
        let selected: Vec<&str> = if many {
            let Some(values) = value.as_array() else {
                return Some("Expected an array of strings");
            };
            let Some(values) = values.iter().map(Value::as_str).collect::<Option<Vec<_>>>() else {
                return Some("Expected an array of strings");
            };
            values
        } else {
            let Some(value) = value.as_str() else {
                return Some("Expected a string");
            };
            vec![value]
        };
        if required && selected.is_empty() {
            return Some("A value is required");
        }
        let options: BTreeMap<&str, &OptionValue> = self
            .values
            .iter()
            .flatten()
            .map(|option| (option.value.as_str(), option))
            .collect();
        let retained_values: BTreeSet<&str> = match before {
            Some(Value::Array(values)) if many => values.iter().filter_map(Value::as_str).collect(),
            Some(Value::String(value)) if !many => std::iter::once(value.as_str()).collect(),
            _ => BTreeSet::new(),
        };
        let mut seen = BTreeSet::new();
        for value in selected {
            if value.is_empty() {
                return Some("Empty string is not a selectable option");
            }
            if !seen.insert(value) {
                return Some("Duplicate picklist selection");
            }
            let option = options.get(value);
            let retained = retained_values.contains(value);
            match option {
                Some(option) if !option.active && !retained => return Some("Inactive option cannot be newly selected"),
                None if self.restricted.unwrap_or(true) => return Some("Value is not in the picklist"),
                _ => {}
            }
        }
        None
    }

    /// Whitelist over final merged record values, including unrestricted sources.
    pub fn dependency_allows(&self, controller: &Value, value: &Value) -> bool {
        let Some(dependency) = &self.dependency else {
            return true;
        };
        if value.is_null() || value.as_array().is_some_and(Vec::is_empty) {
            return true;
        }
        let allowed: Option<BTreeSet<&str>> = controller
            .as_str()
            .and_then(|key| dependency.mapping.get(key))
            .map(|values| values.iter().map(String::as_str).collect());
        let permits = |v: &Value| {
            v.as_str()
                .is_some_and(|v| allowed.as_ref().is_some_and(|a| a.contains(v)))
        };
        match value {
            Value::Array(values) => values.iter().all(permits),
            _ => permits(value),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;
    fn config() -> Picklist {
        serde_json::from_value(json!({"values":[{"value":"open"},{"value":"retired","active":false}]})).unwrap()
    }
    #[test]
    fn inactive_exemption_is_record_local_and_preserves_multi_order() {
        let config = config();
        assert!(config.selection_error(&json!("retired"), None, false, false).is_some());
        assert!(
            config
                .selection_error(&json!("retired"), Some(&json!("retired")), false, false)
                .is_none()
        );
        assert!(
            config
                .selection_error(&json!(["retired", "open"]), Some(&json!(["retired"])), true, false)
                .is_none()
        );
        assert!(
            config
                .selection_error(&json!(["retired"]), Some(&json!(["open"])), true, false)
                .is_some()
        );
        assert!(
            config
                .selection_error(&json!(["open", "open"]), None, true, false)
                .is_some()
        );
        assert!(config.selection_error(&json!([7]), None, true, false).is_some());
    }
    #[test]
    fn strict_sources_lengths_and_unicode_options() {
        assert!(config().config_error().is_none());
        for value in [
            json!({"values":[],"global":"x"}),
            json!({"global":"x","restricted":true}),
            json!({"global":""}),
            json!({"values":[],"dependency":{"field":"bad.field","mapping":{}}}),
            json!({"values":[{"value":"same"},{"value":"same"}]}),
            json!({"values":[{"value":"x","color":"red"}]}),
        ] {
            assert!(
                serde_json::from_value::<Picklist>(value)
                    .unwrap()
                    .config_error()
                    .is_some()
            );
        }
        assert!(serde_json::from_value::<Picklist>(json!({"values":[],"sorted":true})).is_err());
        let options = vec![OptionValue {
            value: "🚀".repeat(255),
            label: None,
            active: true,
            color: None,
            tone: None,
            icon: None,
        }];
        assert!(options_error(&options).is_none());
    }
    /// Kn-dev spec ops/ui-ledger C5: `tone` is one of the five tones and nothing else; it is
    /// optional and sits beside a free `color` (drawn as a dot only).
    #[test]
    fn tone_is_a_closed_enum() {
        let parsed: Picklist = serde_json::from_value(json!({"values":[
            {"value":"won","tone":"success","color":"#1c6b45"},
            {"value":"open","tone":"info"},
            {"value":"stuck","tone":"warning"},
            {"value":"lost","tone":"danger"},
            {"value":"other","tone":"neutral"},
            {"value":"plain"}
        ]}))
        .unwrap();
        let tones: Vec<Option<Tone>> = parsed.values.unwrap().iter().map(|v| v.tone).collect();
        assert_eq!(
            tones,
            [
                Some(Tone::Success),
                Some(Tone::Info),
                Some(Tone::Warning),
                Some(Tone::Danger),
                Some(Tone::Neutral),
                None
            ]
        );
        for tone in ["red", "Success", "", "primary"] {
            assert!(
                serde_json::from_value::<Picklist>(json!({"values":[{"value":"x","tone":tone}]})).is_err(),
                "{tone}"
            );
        }
        // Round trip: an absent tone stays absent.
        let option: OptionValue = serde_json::from_value(json!({"value":"x","tone":"info"})).unwrap();
        assert_eq!(
            serde_json::to_value(&option).unwrap(),
            json!({"value":"x","active":true,"tone":"info"})
        );
    }
    /// Kn-dev spec ops/ui-ledger R23: `stage` is an optional flag on either source form, kept as
    /// written and refused when it is not a boolean.
    #[test]
    fn stage_is_an_optional_flag() {
        let marked: Picklist = serde_json::from_value(json!({"values":[{"value":"open"}],"stage":true})).unwrap();
        assert_eq!(marked.stage, Some(true));
        assert_eq!(
            serde_json::to_value(&marked).unwrap(),
            json!({"values":[{"value":"open","active":true}],"stage":true})
        );
        let global: Picklist = serde_json::from_value(json!({"global":"ticket_status","stage":true})).unwrap();
        assert_eq!(global.stage, Some(true));
        assert_eq!(config().stage, None);
        assert!(serde_json::from_value::<Picklist>(json!({"values":[],"stage":"yes"})).is_err());
    }
    #[test]
    fn unrestricted_still_rejects_empty_and_obeys_dependency_whitelist() {
        let config: Picklist = serde_json::from_value(
            json!({"values":[],"restricted":false,"dependency":{"field":"region","mapping":{"EU":["DE"]}}}),
        )
        .unwrap();
        assert!(config.selection_error(&json!("unknown"), None, false, false).is_none());
        assert!(config.selection_error(&json!(""), None, false, false).is_some());
        assert!(config.dependency_allows(&json!("EU"), &json!(["DE"])));
        assert!(!config.dependency_allows(&json!("EU"), &json!(["US"])));
        assert!(!config.dependency_allows(&Value::Null, &json!("DE")));
        assert!(config.dependency_allows(&Value::Null, &json!([])));
        assert!(config.selection_error(&json!([]), None, true, true).is_some());
        assert!(config.selection_error(&Value::Null, None, true, false).is_none());
    }
}
