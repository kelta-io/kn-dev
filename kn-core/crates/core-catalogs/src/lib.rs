//! Catalogs of the core (ROADMAP `core-catalogs`): the `field-types` catalog and the closed set of
//! storage types its entries are built on (spec p1/03, p2/05), and the JSON Schema subset that
//! setting definitions and `json` type rules share (spec p1/04, p2/05 D16).

pub mod codec;
pub mod document_schema;
pub mod event_types;
pub mod field_types;
pub mod json_schema;
pub mod money;
pub mod storage;

pub use codec::Codec;
pub use field_types::{
    Behavior, Companion, FieldTypeCatalog, FieldTypeEntry, Relationship, SearchMode, ValidationRules,
};
pub use storage::{StorageConfig, StorageType};

/// Shared query operator matrix and wire operand forms.
pub mod filter;
