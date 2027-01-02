//! The request's values, as kn-protocol's `schemas/documents/render-values.v1.schema.json`
//! defines them (spec p6/12 C12, C13): the snapshot kn-core read as the generator, typed and
//! never formatted. The renderer formats them (`format`) and places them as Typst inputs only
//! (`compile`, C19).

use std::collections::BTreeMap;

use serde::Deserialize;

/// The request's `values`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Values {
    /// The generated record.
    pub root: Record,
}

/// A record of the snapshot.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    /// Always `record`.
    #[serde(rename = "type")]
    pub kind: RecordTag,
    /// By field name, or inverse name for a to-many hop.
    pub fields: BTreeMap<String, Option<Member>>,
}

/// The tag `record`.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordTag {
    /// `record`.
    #[default]
    Record,
}

/// One member of a record: a to-one hop, a to-many hop, or a value. A null member is `None` in
/// [`Record::fields`].
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Member {
    /// A to-one hop.
    Record {
        /// By field name.
        fields: BTreeMap<String, Option<Member>>,
    },
    /// A to-many hop's rows, unsorted and unfiltered.
    List {
        /// The rows.
        items: Vec<Record>,
    },
    /// Text.
    Text {
        /// Control characters already replaced (R3).
        value: String,
    },
    /// An integer, as text.
    Integer {
        /// `^-?[0-9]{1,19}$`.
        value: String,
    },
    /// A decimal, as text.
    Decimal {
        /// `^-?[0-9]{1,28}(\.[0-9]{1,28})?$`.
        value: String,
    },
    /// An amount and its currency.
    Currency {
        /// A decimal, as text.
        value: String,
        /// ISO 4217, or none when the record has no code.
        currency: Option<String>,
    },
    /// A boolean.
    Boolean {
        /// The value.
        value: bool,
    },
    /// A date, `YYYY-MM-DD`.
    Date {
        /// The date.
        value: String,
    },
    /// A local date-time with its offset, in the document's time zone (C14).
    Datetime {
        /// `YYYY-MM-DDThh:mm:ss[.f]±hh:mm`.
        value: String,
    },
    /// A picklist's values and their labels.
    Picklist {
        /// The labels, in order.
        value: Vec<String>,
        /// The stored values, in the same order: what a condition compares (C12).
        codes: Vec<String>,
    },
    /// Rich text, parsed by kn-core into the allow-listed tree.
    RichText {
        /// The blocks.
        value: Vec<RichBlock>,
    },
}

/// A rich text block.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum RichBlock {
    /// A paragraph.
    Paragraph {
        /// Its inlines.
        content: Vec<RichInline>,
        /// Whether it is a quote's.
        #[serde(default)]
        quote: bool,
    },
    /// A heading.
    Heading {
        /// 1 to 3.
        level: u8,
        /// Its inlines.
        content: Vec<RichInline>,
    },
    /// A list; each item is a list of blocks.
    List {
        /// Numbered when `true`.
        ordered: bool,
        /// The items.
        items: Vec<Vec<RichBlock>>,
    },
}

/// A rich text inline.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum RichInline {
    /// Text.
    Text {
        /// The text.
        text: String,
        /// Marks.
        #[serde(default)]
        marks: Vec<crate::template::Mark>,
    },
    /// A line break.
    LineBreak {},
    /// A link, `https:` or `mailto:`.
    Link {
        /// The target.
        href: String,
        /// Its text.
        content: Vec<RichInline>,
    },
}

/// What a path names in a record.
#[derive(Clone, Copy, Debug)]
pub enum Found<'a> {
    /// A null member, a null hop on the way, or a member the snapshot does not hold.
    Null,
    /// A value, a record or a list.
    Member(&'a Member),
}

impl<'a> Found<'a> {
    /// The member, unless null.
    pub fn member(self) -> Option<&'a Member> {
        match self {
            Self::Null => None,
            Self::Member(member) => Some(member),
        }
    }
}

/// The fields of a record or of a to-one hop.
pub type Fields = BTreeMap<String, Option<Member>>;

/// Follows `path` from `fields`: each hop but the last is a to-one hop.
pub fn lookup<'a>(fields: &'a Fields, path: &str) -> Found<'a> {
    let mut current = fields;
    let mut names = path.split('.').peekable();
    while let Some(name) = names.next() {
        let Some(Some(member)) = current.get(name) else {
            return Found::Null;
        };
        if names.peek().is_none() {
            return Found::Member(member);
        }
        match member {
            Member::Record { fields } => current = fields,
            _ => return Found::Null,
        }
    }
    Found::Null
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_contract_vector_reads() {
        let values: Values = serde_json::from_str(include_str!(
            "../../../../kn-protocol/schemas/documents/examples/values/invoice.json"
        ))
        .unwrap();
        let fields = &values.root.fields;
        assert!(matches!(lookup(fields, "customer.name").member(), Some(Member::Text { value }) if value == "Acme"));
        assert!(matches!(lookup(fields, "discount"), Found::Null));
        assert!(matches!(lookup(fields, "missing.name"), Found::Null));
        assert!(matches!(lookup(fields, "lines").member(), Some(Member::List { items }) if items.len() == 1));
    }
}
