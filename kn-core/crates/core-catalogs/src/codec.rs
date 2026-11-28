//! Value codecs (kn-dev spec ops/ui-portability R27, R29): a `json` field-type entry names one in
//! `codec` to give its values a form the JSON Schema subset cannot state. A codec turns a written
//! value into its stored form, checks it with a JSON pointer below the field, serves a stored value,
//! gives its text (search, formula text, CSV export, list cells), names the setting that bounds a
//! value's size, and narrows the filter operators. The set is closed: a new codec is a variant
//! here, chosen by an entry's data, never a branch on a type key.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::filter::Operator;

/// A value codec.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum Codec {
    /// A `rich-text.v1` document (kn-protocol `schemas/ui/rich-text.v1.schema.json`); a written
    /// string is HTML, imported into the document's subset.
    #[serde(rename = "rich-text")]
    RichText,
}

/// Why a value is not of the codec's form: the JSON pointer below the field's value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// `""` for the value itself, else `/children/0/…`.
    pub path: String,
    /// What is wrong, for logs and tests.
    pub message: String,
}

impl Codec {
    /// Every codec.
    pub const ALL: [Codec; 1] = [Codec::RichText];

    /// The name an entry's `codec` holds.
    pub fn as_str(self) -> &'static str {
        match self {
            Codec::RichText => "rich-text",
        }
    }

    /// A written value as its stored form, before the check: a string is imported, a document
    /// made canonical, anything else returned for the check to refuse.
    pub fn coerce(self, value: Value) -> Value {
        match self {
            Codec::RichText => kn_rich_text::coerce(value),
        }
    }

    /// Whether a non-null coerced value is of the codec's form.
    pub fn check(self, value: &Value) -> Result<(), Refusal> {
        match self {
            Codec::RichText => kn_rich_text::check(value).map(drop).map_err(|v| Refusal {
                path: v.path,
                message: v.message,
            }),
        }
    }

    /// A stored value as served: the stored form, a value of the codec's earlier form converted
    /// (R31: a rich-text column not yet converted holds HTML).
    pub fn served(self, value: &Value) -> Value {
        match self {
            Codec::RichText => kn_rich_text::served(value),
        }
    }

    /// The value's text, `""` for a value not of the form.
    pub fn text(self, value: &Value) -> String {
        match self {
            Codec::RichText => kn_rich_text::value_text(value),
        }
    }

    /// The setting (an integer of bytes, platform and tenant scope) that bounds a value's
    /// serialized size; over it a write answers `400 maxLength`.
    pub fn max_bytes_setting(self) -> &'static str {
        match self {
            Codec::RichText => "records.rich-text.max-bytes",
        }
    }

    /// The seeded default of [`Self::max_bytes_setting`], for a pipeline with no settings.
    pub fn default_max_bytes(self) -> i64 {
        match self {
            Codec::RichText => 262_144,
        }
    }

    /// Whether `operator` filters a field of the codec (spec ops/ui-portability Q2: only
    /// `isnull`; the text is searched through `search`).
    pub fn filters(self, operator: Operator) -> bool {
        match self {
            Codec::RichText => operator == Operator::IsNull,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    #[test]
    fn rich_text_imports_checks_and_serves() {
        let codec = Codec::RichText;
        let doc = codec.coerce(json!("<p>a <script>x</script><b>b</b></p>"));
        assert!(codec.check(&doc).is_ok());
        assert_eq!(codec.text(&doc), "a b");
        assert_eq!(codec.served(&json!("<p>a</p>")), codec.coerce(json!("<p>a</p>")));
        let refused = codec
            .check(
                &json!({"type": "doc", "version": 1, "children": [{"type": "paragraph", "children": [
                    {"type": "link", "href": "javascript:x", "children": []}
                ]}]}),
            )
            .unwrap_err();
        assert_eq!(refused.path, "/children/0/children/0/href");
        assert!(codec.filters(Operator::IsNull));
        assert!(!codec.filters(Operator::Contains));
        assert_eq!(serde_json::to_value(codec).unwrap(), json!("rich-text"));
    }
}
