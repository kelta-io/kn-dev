//! Catalogs of the core (ROADMAP `core-catalogs`). Phase 1: the `field-types` catalog and the
//! closed set of storage types its entries are built on (spec p1/03).

pub mod field_types;
pub mod storage;

pub use field_types::{FieldTypeCatalog, FieldTypeEntry, Relationship, SearchMode, ValidationRules};
pub use storage::{StorageConfig, StorageType};
