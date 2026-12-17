//! The DDL of a definition change (DDL engine contract), as `kn-db` [`DdlOp`]s. Pure: the
//! engine applies them, reconcile compares them with the catalog.
//!
//! | Change | DDL |
//! |---|---|
//! | collection created | schema if missing; the table with the system columns; RLS; policy; `org_node_id`, its `no_<t>` index and the tree policies of its `treeScope` (kn-dev spec p9/03 C9) |
//! | field created | its column and its companions' columns (spec p2/05); for a reference, its foreign key and index; for `uniqueConstraint` or an entry's `unique`, its unique index |
//! | `uniqueConstraint` on / off | the unique index created / dropped |
//! | field deleted | its column and its companions' columns dropped (its key and indexes go with them) |
//! | collection deleted | its table dropped |
//!
//! The column type comes from the field's storage type (storage contract, item 5), never its
//! field-type key: `FieldTypeEntry::column_type` names it and `kn-db`'s closed [`ColumnType`]
//! must know it (`vector` and `bytes` have no column here).

use core_catalogs::{FieldTypeCatalog, FieldTypeEntry, Relationship};
use core_model::{Origin, SystemCollectionRegistry, Tenancy, Tree, TreeScope};
use kn_db::{ColumnType, DdlOp, ExpressionPart, KeyCast, OnDelete, ReferenceTarget, UniqueScope};

use crate::definition::UserField;

/// What a field's column needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnPlan {
    /// The column.
    pub column: String,
    /// Its type.
    pub column_type: ColumnType,
    /// For a reference: the target table and the delete rule.
    pub reference: Option<(ReferenceTarget, OnDelete)>,
    /// `uniqueConstraint` or the entry's `unique`: a unique index.
    pub unique: bool,
    /// A `DEFINED_VALUES` column's expression indexes: the pin and each declared filter key (kn-dev
    /// spec p10/11 R16, R34).
    pub expressions: Vec<ExpressionPart>,
}

/// Why a field has no column plan.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PlanError {
    /// The type is not in the catalog, or its storage type has no column in Phase 1.
    #[error("Invalid field type: '{0}'")]
    UnknownType(String),
    /// A reference field without a target.
    #[error("field '{0}' is a reference without a target")]
    NoTarget(String),
    /// The target has no `(tenant_id, id)` to compose a key with (Q8, C18).
    #[error("Collection '{0}' cannot be a reference target")]
    NotATarget(String),
}

/// The column type of a field of `entry`, if Phase 1 stores it. `bytea` is no field type's: a
/// column gets it only from its field's `encrypted` (spec p2/21 Annex A).
pub fn column_type(entry: &FieldTypeEntry) -> Option<ColumnType> {
    entry
        .column_type()
        .and_then(|name| ColumnType::from_catalog(&name))
        .filter(|column_type| *column_type != ColumnType::Bytea)
}

/// The table a reference to collection `target` points at: a system collection's table in
/// `public` (a tenant table: `tenants` and the platform resources have no `tenant_id`), else the
/// user table named `target`.
pub fn reference_target(registry: &SystemCollectionRegistry, target: &str) -> Result<ReferenceTarget, PlanError> {
    match registry.get(target) {
        Some(system) if system.tenancy() == Tenancy::Tenant && system.origin != Origin::Platform => {
            Ok(ReferenceTarget::PublicTable(system.table().to_owned()))
        }
        Some(_) => Err(PlanError::NotATarget(target.to_owned())),
        None => Ok(ReferenceTarget::UserTable(target.to_owned())),
    }
}

/// The delete rule of `relationship` (R16, R17).
pub fn on_delete(relationship: Relationship) -> OnDelete {
    match relationship {
        Relationship::Lookup => OnDelete::SetNull,
        Relationship::MasterDetail => OnDelete::Cascade,
    }
}

/// `plans` for a field of a ledger collection (kn-dev spec p10/04 R5, C4): a reference never
/// nulls or cascades, because either would update or delete an entry.
pub fn restricted(mut plans: Vec<ColumnPlan>) -> Vec<ColumnPlan> {
    for plan in &mut plans {
        if let Some((_, on_delete)) = &mut plan.reference {
            *on_delete = OnDelete::Restrict;
        }
    }
    plans
}

/// The columns of `field`, its own first, then one per companion of its entry (spec p2/05 →
/// Companion contract); none for an audit field (its column is a system column). `catalog` is
/// the registry's with the tenant's own field types ([`crate::UserCollection::catalog`]).
pub fn column_plans(
    registry: &SystemCollectionRegistry,
    catalog: &FieldTypeCatalog,
    field: &UserField,
) -> Result<Vec<ColumnPlan>, PlanError> {
    if field.is_audit() {
        return Ok(Vec::new());
    }
    let entry = catalog
        .get(&field.type_key)
        .ok_or_else(|| PlanError::UnknownType(field.type_key.clone()))?;
    if entry.computed {
        return Ok(Vec::new());
    }
    let column_type = column_type(entry).ok_or_else(|| PlanError::UnknownType(field.type_key.clone()))?;
    let reference = match entry.relationship {
        None => None,
        Some(relationship) => {
            let target = field
                .reference_target
                .as_deref()
                .ok_or_else(|| PlanError::NoTarget(field.name.clone()))?;
            Some((reference_target(registry, target)?, on_delete(relationship)))
        }
    };
    // Spec p2/21 Annex A: a protected field and its companions are `bytea`, with no index.
    let encrypted = field.attributes.encrypted;
    let column_type = if encrypted { ColumnType::Bytea } else { column_type };
    let mut plans = vec![ColumnPlan {
        column: field.column.clone(),
        column_type,
        reference,
        unique: (field.unique
            || (entry.is_unique()
                && !field
                    .attributes
                    .auto_number
                    .as_ref()
                    .is_some_and(|spec| spec.scope.is_some())))
            && !encrypted,
        expressions: if encrypted || !entry.is_defined_values() {
            Vec::new()
        } else {
            defined_expressions(catalog, field.attributes.type_config.as_ref())
        },
    }];
    for companion in entry.companions() {
        let column_type = ColumnType::from_catalog(&companion.storage_type.column_type(&companion.config()))
            .filter(|column_type| *column_type != ColumnType::Bytea)
            .ok_or_else(|| PlanError::UnknownType(field.type_key.clone()))?;
        plans.push(ColumnPlan {
            column: companion_column(&field.column, &companion.suffix),
            column_type: if encrypted { ColumnType::Bytea } else { column_type },
            reference: None,
            unique: false,
            expressions: Vec::new(),
        });
    }
    // Spec p10/03 R3: a money field's code is the second column of one value (`character(3)`).
    if entry.storage_type == Some(core_catalogs::StorageType::Money) {
        plans.push(ColumnPlan {
            column: money_currency_column(&field.column),
            column_type: if encrypted {
                ColumnType::Bytea
            } else {
                ColumnType::Char3
            },
            reference: None,
            unique: false,
            expressions: Vec::new(),
        });
    }
    Ok(plans)
}

/// The expression indexes of a `DEFINED_VALUES` column (kn-dev spec p10/11 R16, R34): the pin, then
/// each declared filter key under the cast its type's storage allows an index to hold. A key whose
/// type is unknown has none (the field's config check refuses it on save).
pub fn defined_expressions(
    catalog: &FieldTypeCatalog,
    config: Option<&serde_json::Map<String, serde_json::Value>>,
) -> Vec<ExpressionPart> {
    use core_catalogs::StorageType;
    let mut parts = vec![ExpressionPart::Set];
    let keys = config.and_then(|c| c.get("filterKeys")).and_then(|v| v.as_array());
    for entry in keys.into_iter().flatten() {
        let (Some(key), Some(kind)) = (
            entry.get("key").and_then(|v| v.as_str()),
            entry.get("type").and_then(|v| v.as_str()),
        ) else {
            continue;
        };
        let cast = match catalog.get(kind).and_then(|e| e.storage_type) {
            Some(StorageType::String | StorageType::Text | StorageType::Date | StorageType::Datetime) => KeyCast::Text,
            Some(StorageType::Integer) => KeyCast::Integer,
            Some(StorageType::Decimal) => KeyCast::Numeric,
            Some(StorageType::Float) => KeyCast::Float,
            Some(StorageType::Boolean) => KeyCast::Boolean,
            _ => continue,
        };
        parts.push(ExpressionPart::Key {
            key: key.to_owned(),
            cast,
        });
    }
    parts
}

/// The currency column of a money field's column: `<column>_currency` (spec p10/03 R3).
pub fn money_currency_column(column: &str) -> String {
    format!("{column}_currency")
}

/// The column of a companion: `<column>_<suffix>` (spec p2/05 → Companion contract, item 1).
pub fn companion_column(column: &str, suffix: &str) -> String {
    format!("{column}_{suffix}")
}

/// The columns a field of `entry` stores in, its own first.
pub fn columns_of(entry: &FieldTypeEntry, column: &str) -> Vec<String> {
    if entry.computed {
        return Vec::new();
    }
    std::iter::once(column.to_owned())
        .chain(entry.companions().iter().map(|c| companion_column(column, &c.suffix)))
        .chain((entry.storage_type == Some(core_catalogs::StorageType::Money)).then(|| money_currency_column(column)))
        .collect()
}

/// The table policy set of a user collection's tree settings (kn-dev spec p9/03 R7–R10). A user
/// collection is never `root` or `root-write` (R13, p9/05 R25); one that reads so is treated as
/// `tenant`, the narrower write. A system `root-write` table's policies are its migration's.
pub fn tree_policies(tree: Tree) -> kn_db::TreeScope {
    match tree.scope {
        TreeScope::Node => kn_db::TreeScope::Node { up: tree.up() },
        TreeScope::Tenant | TreeScope::Root | TreeScope::RootWrite => kn_db::TreeScope::Tenant,
    }
}

/// A unique key's kn-db scope.
pub fn unique_scope(scope: core_model::UniqueScope) -> UniqueScope {
    match scope {
        core_model::UniqueScope::Node => UniqueScope::Node,
        core_model::UniqueScope::Tenant => UniqueScope::Tenant,
    }
}

/// A new collection: the schema if missing, the table, RLS and the policy, then its tree column,
/// index and policies (kn-dev spec p9/03 C9).
pub fn create_table(table: &str, tree: Tree) -> Vec<DdlOp> {
    let mut ops = vec![
        DdlOp::CreateSchema,
        DdlOp::CreateTable {
            table: table.to_owned(),
        },
        DdlOp::EnableRls {
            table: table.to_owned(),
        },
        DdlOp::CreatePolicy {
            table: table.to_owned(),
        },
    ];
    ops.extend(tree_ops(table, tree));
    ops
}

/// A table's tree column, its node-order index and its tree policies (kn-dev spec p9/03 R15, C9),
/// and its freeze trigger (kn-dev spec p9/12 R27).
pub fn tree_ops(table: &str, tree: Tree) -> Vec<DdlOp> {
    vec![
        DdlOp::AddOrgNodeColumn {
            table: table.to_owned(),
        },
        DdlOp::CreateNodeOrderIndex {
            table: table.to_owned(),
        },
        DdlOp::ReplaceTreePolicies {
            table: table.to_owned(),
            scope: tree_policies(tree),
        },
        // Kn-dev spec p9/12 R27: a write at a node an offboarding froze is refused.
        DdlOp::CreateFrozenTrigger {
            table: table.to_owned(),
        },
    ]
}

/// A new field: its column, then its key and index (reference) and its unique index.
pub fn add_field(table: &str, plan: &ColumnPlan) -> Vec<DdlOp> {
    let mut ops = vec![DdlOp::AddColumn {
        table: table.to_owned(),
        column: plan.column.clone(),
        column_type: plan.column_type,
    }];
    ops.extend(field_objects(table, plan));
    ops
}

/// The objects of a field's column besides the column: its foreign key and index for a
/// reference, its unique index for `uniqueConstraint` (storage contract, items 7 and 8).
pub fn field_objects(table: &str, plan: &ColumnPlan) -> Vec<DdlOp> {
    let mut ops = Vec::new();
    if let Some((target, on_delete)) = &plan.reference {
        ops.push(DdlOp::AddReference {
            table: table.to_owned(),
            column: plan.column.clone(),
            target: target.clone(),
            on_delete: *on_delete,
        });
        ops.push(DdlOp::CreateIndex {
            table: table.to_owned(),
            column: plan.column.clone(),
            unique: false,
            scope: UniqueScope::Tenant,
        });
    }
    for part in &plan.expressions {
        ops.push(DdlOp::CreateExpressionIndex {
            table: table.to_owned(),
            column: plan.column.clone(),
            part: part.clone(),
        });
    }
    if plan.unique {
        ops.push(DdlOp::CreateIndex {
            table: table.to_owned(),
            column: plan.column.clone(),
            unique: true,
            scope: FIELD_UNIQUE_SCOPE,
        });
    }
    ops
}

/// A unique field's index holds per node (kn-dev spec p9/03 R31, §5 Q1): on a `tenant`
/// collection every row sits at the root, so per node is the whole tenant.
pub const FIELD_UNIQUE_SCOPE: UniqueScope = UniqueScope::Node;

/// `uniqueConstraint` turned on (the unique index is built) or off (dropped).
pub fn set_unique(table: &str, column: &str, unique: bool) -> DdlOp {
    if unique {
        DdlOp::CreateIndex {
            table: table.to_owned(),
            column: column.to_owned(),
            unique: true,
            scope: FIELD_UNIQUE_SCOPE,
        }
    } else {
        DdlOp::DropIndex {
            table: table.to_owned(),
            column: column.to_owned(),
            unique: true,
        }
    }
}

/// A deleted field: its column.
pub fn drop_field(table: &str, column: &str) -> DdlOp {
    DdlOp::DropColumn {
        table: table.to_owned(),
        column: column.to_owned(),
    }
}

/// A deleted field of `entry`: its column and its companions' columns.
pub fn drop_field_columns(table: &str, entry: Option<&FieldTypeEntry>, column: &str) -> Vec<DdlOp> {
    match entry {
        Some(entry) => columns_of(entry, column).iter().map(|c| drop_field(table, c)).collect(),
        None => vec![drop_field(table, column)],
    }
}

/// A deleted collection: its table.
pub fn drop_table(table: &str) -> DdlOp {
    DdlOp::DropTable {
        table: table.to_owned(),
    }
}

#[cfg(test)]
mod tests;
