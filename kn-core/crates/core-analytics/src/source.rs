//! What the planner needs of a collection and its fields: a plain description, so the planner is
//! pure. The adapter in kn-core builds it from the resolved collection.

use core_catalogs::storage::StorageType;
use core_model::Classification;

/// One field of a collection.
#[derive(Clone, Debug)]
pub struct SourceField {
    /// The API name.
    pub name: String,
    /// The column; fixed at creation (p1/07 item 4).
    pub column: String,
    /// The storage type.
    pub storage: StorageType,
    /// A many-valued field.
    pub many: bool,
    /// `numeric` precision.
    pub precision: u8,
    /// `numeric` scale.
    pub scale: u8,
    /// The field's classification, read at apply time (R3).
    pub classification: Option<Classification>,
    /// A protected (encrypted) field (R6).
    pub encrypted: bool,
    /// A server-only field (R6).
    pub server_only: bool,
    /// An inactive field has no column to read.
    pub active: bool,
    /// A computed field (formula, rollup) has no stored column.
    pub computed: bool,
}

/// One collection.
#[derive(Clone, Debug)]
pub struct Source {
    /// The collection's name.
    pub name: String,
    /// The table (in the tenant's data schema for a user collection).
    pub table: String,
    /// A system collection.
    pub system: bool,
    /// A system collection's `analyticsExposable` (R2).
    pub exposable: bool,
    /// A `treeScope: node` collection: carries `org_node_id` (R5).
    pub node_scoped: bool,
    /// The fields.
    pub fields: Vec<SourceField>,
}

impl Source {
    /// The field named `name`.
    pub fn field(&self, name: &str) -> Option<&SourceField> {
        self.fields.iter().find(|f| f.name == name)
    }
}
