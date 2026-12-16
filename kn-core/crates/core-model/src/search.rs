//! What search may index and label (spec p2/32 §9.1). One function decides indexability, so the
//! indexer, the purge and the query cannot disagree; [`FieldFacts`] is built from whatever the
//! caller holds (a resolved field, a definition row, a `fields` record), never decided twice.

use core_catalogs::{Codec, FieldTypeEntry, SearchMode, StorageType};

use crate::{Classification, Collection, Field};

/// How an indexable field is indexed (spec p2/32 C18).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    /// Stemmed with the tenant's text configuration.
    Fulltext,
    /// `simple`, plus the value's alphanumerics as one lexeme.
    Exact,
}

/// The facts of one field that decide indexability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldFacts {
    /// The field is active, of an active user collection.
    pub active: bool,
    /// `searchable`.
    pub searchable: bool,
    /// The collection's display field.
    pub display: bool,
    /// The field type's catalog `search`.
    pub search: Option<SearchMode>,
    /// The field type's storage type; `None` for a computed type.
    pub storage: Option<StorageType>,
    /// The field type's value codec, whose text is indexed (kn-dev spec ops/ui-portability R29).
    pub codec: Option<Codec>,
    /// The field type holds defined values (kn-dev spec p10/11 R33): indexed from its pinned set's
    /// searchable keys, whatever its storage.
    pub defined: bool,
    /// Server-only.
    pub server_only: bool,
    /// Stored as ciphertext.
    pub encrypted: bool,
    /// The classification.
    pub classification: Option<Classification>,
}

impl FieldFacts {
    /// The facts of a field of type `entry`, with the rest given.
    #[allow(clippy::too_many_arguments)]
    pub fn of_entry(
        entry: &FieldTypeEntry,
        active: bool,
        searchable: bool,
        display: bool,
        server_only: bool,
        encrypted: bool,
        classification: Option<Classification>,
    ) -> Self {
        Self {
            active,
            searchable,
            display,
            search: if entry.computed { None } else { entry.search },
            storage: if entry.computed { None } else { entry.storage_type },
            codec: if entry.computed { None } else { entry.codec },
            defined: !entry.computed && entry.is_defined_values(),
            server_only,
            encrypted,
            classification,
        }
    }
}

/// Conditions 4 to 6 of §9.1: the security floor no setting changes.
pub fn protected(server_only: bool, encrypted: bool, classification: Option<Classification>) -> bool {
    server_only || encrypted || matches!(classification, Some(Classification::Sensitive | Classification::Secret))
}

/// §9.1: how `facts` is indexed, `None` when it is not indexable.
pub fn indexable(facts: &FieldFacts) -> Option<Mode> {
    if facts.defined {
        // R33: only the field's own `searchable` flag, and only fulltext: the text is its set's
        // searchable keys', never a structure.
        return (facts.active
            && facts.searchable
            && !protected(facts.server_only, facts.encrypted, facts.classification))
        .then_some(Mode::Fulltext);
    }
    if !facts.active || !(facts.searchable || facts.display) {
        return None;
    }
    if !matches!(facts.storage, Some(StorageType::String | StorageType::Text)) && facts.codec.is_none() {
        return None;
    }
    if protected(facts.server_only, facts.encrypted, facts.classification) {
        return None;
    }
    match facts.search? {
        SearchMode::Fulltext => Some(Mode::Fulltext),
        SearchMode::Exact => Some(Mode::Exact),
        SearchMode::None => None,
    }
}

/// The facts of `field` of the resolved active user collection `collection`, with `searchable`
/// as its definition row holds it.
pub fn facts(collection: &Collection, field: &Field, searchable: bool) -> FieldFacts {
    FieldFacts::of_entry(
        &field.entry,
        field.companion_of.is_none() && !field.audit,
        searchable,
        collection.spec.display_field.as_deref() == Some(field.name()),
        field.spec.server_only,
        field.spec.encrypted,
        field.spec.classification,
    )
}

/// Whether `field`'s storage can label a hit (§9.1 → labelable), before the caller's field set.
pub fn labelable_storage(field: &Field) -> bool {
    if field.entry.computed || field.entry.config().many {
        return false;
    }
    if protected(field.spec.server_only, field.spec.encrypted, field.spec.classification) {
        return false;
    }
    matches!(
        field.entry.storage_type,
        Some(
            StorageType::String
                | StorageType::Text
                | StorageType::Integer
                | StorageType::Decimal
                | StorageType::Float
                | StorageType::Boolean
                | StorageType::Date
                | StorageType::Datetime
        )
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text() -> FieldFacts {
        FieldFacts {
            active: true,
            searchable: true,
            display: false,
            search: Some(SearchMode::Fulltext),
            storage: Some(StorageType::Text),
            codec: None,
            defined: false,
            server_only: false,
            encrypted: false,
            classification: None,
        }
    }

    #[test]
    fn a_searchable_text_field_is_fulltext() {
        assert_eq!(indexable(&text()), Some(Mode::Fulltext));
        let exact = FieldFacts {
            search: Some(SearchMode::Exact),
            storage: Some(StorageType::String),
            ..text()
        };
        assert_eq!(indexable(&exact), Some(Mode::Exact));
    }

    #[test]
    fn the_display_field_is_indexed_without_searchable() {
        let display = FieldFacts {
            searchable: false,
            display: true,
            ..text()
        };
        assert!(indexable(&display).is_some());
        assert!(
            indexable(&FieldFacts {
                searchable: false,
                ..text()
            })
            .is_none()
        );
    }

    /// R33: a defined-values field is indexed when its own `searchable` flag is set, whatever its
    /// storage, and never when protected.
    #[test]
    fn a_defined_values_field_is_indexed_on_its_flag() {
        let defined = FieldFacts {
            defined: true,
            search: Some(SearchMode::None),
            storage: Some(StorageType::Json),
            ..text()
        };
        assert_eq!(indexable(&defined), Some(Mode::Fulltext));
        assert!(
            indexable(&FieldFacts {
                searchable: false,
                display: true,
                ..defined
            })
            .is_none()
        );
        assert!(
            indexable(&FieldFacts {
                encrypted: true,
                ..defined
            })
            .is_none()
        );
    }

    #[test]
    fn a_custom_type_on_uuid_storage_is_not_indexable() {
        let custom = FieldFacts {
            storage: Some(StorageType::Uuid),
            ..text()
        };
        assert!(indexable(&custom).is_none());
        let reference = FieldFacts {
            storage: Some(StorageType::Reference),
            ..text()
        };
        assert!(indexable(&reference).is_none());
        let rich_text = FieldFacts {
            storage: Some(StorageType::Json),
            codec: Some(Codec::RichText),
            ..text()
        };
        assert_eq!(indexable(&rich_text), Some(Mode::Fulltext));
        assert!(
            indexable(&FieldFacts {
                codec: None,
                ..rich_text
            })
            .is_none()
        );
    }

    #[test]
    fn protection_and_inactivity_exclude() {
        for facts in [
            FieldFacts {
                active: false,
                ..text()
            },
            FieldFacts {
                server_only: true,
                ..text()
            },
            FieldFacts {
                encrypted: true,
                ..text()
            },
            FieldFacts {
                classification: Some(Classification::Sensitive),
                ..text()
            },
            FieldFacts {
                classification: Some(Classification::Secret),
                ..text()
            },
            FieldFacts {
                search: Some(SearchMode::None),
                ..text()
            },
            FieldFacts { search: None, ..text() },
            FieldFacts {
                storage: None,
                ..text()
            },
        ] {
            assert!(indexable(&facts).is_none(), "{facts:?}");
        }
        let pii = FieldFacts {
            classification: Some(Classification::Pii),
            ..text()
        };
        assert!(indexable(&pii).is_some(), "Q1: pii stays searchable");
    }
}
