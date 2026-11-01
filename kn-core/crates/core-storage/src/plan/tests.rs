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
    assert_eq!(
        column_plan(&registry, &field("value", "CURRENCY", None, false)),
        Err(PlanError::UnknownType("CURRENCY".into()))
    );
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
                unique: false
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
                unique: false
            },
            DdlOp::CreateIndex {
                table: "tasks".into(),
                column: "parent_project".into(),
                unique: true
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
        create_table("project-tasks"),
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
