#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use core_model::SystemCollectionRegistry;
use core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT;
use kn_db::ddl::{CatalogColumn, CatalogConstraint, CatalogIndex, CatalogTable, ConstraintKind, ExpressionPart, names};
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
        range_keys: Vec::new(),
        ledger: None,
        erasure_delete_allowed: true,
        field_types: Vec::new(),
        currencies: None,
        owner_field: None,
        owner_scope: None,
        owner_scope_reads: None,
        rules: Vec::new(),
        seals: Vec::new(),
        lifecycles: Vec::new(),
        extensions: Vec::new(),
        track_history: false,
        flow_access: core_model::FlowAccess::Write,
        icon: None,
        id_prefix: None,
        tree: core_model::Tree::default(),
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
            "column org_node_id",
            "index no_projects",
            "tree policies projects",
            "trigger kn_org_node_frozen",
            "column title",
        ]
    );
    assert!(diff.others.is_empty());
    assert!(matches!(diff.ops[8].1, DdlOp::AddColumn { .. }));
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
            "constraint ck_projects_tenant",
            "index co_projects",
            "column org_node_id",
            "index no_projects",
            "trigger kn_org_node_frozen",
            "tree policies projects",
        ]
    );
}

/// Spec p2/05: a missing `uc_` index is created; one no item names is reported and kept.
#[test]
fn unique_keys_are_created_and_orphans_reported() {
    let mut keyed = projects();
    keyed.unique_constraints = vec![core_model::UniqueItem {
        fields: vec!["title".into(), "createdAt".into()],
        scope: core_model::UniqueScope::Node,
    }];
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
            names::unique_key_scoped(
                "projects",
                &["title".to_owned(), "created_at".to_owned()],
                kn_db::UniqueScope::Node
            )
        )
    );
    assert!(matches!(&last.1, DdlOp::CreateUniqueKey { columns, .. } if columns == &["title", "created_at"]));

    let index = |name: String| CatalogIndex {
        name,
        unique: true,
        columns: Vec::new(),
        backs_constraint: false,
    };
    let kept = names::unique_key_scoped(
        "projects",
        &["title".to_owned(), "created_at".to_owned()],
        kn_db::UniqueScope::Node,
    );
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

/// Kn-dev spec p2/48 R11, R12: a missing `rk_` constraint is created, one that is not the item's
/// is rebuilt, a matching one is left alone, and one no item names is reported and kept.
#[test]
fn range_keys_are_created_rebuilt_and_orphans_reported() {
    let mut ranged = projects();
    ranged.fields.push(field("validFrom", "valid_from", "DATE"));
    ranged.fields.push(field("validTo", "valid_to", "DATE"));
    ranged.range_keys = vec![core_model::RangeItem {
        key: vec!["title".into()],
        from: "validFrom".into(),
        to: "validTo".into(),
        scope: core_model::UniqueScope::Node,
    }];
    let name = names::range_key(
        "projects",
        &["title".to_owned()],
        "valid_from",
        "valid_to",
        kn_db::RangeKind::Date,
        kn_db::UniqueScope::Node,
    );
    let created = diff(
        Uuid::nil(),
        &schema(),
        &registry(),
        &[ranged.clone()],
        &DataCatalog::default(),
    );
    let last = created.ops.last().unwrap();
    assert_eq!(last.0.object, format!("constraint {name}"));
    assert_eq!(last.0.action, Action::Create);
    assert!(matches!(
        &last.1,
        DdlOp::CreateRangeKey { key, from, to, kind: kn_db::RangeKind::Date, .. }
            if key == &["title"] && from == "valid_from" && to == "valid_to"
    ));

    let catalog = |constraints: Vec<CatalogConstraint>| {
        let mut tables = BTreeMap::new();
        tables.insert(
            "projects".to_owned(),
            CatalogTable {
                constraints,
                ..CatalogTable::default()
            },
        );
        DataCatalog {
            schema_exists: true,
            tables,
        }
    };
    let exclusion = |name: &str, columns: &[&str]| CatalogConstraint {
        name: name.to_owned(),
        kind: ConstraintKind::Exclusion,
        columns: columns.iter().map(|c| (*c).to_owned()).collect(),
        references: None,
        referenced_columns: Vec::new(),
        on_delete: None,
        set_null_columns: Vec::new(),
        expression: None,
    };
    let creates = |diff: &Diff| {
        diff.ops
            .iter()
            .filter(|(_, op)| matches!(op, DdlOp::CreateRangeKey { .. } | DdlOp::DropRangeKey { .. }))
            .count()
    };
    // A matching constraint is left alone.
    let kept = diff(
        Uuid::nil(),
        &schema(),
        &registry(),
        &[ranged.clone()],
        &catalog(vec![exclusion(&name, &["tenant_id", "org_node_id", "title"])]),
    );
    assert_eq!(creates(&kept), 0);
    // One of that name on other columns is dropped and made again.
    let rebuilt = diff(
        Uuid::nil(),
        &schema(),
        &registry(),
        &[ranged.clone()],
        &catalog(vec![exclusion(&name, &["tenant_id", "title"])]),
    );
    let ops: Vec<&DdlOp> = rebuilt
        .ops
        .iter()
        .map(|(_, op)| op)
        .filter(|op| matches!(op, DdlOp::CreateRangeKey { .. } | DdlOp::DropRangeKey { .. }))
        .collect();
    assert!(matches!(
        ops[..],
        [DdlOp::DropRangeKey { .. }, DdlOp::CreateRangeKey { .. }]
    ));
    assert!(
        rebuilt
            .ops
            .iter()
            .all(|(item, _)| item.object != format!("constraint {name}") || item.action == Action::Update)
    );
    // A constraint no item names is reported and kept; the item's own is created beside it.
    let orphan = names::range_key(
        "projects",
        &["title".to_owned()],
        "valid_from",
        "valid_to",
        kn_db::RangeKind::DateTime,
        kn_db::UniqueScope::Node,
    );
    let reported = diff(
        Uuid::nil(),
        &schema(),
        &registry(),
        &[ranged],
        &catalog(vec![exclusion(&orphan, &["tenant_id", "org_node_id", "title"])]),
    );
    assert_eq!(creates(&reported), 1);
    assert!(
        reported
            .others
            .iter()
            .any(|i| i.object == format!("constraint {orphan}") && i.action == Action::Orphaned)
    );
}

/// Spec p2/12: `ck_<t>_tenant` must pin the data schema's own tenant. A missing one is a
/// `CREATE` (`AddKey`), one naming another tenant or of another kind is `FAILED`, and the old
/// tenant foreign key is not a template key (the migration drops it), so reconcile ignores it.
#[test]
fn the_tenant_check_pins_the_schemas_tenant() {
    let tenant = Uuid::now_v7();
    let check = |expression: String| CatalogConstraint {
        name: "ck_projects_tenant".into(),
        kind: ConstraintKind::Check,
        columns: vec!["tenant_id".into()],
        references: None,
        referenced_columns: Vec::new(),
        on_delete: None,
        set_null_columns: Vec::new(),
        expression: Some(expression),
    };
    let table = |constraints: Vec<CatalogConstraint>| {
        let mut constraints = constraints;
        for (name, kind, columns) in [
            ("pk_projects", ConstraintKind::PrimaryKey, vec!["id"]),
            ("tk_projects", ConstraintKind::Unique, vec!["tenant_id", "id"]),
        ] {
            constraints.push(CatalogConstraint {
                name: name.into(),
                kind,
                columns: columns.into_iter().map(str::to_owned).collect(),
                references: None,
                referenced_columns: Vec::new(),
                on_delete: None,
                set_null_columns: Vec::new(),
                expression: None,
            });
        }
        // The old key: not a template key, never reported.
        constraints.push(CatalogConstraint {
            name: "fk_projects_tenant".into(),
            kind: ConstraintKind::ForeignKey,
            columns: vec!["tenant_id".into()],
            references: Some(("public".into(), "tenant".into())),
            referenced_columns: vec!["id".into()],
            on_delete: Some(kn_db::ddl::CatalogOnDelete::Restrict),
            set_null_columns: Vec::new(),
            expression: None,
        });
        let columns: Vec<CatalogColumn> = kn_db::SystemColumn::ALL
            .iter()
            .map(|c| CatalogColumn {
                name: c.name().into(),
                data_type: c.column_type().sql().into(),
                not_null: c.not_null(),
                default: c.default().map(str::to_owned),
            })
            .chain([
                CatalogColumn {
                    name: "title".into(),
                    data_type: "text".into(),
                    not_null: false,
                    default: None,
                },
                CatalogColumn {
                    name: "org_node_id".into(),
                    data_type: "uuid".into(),
                    not_null: true,
                    default: None,
                },
            ])
            .collect();
        let mut tables = BTreeMap::new();
        tables.insert(
            "projects".to_owned(),
            CatalogTable {
                owner: "kn_platform".into(),
                rls_enabled: true,
                rls_forced: true,
                columns,
                constraints,
                policies: vec![kn_db::ddl::CatalogPolicy {
                    name: "tenant_isolation".into(),
                    contract_form: true,
                }],
                indexes: vec![
                    CatalogIndex {
                        name: names::creation_order("projects"),
                        unique: false,
                        columns: kn_db::ddl::CREATION_ORDER_COLUMNS
                            .iter()
                            .map(|c| (*c).to_owned())
                            .collect(),
                        backs_constraint: false,
                    },
                    CatalogIndex {
                        name: names::node_order("projects"),
                        unique: false,
                        columns: kn_db::ddl::NODE_ORDER_COLUMNS.iter().map(|c| (*c).to_owned()).collect(),
                        backs_constraint: false,
                    },
                ],
                tree_scope: Some(kn_db::TreeScope::Node { up: false }),
                has_tree_policies: true,
                triggers: vec![kn_db::ddl::FROZEN_TRIGGER.to_owned()],
            },
        );
        DataCatalog {
            schema_exists: true,
            tables,
        }
    };
    let pinned = tenant_check_expression(TenantId::from_uuid(tenant).unwrap());

    let current = diff(
        tenant,
        &schema(),
        &registry(),
        &[projects()],
        &table(vec![check(pinned)]),
    );
    assert!(current.ops.is_empty() && current.others.is_empty(), "{current:?}");

    let missing = diff(tenant, &schema(), &registry(), &[projects()], &table(Vec::new()));
    assert!(missing.others.is_empty(), "{missing:?}");
    assert_eq!(missing.ops.len(), 1, "{missing:?}");
    assert_eq!(missing.ops[0].0.object, "constraint ck_projects_tenant");
    assert_eq!(
        missing.ops[0].1,
        DdlOp::AddKey {
            table: "projects".into(),
            key: TableKey::TenantCheck
        }
    );

    let other = tenant_check_expression(TenantId::generate());
    let wrong = diff(
        tenant,
        &schema(),
        &registry(),
        &[projects()],
        &table(vec![check(other)]),
    );
    assert!(wrong.failed(), "{wrong:?}");
    assert_eq!(wrong.others[0].object, "constraint ck_projects_tenant");
    assert_eq!(wrong.others[0].detail.as_deref(), Some("differs from the template"));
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

/// Kn-dev spec p10/11 R34: a `filterKeys` entry added to an existing `DEFINED_VALUES` field makes
/// reconcile create that key's expression index (and only it: the pin's index is there already);
/// a second run over the result finds nothing to create.
#[test]
fn a_filter_key_added_to_an_existing_field_creates_its_index() {
    let mut with_keys = projects();
    let mut details = field("details", "details", "DEFINED_VALUES");
    details.attributes.type_config = Some(
        serde_json::from_value(serde_json::json!({
            "select": {"country": "title"},
            "filterKeys": [{"key": "age", "type": "INTEGER"}],
        }))
        .unwrap(),
    );
    with_keys.fields.push(details);
    let mut without_keys = with_keys.clone();
    without_keys.fields.last_mut().unwrap().attributes.type_config =
        Some(serde_json::from_value(serde_json::json!({"select": {"country": "title"}})).unwrap());
    let creates = |diff: &Diff| -> Vec<ExpressionPart> {
        diff.ops
            .iter()
            .filter_map(|(_, op)| match op {
                DdlOp::CreateExpressionIndex { part, .. } => Some(part.clone()),
                _ => None,
            })
            .collect()
    };
    // The field as it was: the pin's index only.
    let first = diff(
        Uuid::nil(),
        &schema(),
        &registry(),
        &[without_keys],
        &DataCatalog::default(),
    );
    assert_eq!(creates(&first), [ExpressionPart::Set]);
    // The table as that left it, then the config gains a key.
    let index = |name: String| CatalogIndex {
        name,
        unique: false,
        columns: Vec::new(),
        backs_constraint: false,
    };
    let table = CatalogTable {
        columns: ["created_at", "title", "details"]
            .iter()
            .map(|name| CatalogColumn {
                name: (*name).into(),
                data_type: if *name == "details" { "jsonb" } else { "text" }.into(),
                not_null: false,
                default: None,
            })
            .collect(),
        indexes: vec![index(names::expression_index(
            "projects",
            "details",
            &ExpressionPart::Set,
        ))],
        ..CatalogTable::default()
    };
    let mut tables = BTreeMap::new();
    tables.insert("projects".to_owned(), table);
    let actual = DataCatalog {
        schema_exists: true,
        tables,
    };
    let second = diff(Uuid::nil(), &schema(), &registry(), &[with_keys.clone()], &actual);
    let created = creates(&second);
    assert_eq!(created.len(), 1, "{created:?}");
    assert!(matches!(&created[0], ExpressionPart::Key { key, .. } if key == "age"));
    // With the key's index there too, nothing is left to create.
    let mut done = actual.clone();
    done.tables
        .get_mut("projects")
        .unwrap()
        .indexes
        .push(index(names::expression_index("projects", "details", &created[0])));
    assert!(creates(&diff(Uuid::nil(), &schema(), &registry(), &[with_keys], &done)).is_empty());
}
