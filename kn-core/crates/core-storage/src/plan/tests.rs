#![allow(clippy::unwrap_used)]

use core_model::SystemCollectionRegistry;
use core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;
use kn_db::{ColumnType, DdlOp, OnDelete, ReferenceTarget};
use uuid::Uuid;

use super::*;
use crate::definition::UserField;

/// The kernel and the core package's collections (its platform content needs resources this
/// crate does not declare).
fn registry() -> SystemCollectionRegistry {
    let mut package = core_model::package::core().unwrap();
    package.platform.clear();
    SystemCollectionRegistry::build(package, Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap()
}

/// The field's own column plan (its companions' are [`column_plans`]'s tail).
fn column_plan(registry: &SystemCollectionRegistry, field: &UserField) -> Result<Option<ColumnPlan>, PlanError> {
    column_plans(registry, registry.catalog(), field).map(|plans| plans.into_iter().next())
}

fn field(name: &str, type_key: &str, target: Option<&str>, unique: bool) -> UserField {
    UserField {
        id: Uuid::now_v7(),
        name: name.to_owned(),
        column: crate::naming::column_name(name),
        type_key: type_key.to_owned(),
        unique,
        active: true,
        required: false,
        order: None,
        reference_target: target.map(str::to_owned),
        attributes: Default::default(),
    }
}

/// Storage contract, item 5: every Phase 1 key's column, from its storage type.
#[test]
fn column_types_follow_the_storage_type() {
    let registry = registry();
    for (key, expected) in [
        ("STRING", ColumnType::Text),
        ("TEXT", ColumnType::Text),
        ("PICKLIST", ColumnType::Text),
        ("MULTI_PICKLIST", ColumnType::TextArray),
        ("INTEGER", ColumnType::Integer),
        ("LONG", ColumnType::BigInt),
        ("DOUBLE", ColumnType::DoublePrecision),
        ("BOOLEAN", ColumnType::Boolean),
        ("DATE", ColumnType::Date),
        ("DATETIME", ColumnType::Timestamptz),
        ("JSON", ColumnType::Jsonb),
        ("LOOKUP", ColumnType::Uuid),
        ("MASTER_DETAIL", ColumnType::Uuid),
    ] {
        let target = key.ends_with("UP") || key == "MASTER_DETAIL";
        let plan = column_plan(&registry, &field("value", key, target.then_some("projects"), false))
            .unwrap()
            .unwrap();
        assert_eq!(plan.column_type, expected, "{key}");
    }
    // Spec p2/05: a companion's column follows its field's; an entry's `unique` is an index.
    let plans = column_plans(&registry, registry.catalog(), &field("amount", "MONEY", None, false)).unwrap();
    let columns: Vec<(&str, String)> = plans
        .iter()
        .map(|p| (p.column.as_str(), p.column_type.sql().to_string()))
        .collect();
    assert_eq!(
        columns,
        [
            ("amount", "bigint".to_owned()),
            ("amount_currency", "character(3)".to_owned())
        ]
    );
    let external = column_plan(&registry, &field("ref", "EXTERNAL_ID", None, false))
        .unwrap()
        .unwrap();
    assert!(external.unique);
}

/// Storage contract, items 7 and 8: a reference gets its composite key and an index; a unique
/// field its unique index; an audit field nothing.
#[test]
fn field_ops() {
    let registry = registry();
    let lookup = column_plan(&registry, &field("owner", "LOOKUP", Some("users"), false))
        .unwrap()
        .unwrap();
    assert_eq!(
        add_field("projects", &lookup),
        vec![
            DdlOp::AddColumn {
                table: "projects".into(),
                column: "owner".into(),
                column_type: ColumnType::Uuid
            },
            DdlOp::AddReference {
                table: "projects".into(),
                column: "owner".into(),
                target: ReferenceTarget::PublicTable("platform_user".into()),
                on_delete: OnDelete::SetNull
            },
            DdlOp::CreateIndex {
                table: "projects".into(),
                column: "owner".into(),
                unique: false,
                scope: kn_db::UniqueScope::Tenant,
            },
        ]
    );
    let detail = column_plan(
        &registry,
        &field("parentProject", "MASTER_DETAIL", Some("projects"), true),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        add_field("tasks", &detail)[1..],
        [
            DdlOp::AddReference {
                table: "tasks".into(),
                column: "parent_project".into(),
                target: ReferenceTarget::UserTable("projects".into()),
                on_delete: OnDelete::Cascade
            },
            DdlOp::CreateIndex {
                table: "tasks".into(),
                column: "parent_project".into(),
                unique: false,
                scope: kn_db::UniqueScope::Tenant,
            },
            DdlOp::CreateIndex {
                table: "tasks".into(),
                column: "parent_project".into(),
                unique: true,
                scope: kn_db::UniqueScope::Node,
            },
        ]
    );
    let audit = UserField {
        column: "created_at".into(),
        ..field("createdAt", "DATETIME", None, false)
    };
    assert_eq!(column_plan(&registry, &audit), Ok(None));
}

/// C18, Q8: `tenants` has no `tenant_id`; a reference without a target has no plan.
#[test]
fn reference_targets() {
    let registry = registry();
    assert_eq!(
        column_plan(&registry, &field("tenant", "LOOKUP", Some("tenants"), false)),
        Err(PlanError::NotATarget("tenants".into()))
    );
    assert_eq!(
        column_plan(&registry, &field("owner", "LOOKUP", None, false)),
        Err(PlanError::NoTarget("owner".into()))
    );
    assert_eq!(
        reference_target(&registry, "profiles"),
        Ok(ReferenceTarget::PublicTable("profile".into()))
    );
}

#[test]
fn table_ops() {
    assert_eq!(
        create_table("project-tasks", core_model::Tree::default()),
        vec![
            DdlOp::CreateSchema,
            DdlOp::CreateTable {
                table: "project-tasks".into()
            },
            DdlOp::EnableRls {
                table: "project-tasks".into()
            },
            DdlOp::CreatePolicy {
                table: "project-tasks".into()
            },
            DdlOp::AddOrgNodeColumn {
                table: "project-tasks".into()
            },
            DdlOp::CreateNodeOrderIndex {
                table: "project-tasks".into()
            },
            DdlOp::ReplaceTreePolicies {
                table: "project-tasks".into(),
                scope: kn_db::TreeScope::Node { up: false }
            },
            DdlOp::CreateFrozenTrigger {
                table: "project-tasks".into()
            },
        ]
    );
    assert_eq!(
        set_unique("t", "c", false),
        DdlOp::DropIndex {
            table: "t".into(),
            column: "c".into(),
            unique: true
        }
    );
}

#[test]
fn computed_logical_entries_never_allocate_a_column_or_index() {
    let registry = registry();
    let entry: core_catalogs::FieldTypeEntry = serde_json::from_value(serde_json::json!({
        "key":"FORMULA", "displayName":"Formula", "computed":true, "search":"none"
    }))
    .unwrap();
    let catalog = core_catalogs::FieldTypeCatalog::new([entry.clone()]).unwrap();
    assert!(column_type(&entry).is_none());
    assert!(columns_of(&entry, "total").is_empty());
    assert!(
        column_plans(&registry, &catalog, &field("total", "FORMULA", None, false))
            .unwrap()
            .is_empty()
    );
}

/// Spec p2/21 R14, Annex A: an encrypted field and its companions are `bytea`, with no unique
/// index, whatever its type stores otherwise.
#[test]
fn a_companion_of_an_encrypted_field_is_bytea() {
    let registry = registry();
    let mut field = field("price", "MONEY", None, true);
    field.attributes.encrypted = true;
    let plans = column_plans(&registry, registry.catalog(), &field).unwrap();
    assert!(plans.len() > 1, "{plans:?}");
    for plan in plans {
        assert_eq!(plan.column_type, ColumnType::Bytea, "{}", plan.column);
        assert!(!plan.unique, "{}", plan.column);
    }
}

/// Spec p10/03 R3: a money field plans two columns, minor units and the currency code.
#[test]
fn a_money_field_plans_two_columns() {
    let registry = registry();
    let plans = column_plans(&registry, registry.catalog(), &field("price", "MONEY", None, false)).unwrap();
    let columns: Vec<(&str, ColumnType)> = plans.iter().map(|p| (p.column.as_str(), p.column_type)).collect();
    assert_eq!(
        columns,
        [("price", ColumnType::BigInt), ("price_currency", ColumnType::Char3)]
    );
    assert!(plans.iter().all(|p| !p.unique));
    let entry = registry.catalog().get("MONEY").unwrap();
    assert_eq!(columns_of(entry, "price"), ["price", "price_currency"]);
}
