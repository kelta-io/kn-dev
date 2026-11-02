#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use core_model::SystemCollectionRegistry;
use core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;
use kn_db::ddl::{CatalogColumn, CatalogIndex, CatalogTable, names};
use kn_db::{DataCatalog, DdlOp, SchemaName};
use uuid::Uuid;

use super::*;
use crate::definition::{UserCollection, UserField};

/// The kernel and the core package's collections (its platform content needs resources this
/// crate does not declare).
fn registry() -> SystemCollectionRegistry {
    let mut package = core_model::package::core().unwrap();
    package.platform.clear();
    SystemCollectionRegistry::build(package, Vec::new(), &[], DEFAULT_REGEX_BACKTRACK_LIMIT).unwrap()
}

fn field(name: &str, column: &str, type_key: &str) -> UserField {
    UserField {
        id: Uuid::now_v7(),
        name: name.into(),
        column: column.into(),
        type_key: type_key.into(),
        unique: false,
        active: true,
        required: false,
        order: None,
        reference_target: None,
        attributes: Default::default(),
    }
}

fn projects() -> UserCollection {
    UserCollection {
        id: Uuid::now_v7(),
        name: "projects".into(),
        active: true,
        version: 1,
        fields: vec![
            field("createdAt", "created_at", "DATETIME"),
            field("title", "title", "STRING"),
        ],
        display_name: None,
        display_field: None,
        unique_constraints: Vec::new(),
        field_types: Vec::new(),
    }
}

fn schema() -> SchemaName {
    SchemaName::parse("t_0123456789abcdef0123456789abcdef").unwrap()
}

/// An empty data schema: everything is created, schema first, columns before their objects.
#[test]
fn a_missing_schema_creates_everything() {
    let diff = diff(
        Uuid::nil(),
        &schema(),
        &registry(),
        &[projects()],
        &DataCatalog::default(),
    );
    let objects: Vec<&str> = diff.ops.iter().map(|(item, _)| item.object.as_str()).collect();
    assert_eq!(
        objects,
        [
            "schema t_0123456789abcdef0123456789abcdef",
            "table projects",
            "rls projects",
            "policy tenant_isolation",
            "column title",
        ]
    );
    assert!(diff.others.is_empty());
    assert!(matches!(diff.ops[4].1, DdlOp::AddColumn { .. }));
}

/// A column of another type fails; one without a field is orphaned; a table without a
/// collection is orphaned.
#[test]
fn mismatches_fail_and_orphans_are_reported() {
    let column = |name: &str, data_type: &str| CatalogColumn {
        name: name.into(),
        data_type: data_type.into(),
        not_null: false,
        default: None,
    };
    let mut columns: Vec<CatalogColumn> = kn_db::SystemColumn::ALL
        .iter()
        .map(|c| CatalogColumn {
            name: c.name().into(),
            data_type: c.column_type().sql().into(),
            not_null: c.not_null(),
            default: c.default().map(str::to_owned),
        })
        .collect();
    columns.push(column("title", "integer"));
    columns.push(column("legacy", "text"));
    let table = CatalogTable {
        owner: "kn_platform".into(),
        rls_enabled: true,
        rls_forced: true,
        columns,
        ..CatalogTable::default()
    };
    let mut tables = BTreeMap::new();
    tables.insert("projects".to_owned(), table.clone());
    tables.insert("old".to_owned(), table);
    let actual = DataCatalog {
        schema_exists: true,
        tables,
    };
    let diff = diff(Uuid::nil(), &schema(), &registry(), &[projects()], &actual);
    let others: Vec<(&str, Action)> = diff.others.iter().map(|i| (i.object.as_str(), i.action)).collect();
    assert_eq!(
        others,
        [
            ("column legacy", Action::Orphaned),
            ("column title", Action::Failed),
            ("table old", Action::Orphaned),
        ]
    );
    assert!(diff.failed());
    // The missing keys and the policy are still listed as creations.
    let created: Vec<&str> = diff.ops.iter().map(|(i, _)| i.object.as_str()).collect();
    assert_eq!(
        created,
        [
            "policy tenant_isolation",
            "constraint pk_projects",
            "constraint tk_projects",
            "constraint fk_projects_tenant",
        ]
    );
}

/// Spec p2/05: a missing `uc_` index is created; one no item names is reported and kept.
#[test]
fn unique_keys_are_created_and_orphans_reported() {
    let mut keyed = projects();
    keyed.unique_constraints = vec![vec!["title".into(), "createdAt".into()]];
    let created = diff(
        Uuid::nil(),
        &schema(),
        &registry(),
        &[keyed.clone()],
        &DataCatalog::default(),
    );
    let last = created.ops.last().unwrap();
    assert_eq!(
        last.0.object,
        format!(
            "index {}",
            names::unique_key("projects", &["title".to_owned(), "created_at".to_owned()])
        )
    );
    assert!(matches!(&last.1, DdlOp::CreateUniqueKey { columns, .. } if columns == &["title", "created_at"]));

    let index = |name: String| CatalogIndex {
        name,
        unique: true,
        columns: Vec::new(),
        backs_constraint: false,
    };
    let kept = names::unique_key("projects", &["title".to_owned(), "created_at".to_owned()]);
    let stale = names::unique_key("projects", &["title".to_owned()]);
    let table = CatalogTable {
        indexes: vec![index(kept), index(stale.clone())],
        ..CatalogTable::default()
    };
    let mut tables = BTreeMap::new();
    tables.insert("projects".to_owned(), table);
    let actual = DataCatalog {
        schema_exists: true,
        tables,
    };
    let reconciled = diff(Uuid::nil(), &schema(), &registry(), &[keyed], &actual);
    assert!(
        !reconciled
            .ops
            .iter()
            .any(|(_, op)| matches!(op, DdlOp::CreateUniqueKey { .. }))
    );
    assert!(
        reconciled
            .others
            .iter()
            .any(|i| i.object == format!("index {stale}") && i.action == Action::Orphaned)
    );
}

#[test]
fn report_lines() {
    let report = Report {
        items: vec![
            Item {
                tenant: Uuid::nil(),
                collection: Some("projects".into()),
                object: "column title".into(),
                action: Action::Create,
                detail: None,
            },
            Item {
                tenant: Uuid::nil(),
                collection: None,
                object: "table old".into(),
                action: Action::Orphaned,
                detail: None,
            },
        ],
        tenants: TenantCounts {
            reconciled: 1,
            current: 0,
            failed: 0,
        },
    };
    insta::assert_snapshot!(report.lines().join("\n"));
}
