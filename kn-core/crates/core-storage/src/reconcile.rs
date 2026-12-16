//! The `kn migrate` step `reconcile-collection-tables` (Reconcile contract): brings every
//! tenant's user tables up to their definitions, one [`TenantTx`] per tenant (Q9).
//!
//! Per tenant, **desired** is every user collection's definition (active or not) and **actual**
//! the data schema's catalog, read through the DDL session. Reconcile creates what is missing
//! (`CREATE`), never drops or alters: a table or column without a definition is reported
//! (`ORPHANED`) and kept; a column of another type, or a named object whose definition differs,
//! is reported (`FAILED`) and that tenant rolls back alone. A second run creates nothing.

use std::collections::BTreeSet;
use std::time::Duration;

use core_catalogs::{FieldTypeCatalog, StorageType};
use core_model::SystemCollectionRegistry;
use kn_db::ddl::{CatalogOnDelete, CatalogTable, ConstraintKind, names, tenant_check_expression};
use kn_db::migrate::Failures;
use kn_db::{
    ColumnType, DataCatalog, Db, DdlOp, ExportGuardMode, OnDelete, ReferenceTarget, SchemaName, SystemColumn, TableKey,
    TenantId, TenantScope, TenantTx, UniqueScope,
};
use serde::Serialize;
use serde::ser::SerializeMap as _;
use uuid::Uuid;

use crate::definition::{self, UserCollection};
use crate::engine::StorageError;
use crate::plan::{self, ColumnPlan};

/// The step's name, on every report line.
pub const STEP: &str = "reconcile-collection-tables";

/// The export fence of every data schema (spec p2/20): `kn migrate` owns it, not a collection.
const EXPORT_GUARD: &str = "_kn_export_snapshot_guard";

/// The owner of every user table and data schema.
const OWNER: &str = "kn_platform";

/// What reconcile did with one object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Action {
    /// Created.
    Create,
    /// Rebuilt to its definition (kn-dev spec p9/03 C10): a tree policy set or a unique index of
    /// another scope.
    Update,
    /// No definition names it; kept.
    Orphaned,
    /// Differs from its definition; the tenant rolled back.
    Failed,
}

impl Action {
    /// Every action, in report order.
    pub const ALL: [Action; 4] = [Action::Create, Action::Update, Action::Orphaned, Action::Failed];

    /// The report spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Create => "CREATE",
            Action::Update => "UPDATE",
            Action::Orphaned => "ORPHANED",
            Action::Failed => "FAILED",
        }
    }
}

/// One item line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// The tenant.
    pub tenant: Uuid,
    /// The collection; `None` for the schema and an orphaned table.
    pub collection: Option<String>,
    /// `<kind> <name>`: `schema`, `table`, `column`, `constraint`, `index`, `rls` or `policy`.
    pub object: String,
    /// What happened.
    pub action: Action,
    /// Why, on `FAILED`, and on an `ORPHANED` node meter (kn-dev spec p9/11 R10).
    pub detail: Option<String>,
}

/// Tenant outcomes of one run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct TenantCounts {
    /// Something was created.
    pub reconciled: usize,
    /// Nothing to create.
    pub current: usize,
    /// Rolled back.
    pub failed: usize,
}

/// The report of one run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Every item, in order.
    pub items: Vec<Item>,
    /// Tenant outcomes.
    pub tenants: TenantCounts,
}

struct Actions<'a>(&'a [Item]);

impl Serialize for Actions<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(Action::ALL.len()))?;
        for action in Action::ALL {
            map.serialize_entry(action.as_str(), &self.0.iter().filter(|i| i.action == action).count())?;
        }
        map.end()
    }
}

impl Report {
    /// The report as JSON lines: one per item, then the summary; each carries `"step"`.
    pub fn lines(&self) -> Vec<String> {
        #[derive(Serialize)]
        struct ItemLine<'a> {
            kind: &'static str,
            step: &'static str,
            tenant: Uuid,
            #[serde(skip_serializing_if = "Option::is_none")]
            collection: Option<&'a str>,
            object: &'a str,
            action: Action,
            #[serde(skip_serializing_if = "Option::is_none")]
            detail: Option<&'a str>,
        }
        #[derive(Serialize)]
        struct Summary<'a> {
            kind: &'static str,
            step: &'static str,
            actions: Actions<'a>,
            tenants: TenantCounts,
        }
        let mut lines: Vec<String> = self
            .items
            .iter()
            .filter_map(|item| {
                serde_json::to_string(&ItemLine {
                    kind: "item",
                    step: STEP,
                    tenant: item.tenant,
                    collection: item.collection.as_deref(),
                    object: &item.object,
                    action: item.action,
                    detail: item.detail.as_deref(),
                })
                .ok()
            })
            .collect();
        if let Ok(summary) = serde_json::to_string(&Summary {
            kind: "summary",
            step: STEP,
            actions: Actions(&self.items),
            tenants: self.tenants,
        }) {
            lines.push(summary);
        }
        lines
    }
}

/// What one tenant needs: the operations to apply, each with its `CREATE` item, and the other
/// items (`ORPHANED`, `FAILED`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Diff {
    /// Operations in apply order: schema, tables, system columns and keys, field columns, then
    /// keys and indexes (so every referenced table exists first).
    pub ops: Vec<(Item, DdlOp)>,
    /// `ORPHANED` and `FAILED` items.
    pub others: Vec<Item>,
}

impl Diff {
    /// Whether an item failed.
    pub fn failed(&self) -> bool {
        self.others.iter().any(|i| i.action == Action::Failed)
    }
}

/// The object an operation creates, as the report names it.
fn object_of(op: &DdlOp, schema: &SchemaName) -> String {
    match op {
        DdlOp::CreateSchema => format!("schema {}", schema.as_str()),
        DdlOp::RebuildSeatMeters => "seat meters".to_owned(),
        DdlOp::Analytics(_) => "analytics object".to_owned(),
        DdlOp::CreateTable { table }
        | DdlOp::DropTable { table }
        | DdlOp::LockTableShare { table }
        | DdlOp::AddNodeMeter { table }
        | DdlOp::DropNodeMeter { table }
        | DdlOp::DropLedgerGuards { table }
        | DdlOp::CreateLedgerGuards { table, .. }
        | DdlOp::RebuildNodeMeter { table, .. } => {
            format!("table {table}")
        }
        DdlOp::AddSystemColumn { column, .. } => format!("column {}", column.name()),
        DdlOp::AddKey { table, key } => format!("constraint {}", key.name(table)),
        DdlOp::AddColumn { column, .. } | DdlOp::DropColumn { column, .. } | DdlOp::RenameColumn { column, .. } => {
            format!("column {column}")
        }
        DdlOp::AddReference { table, column, .. } => format!("constraint {}", names::reference(table, column)),
        DdlOp::CreateIndex {
            table, column, unique, ..
        }
        | DdlOp::DropIndex { table, column, unique } => {
            let name = if *unique {
                names::unique(table, column)
            } else {
                names::index(table, column)
            };
            format!("index {name}")
        }
        DdlOp::CreateUniqueKey { table, columns, scope } | DdlOp::DropUniqueKey { table, columns, scope } => {
            format!("index {}", names::unique_key_scoped(table, columns, *scope))
        }
        DdlOp::CreateExpressionIndex { table, column, part } | DdlOp::DropExpressionIndex { table, column, part } => {
            format!("index {}", names::expression_index(table, column, part))
        }
        DdlOp::CreateRangeKey {
            table,
            key,
            from,
            to,
            kind,
            scope,
        }
        | DdlOp::DropRangeKey {
            table,
            key,
            from,
            to,
            kind,
            scope,
        } => format!("constraint {}", names::range_key(table, key, from, to, *kind, *scope)),
        DdlOp::AddOrgNodeColumn { .. } => format!("column {}", kn_db::ORG_NODE_COLUMN),
        DdlOp::CreateNodeOrderIndex { table } => format!("index {}", names::node_order(table)),
        DdlOp::ReplaceTreePolicies { table, .. } => format!("tree policies {table}"),
        DdlOp::CreateCreationOrderIndex { table } => format!("index {}", names::creation_order(table)),
        DdlOp::EnableRls { table } => format!("rls {table}"),
        DdlOp::CreatePolicy { .. } => format!("policy {}", names::POLICY),
        DdlOp::CreateFrozenTrigger { .. } => format!("trigger {}", kn_db::FROZEN_TRIGGER),
    }
}

struct Builder<'a> {
    tenant: Uuid,
    schema: &'a SchemaName,
    phases: [Vec<(Item, DdlOp)>; 4],
    others: Vec<Item>,
}

impl Builder<'_> {
    fn create(&mut self, phase: usize, collection: Option<&str>, op: DdlOp) {
        let item = Item {
            tenant: self.tenant,
            collection: collection.map(str::to_owned),
            object: object_of(&op, self.schema),
            action: Action::Create,
            detail: None,
        };
        self.phases[phase].push((item, op));
    }

    fn update(&mut self, phase: usize, collection: Option<&str>, op: DdlOp) {
        let item = Item {
            tenant: self.tenant,
            collection: collection.map(str::to_owned),
            object: object_of(&op, self.schema),
            action: Action::Update,
            detail: None,
        };
        self.phases[phase].push((item, op));
    }

    fn other(&mut self, collection: Option<&str>, object: String, action: Action, detail: Option<String>) {
        self.others.push(Item {
            tenant: self.tenant,
            collection: collection.map(str::to_owned),
            object,
            action,
            detail,
        });
    }

    fn failed(&mut self, collection: &str, object: String, detail: String) {
        self.other(Some(collection), object, Action::Failed, Some(detail));
    }
}

/// The schema and table of a reference target, as the catalog names them.
fn target_names(schema: &SchemaName, target: &ReferenceTarget) -> (String, String) {
    match target {
        ReferenceTarget::UserTable(t) => (schema.as_str().to_owned(), t.clone()),
        ReferenceTarget::PublicTable(t) => ("public".to_owned(), t.clone()),
    }
}

/// What tenant `tenant` needs, from its definitions and its data schema's catalog. Pure.
pub fn diff(
    tenant: Uuid,
    schema: &SchemaName,
    registry: &SystemCollectionRegistry,
    desired: &[UserCollection],
    actual: &DataCatalog,
) -> Diff {
    // `ck_<t>_tenant` pins the data schema's own tenant (spec p2/12).
    let tenant_check = TenantId::from_uuid(tenant).ok().map(tenant_check_expression);
    let mut b = Builder {
        tenant,
        schema,
        phases: Default::default(),
        others: Vec::new(),
    };
    if !actual.schema_exists && !desired.is_empty() {
        b.create(0, None, DdlOp::CreateSchema);
    }
    for collection in desired {
        let name = collection.name.as_str();
        let table = actual.tables.get(name);
        match table {
            None => {
                for op in plan::create_table(name, collection.tree).into_iter().skip(1) {
                    b.create(1, Some(name), op);
                }
            }
            Some(table) => {
                if table.owner != OWNER {
                    b.failed(
                        name,
                        format!("table {name}"),
                        format!("owned by {}, not {OWNER}", table.owner),
                    );
                }
                for column in SystemColumn::ALL {
                    match table.column(column.name()) {
                        None => b.create(
                            2,
                            Some(name),
                            DdlOp::AddSystemColumn {
                                table: name.to_owned(),
                                column,
                            },
                        ),
                        Some(found) => {
                            let expected_type = column.column_type().sql();
                            if found.data_type != expected_type
                                || found.not_null != column.not_null()
                                || found.default.as_deref() != column.default()
                            {
                                b.failed(
                                    name,
                                    format!("column {}", column.name()),
                                    format!(
                                        "is {}{}{}, the template needs {expected_type}{}{}",
                                        found.data_type,
                                        if found.not_null { " NOT NULL" } else { "" },
                                        found
                                            .default
                                            .as_deref()
                                            .map(|d| format!(" DEFAULT {d}"))
                                            .unwrap_or_default(),
                                        if column.not_null() { " NOT NULL" } else { "" },
                                        column.default().map(|d| format!(" DEFAULT {d}")).unwrap_or_default(),
                                    ),
                                );
                            }
                        }
                    }
                }
                for key in TableKey::ALL {
                    let key_name = key.name(name);
                    match table.constraint(&key_name) {
                        None => b.create(
                            2,
                            Some(name),
                            DdlOp::AddKey {
                                table: name.to_owned(),
                                key,
                            },
                        ),
                        Some(found) => {
                            let expected = match key {
                                TableKey::Primary => {
                                    found.kind == ConstraintKind::PrimaryKey && found.columns == ["id"]
                                }
                                TableKey::Tenant => {
                                    found.kind == ConstraintKind::Unique && found.columns == ["tenant_id", "id"]
                                }
                                TableKey::TenantCheck => {
                                    found.kind == ConstraintKind::Check
                                        && tenant_check.is_some()
                                        && found.expression == tenant_check
                                }
                            };
                            if !expected {
                                b.failed(
                                    name,
                                    format!("constraint {key_name}"),
                                    "differs from the template".into(),
                                );
                            }
                        }
                    }
                }
                // Kn-dev spec ops/db-query-load B2: the creation-order index, after the system
                // columns it covers (same phase, pushed after them).
                let order = names::creation_order(name);
                match table.index(&order) {
                    None => b.create(
                        2,
                        Some(name),
                        DdlOp::CreateCreationOrderIndex { table: name.to_owned() },
                    ),
                    Some(found) => {
                        if found.unique || found.columns != kn_db::ddl::CREATION_ORDER_COLUMNS {
                            b.failed(name, format!("index {order}"), "differs from the template".into());
                        }
                    }
                }
                tree_diff(&mut b, collection, table);
                if !(table.rls_enabled && table.rls_forced) {
                    b.create(1, Some(name), DdlOp::EnableRls { table: name.to_owned() });
                }
                match table.policy(names::POLICY) {
                    None => b.create(1, Some(name), DdlOp::CreatePolicy { table: name.to_owned() }),
                    Some(policy) if !policy.contract_form => b.failed(
                        name,
                        format!("policy {}", names::POLICY),
                        "is not the tenant_isolation contract form".into(),
                    ),
                    Some(_) => {}
                }
                let catalog = collection.catalog(registry.catalog());
                let wanted: BTreeSet<String> = collection
                    .fields
                    .iter()
                    .flat_map(|f| match catalog.get(&f.type_key) {
                        Some(entry) => plan::columns_of(entry, &f.column),
                        None => vec![f.column.clone()],
                    })
                    .collect();
                for column in &table.columns {
                    if SystemColumn::named(&column.name).is_none()
                        && column.name != kn_db::ORG_NODE_COLUMN
                        && !wanted.contains(column.name.as_str())
                    {
                        b.other(Some(name), format!("column {}", column.name), Action::Orphaned, None);
                    }
                }
            }
        }
        let catalog = collection.catalog(registry.catalog());
        for field in &collection.fields {
            let plans = match plan::column_plans(registry, &catalog, field) {
                Ok(plans) if collection.ledger.is_some() => plan::restricted(plans),
                Ok(plans) => plans,
                Err(error) => {
                    b.failed(name, format!("column {}", field.column), error.to_string());
                    continue;
                }
            };
            for plan in &plans {
                field_diff(&mut b, schema, name, table, plan);
            }
        }
        unique_keys_diff(&mut b, collection, table);
        range_keys_diff(&mut b, collection, &catalog, table);
        ledger_diff(&mut b, collection, table);
    }
    let desired_names: BTreeSet<&str> = desired.iter().map(|c| c.name.as_str()).collect();
    for table in actual.tables.keys() {
        if !desired_names.contains(table.as_str()) && table != EXPORT_GUARD {
            b.other(None, format!("table {table}"), Action::Orphaned, None);
        }
    }
    let [schema_ops, tables, template, mut fields] = b.phases;
    let mut ops = schema_ops;
    ops.extend(tables);
    ops.extend(template);
    // Field columns before their keys and indexes.
    fields.sort_by_key(|(_, op)| !matches!(op, DdlOp::AddColumn { .. }));
    ops.extend(fields);
    Diff { ops, others: b.others }
}

/// Spec p2/05 → Storage contract additions: one `uc_` index per `uniqueConstraints` item,
/// created when missing; a `uc_` index of the table that no item names is reported, never dropped.
fn unique_keys_diff(b: &mut Builder<'_>, collection: &UserCollection, table: Option<&CatalogTable>) {
    let name = collection.name.as_str();
    let mut wanted = BTreeSet::new();
    for item in &collection.unique_constraints {
        let columns: Option<Vec<String>> = item
            .fields
            .iter()
            .map(|f| {
                collection
                    .fields
                    .iter()
                    .find(|u| u.name == *f)
                    .map(|u| u.column.clone())
            })
            .collect();
        let Some(columns) = columns else {
            b.failed(
                name,
                format!("unique constraint ({})", item.fields.join(", ")),
                "names a field the collection does not have".into(),
            );
            continue;
        };
        let scope = plan::unique_scope(item.scope);
        let index = names::unique_key_scoped(name, &columns, scope);
        if table.and_then(|t| t.index(&index)).is_none() {
            let other = other_scope(scope);
            let stale = names::unique_key_scoped(name, &columns, other);
            let create = DdlOp::CreateUniqueKey {
                table: name.to_owned(),
                columns: columns.clone(),
                scope,
            };
            if table.and_then(|t| t.index(&stale)).is_some() {
                // Kn-dev spec p9/03 C10: a key of the other scope is rebuilt.
                b.update(
                    3,
                    Some(name),
                    DdlOp::DropUniqueKey {
                        table: name.to_owned(),
                        columns,
                        scope: other,
                    },
                );
                b.update(3, Some(name), create);
                wanted.insert(stale);
            } else {
                b.create(3, Some(name), create);
            }
        }
        wanted.insert(index);
    }
    for index in table.map(|t| t.indexes.as_slice()).unwrap_or_default() {
        if index.name.starts_with("uc_") && !wanted.contains(&index.name) {
            b.other(Some(name), format!("index {}", index.name), Action::Orphaned, None);
        }
    }
}

/// Kn-dev spec p2/48 R12: one `rk_` exclusion constraint per `rangeKeys` item, created when
/// missing and rebuilt when the constraint of that name is not the item's; an `rk_` constraint of
/// the table that no item names is reported, never dropped.
fn range_keys_diff(
    b: &mut Builder<'_>,
    collection: &UserCollection,
    catalog: &FieldTypeCatalog,
    table: Option<&CatalogTable>,
) {
    let name = collection.name.as_str();
    let mut wanted = BTreeSet::new();
    for item in &collection.range_keys {
        let column = |field: &str| {
            collection
                .fields
                .iter()
                .find(|u| u.name == field)
                .map(|u| u.column.clone())
        };
        let kind = collection
            .fields
            .iter()
            .find(|u| u.name == item.from)
            .and_then(|u| catalog.get(&u.type_key))
            .and_then(|e| e.storage_type)
            .map(|storage| match storage {
                StorageType::Datetime => kn_db::RangeKind::DateTime,
                _ => kn_db::RangeKind::Date,
            });
        let key: Option<Vec<String>> = item.key.iter().map(|f| column(f)).collect();
        let (Some(key), Some(from), Some(to), Some(kind)) = (key, column(&item.from), column(&item.to), kind) else {
            b.failed(
                name,
                format!("range key ({})", item.key.join(", ")),
                "names a field the collection does not have".into(),
            );
            continue;
        };
        let scope = plan::unique_scope(item.scope);
        let constraint = names::range_key(name, &key, &from, &to, kind, scope);
        let create = DdlOp::CreateRangeKey {
            table: name.to_owned(),
            key: key.clone(),
            from,
            to,
            kind,
            scope,
        };
        match table.and_then(|t| t.constraint(&constraint)) {
            None => b.create(3, Some(name), create),
            Some(found) => {
                let mut columns: Vec<String> = scope.leading_columns().iter().map(|c| (*c).to_owned()).collect();
                columns.extend(key.iter().cloned());
                if found.kind != ConstraintKind::Exclusion || found.columns != columns {
                    // The name hashes the whole item, so this constraint is not what the item
                    // makes: rebuild it.
                    b.update(
                        3,
                        Some(name),
                        match &create {
                            DdlOp::CreateRangeKey {
                                table,
                                key,
                                from,
                                to,
                                kind,
                                scope,
                            } => DdlOp::DropRangeKey {
                                table: table.clone(),
                                key: key.clone(),
                                from: from.clone(),
                                to: to.clone(),
                                kind: *kind,
                                scope: *scope,
                            },
                            _ => unreachable!("a create"),
                        },
                    );
                    b.update(3, Some(name), create);
                }
            }
        }
        wanted.insert(constraint);
    }
    for constraint in table.map(|t| t.constraints.as_slice()).unwrap_or_default() {
        if constraint.name.starts_with("rk_") && !wanted.contains(&constraint.name) {
            b.other(
                Some(name),
                format!("constraint {}", constraint.name),
                Action::Orphaned,
                None,
            );
        }
    }
}

fn field_diff(b: &mut Builder<'_>, schema: &SchemaName, name: &str, table: Option<&CatalogTable>, plan: &ColumnPlan) {
    let column = plan.column.as_str();
    let found = table.and_then(|t| t.column(column));
    let Some(found) = found else {
        for op in plan::add_field(name, plan) {
            b.create(3, Some(name), op);
        }
        return;
    };
    if ColumnType::from_catalog(&found.data_type) != Some(plan.column_type) {
        b.failed(
            name,
            format!("column {column}"),
            format!(
                "is {}, the field's storage type needs {}",
                found.data_type,
                plan.column_type.sql()
            ),
        );
        return;
    }
    if found.not_null || found.default.is_some() {
        b.failed(
            name,
            format!("column {column}"),
            "a field column is nullable with no default".into(),
        );
    }
    let Some(table) = table else { return };
    for op in plan::field_objects(name, plan) {
        match &op {
            DdlOp::AddReference { target, on_delete, .. } => {
                let key = names::reference(name, column);
                match table.constraint(&key) {
                    None => b.create(3, Some(name), op.clone()),
                    Some(con) => {
                        let (on, set_null): (CatalogOnDelete, Vec<String>) = match on_delete {
                            OnDelete::SetNull => (CatalogOnDelete::SetNull, vec![column.to_owned()]),
                            OnDelete::Cascade => (CatalogOnDelete::Cascade, Vec::new()),
                            OnDelete::Restrict => (CatalogOnDelete::Restrict, Vec::new()),
                        };
                        let matches = con.kind == ConstraintKind::ForeignKey
                            && con.columns == ["tenant_id", column]
                            && con.references == Some(target_names(schema, target))
                            && con.referenced_columns == ["tenant_id", "id"]
                            && con.on_delete == Some(on)
                            && (set_null.is_empty() || con.set_null_columns == set_null);
                        if !matches {
                            b.failed(
                                name,
                                format!("constraint {key}"),
                                "differs from the field's reference".into(),
                            );
                        }
                    }
                }
            }
            DdlOp::CreateExpressionIndex { part, .. } => {
                // Kn-dev spec p10/11 R34: a missing expression index is created; one that is
                // there is the field's own (its name hashes its part).
                if table.index(&names::expression_index(name, column, part)).is_none() {
                    b.create(3, Some(name), op.clone());
                }
            }
            DdlOp::CreateIndex { unique, scope, .. } => {
                let index = if *unique {
                    names::unique(name, column)
                } else {
                    names::index(name, column)
                };
                let columns_of = |scope: UniqueScope| -> Vec<String> {
                    let mut columns: Vec<String> = if *unique {
                        scope.leading_columns().iter().map(|c| (*c).to_owned()).collect()
                    } else {
                        vec!["tenant_id".to_owned()]
                    };
                    columns.push(column.to_owned());
                    columns
                };
                match table.index(&index) {
                    None => b.create(3, Some(name), op.clone()),
                    Some(found) if found.unique == *unique && found.columns == columns_of(*scope) => {}
                    Some(found) if *unique && found.unique && found.columns == columns_of(other_scope(*scope)) => {
                        // Kn-dev spec p9/03 C10: a unique field's index of the other scope.
                        b.update(
                            3,
                            Some(name),
                            DdlOp::DropIndex {
                                table: name.to_owned(),
                                column: column.to_owned(),
                                unique: true,
                            },
                        );
                        b.update(3, Some(name), op.clone());
                    }
                    Some(_) => b.failed(name, format!("index {index}"), "differs from the field's index".into()),
                }
            }
            _ => {}
        }
    }
}

/// The other unique scope.
fn other_scope(scope: UniqueScope) -> UniqueScope {
    match scope {
        UniqueScope::Node => UniqueScope::Tenant,
        UniqueScope::Tenant => UniqueScope::Node,
    }
}

/// Kn-dev spec p10/04 R2, R21, C2: a ledger collection's table carries the append-only and balance
/// triggers and the two indexes; a table of another collection that carries them is reported
/// (a guard is never dropped by reconcile: a ledger's guards are not the platform's to remove).
fn ledger_diff(b: &mut Builder<'_>, collection: &UserCollection, table: Option<&CatalogTable>) {
    let name = collection.name.as_str();
    let Some(table) = table else { return };
    let present = |trigger: &str| table.triggers.iter().any(|t| t == trigger);
    let Some(ledger) = &collection.ledger else {
        for trigger in kn_db::LEDGER_TRIGGERS {
            if present(trigger) {
                b.other(Some(name), format!("trigger {trigger}"), Action::Orphaned, None);
            }
        }
        return;
    };
    if kn_db::LEDGER_TRIGGERS.iter().all(|t| present(t)) {
        return;
    }
    let column_of = |field: &str| collection.field(field).map(|f| f.column.clone());
    let currency = |field: &str| column_of(field).map(|c| plan::money_currency_column(&c));
    let dimensions = ledger
        .key_fields()
        .into_iter()
        .map(column_of)
        .collect::<Option<Vec<_>>>();
    let (Some(mut index), Some(amount), Some(currency_column), Some(date)) = (
        dimensions,
        column_of(&ledger.amount),
        currency(&ledger.amount),
        column_of(&ledger.effective_date),
    ) else {
        b.failed(
            name,
            "ledger".into(),
            "names a field the collection does not have".into(),
        );
        return;
    };
    let (Some(posting_key), Some(entry_group), Some(line)) = (
        column_of(core_model::ledger::POSTING_KEY),
        column_of(core_model::ledger::ENTRY_GROUP),
        column_of(core_model::ledger::LINE),
    ) else {
        b.failed(name, "ledger".into(), "lacks its system fields".into());
        return;
    };
    index.push(currency_column.clone());
    index.push(date);
    b.create(
        3,
        Some(name),
        DdlOp::CreateLedgerGuards {
            table: name.to_owned(),
            amount_column: amount,
            currency_column,
            posting_key_column: posting_key,
            entry_group_column: entry_group,
            line_column: line,
            balance_index: index,
        },
    );
}

/// Kn-dev spec p9/03 R15, R18, C10: a table without its tree column, node-order index or the
/// policy set of its collection's tree settings gets them. The column is added with every row at
/// the root (R18); a policy set of other settings is replaced (`UPDATE`).
fn tree_diff(b: &mut Builder<'_>, collection: &UserCollection, table: &CatalogTable) {
    let name = collection.name.as_str();
    match table.column(kn_db::ORG_NODE_COLUMN) {
        None => b.create(2, Some(name), DdlOp::AddOrgNodeColumn { table: name.to_owned() }),
        Some(_) if !table.has_org_node_column() => b.failed(
            name,
            format!("column {}", kn_db::ORG_NODE_COLUMN),
            "is not uuid NOT NULL".into(),
        ),
        Some(_) => {}
    }
    let order = names::node_order(name);
    match table.index(&order) {
        None => b.create(2, Some(name), DdlOp::CreateNodeOrderIndex { table: name.to_owned() }),
        Some(_) if !table.has_node_order_index(name) => {
            b.failed(name, format!("index {order}"), "differs from the template".into());
        }
        Some(_) => {}
    }
    // Kn-dev spec p9/12 R27: every user collection's table carries the freeze trigger.
    if !table.triggers.iter().any(|t| t == kn_db::FROZEN_TRIGGER) {
        b.create(2, Some(name), DdlOp::CreateFrozenTrigger { table: name.to_owned() });
    }
    let wanted = plan::tree_policies(collection.tree);
    if table.tree_scope != Some(wanted) {
        let op = DdlOp::ReplaceTreePolicies {
            table: name.to_owned(),
            scope: wanted,
        };
        if table.has_tree_policies {
            b.update(2, Some(name), op);
        } else {
            b.create(2, Some(name), op);
        }
    }
}

/// Reconciles the tenant of `tx` and returns its items: applies the diff when nothing failed.
/// The caller commits when no item failed, else rolls back.
pub async fn reconcile_tenant(
    tx: &mut TenantTx<'_>,
    registry: &SystemCollectionRegistry,
    lock_timeout: Duration,
) -> Result<Vec<Item>, StorageError> {
    let desired = definition::load_all(tx).await?;
    let tenant = tx.tenant().as_uuid();
    let schema = tx.data_schema().clone();
    let meters = meter_mismatches(tx).await?;
    let mut session = tx.ddl(lock_timeout).await.map_err(|e| match e {
        kn_db::DbError::LockTimeout => StorageError::Busy,
        other => StorageError::Db(other),
    })?;
    let actual = session.catalog().await?;
    let diff = diff(tenant, &schema, registry, &desired, &actual);
    let mut items: Vec<Item> = Vec::new();
    if diff.failed() {
        items.extend(diff.others);
        // The transaction rolls back; nothing was applied.
        session.finish().await?;
        return Ok(items);
    }
    for (item, op) in diff.ops {
        if let Err(error) = session.apply(&op).await {
            items.push(Item {
                action: Action::Failed,
                detail: Some(error.to_string()),
                ..item
            });
            return Ok(items);
        }
        items.push(item);
    }
    items.extend(diff.others);
    items.extend(meters);
    session.finish().await?;
    Ok(items)
}

/// The trigger every node meter has ([`kn_db::NODE_METER_TRIGGERS`]' first): its presence marks a
/// metered table.
const METER_TRIGGER: &str = kn_db::NODE_METER_TRIGGERS[0].0;

/// Kn-dev spec p9/11 R10: a user table whose node meter trigger and active quotas disagree, as an
/// `ORPHANED` item with a detail (reconcile never adds or drops a meter: the quota's own write and
/// the `build-quota-meters` step do, and `org-tree recount-usage` rebuilds the counts). A trigger
/// with no active quota counts for nothing; an active quota with no trigger stops counting.
pub async fn meter_mismatches(tx: &mut TenantTx<'_>) -> Result<Vec<Item>, StorageError> {
    let tenant = tx.tenant().as_uuid();
    let schema = tx.data_schema().as_str().to_owned();
    let triggered: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_catalog.pg_trigger t \
         JOIN pg_catalog.pg_class c ON c.oid = t.tgrelid \
         JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = $1 AND t.tgname = $2 ORDER BY 1",
    )
    .bind(&schema)
    .bind(METER_TRIGGER)
    .fetch_all(tx.conn())
    .await
    .map_err(|e| StorageError::Db(e.into()))?;
    let counted: Vec<String> = sqlx::query_scalar(
        "SELECT meter_table FROM node_quota \
         WHERE tenant_id = $1 AND active AND meter = 'records' AND meter_table IS NOT NULL \
         UNION SELECT meter_table FROM member_quota \
         WHERE tenant_id = $1 AND active AND meter_table IS NOT NULL ORDER BY 1",
    )
    .bind(tenant)
    .fetch_all(tx.conn())
    .await
    .map_err(|e| StorageError::Db(e.into()))?;
    let item = |table: &String, detail: &str| Item {
        tenant,
        collection: None,
        object: format!("node meter {table}"),
        action: Action::Orphaned,
        detail: Some(detail.to_owned()),
    };
    let mut items: Vec<Item> = triggered
        .iter()
        .filter(|t| !counted.contains(t))
        .map(|t| item(t, "a node meter trigger with no active quota"))
        .collect();
    items.extend(
        counted
            .iter()
            .filter(|t| !triggered.contains(t))
            .map(|t| item(t, "an active quota with no node meter trigger: run build-quota-meters")),
    );
    Ok(items)
}

/// The whole step: every tenant in `scopes`, one `TenantTx` each; a tenant with a `FAILED` item
/// rolls back alone, and the step then fails. The report goes to `out`, line by line.
pub async fn run(
    db: &Db,
    registry: &SystemCollectionRegistry,
    scopes: &[TenantScope],
    lock_timeout: Duration,
    out: &(dyn Fn(&str) + Send + Sync),
) -> Result<Report, Failures> {
    let mut report = Report::default();
    for scope in scopes {
        let tenant = scope.id().as_uuid();
        let mut tx = db
            .begin_tenant(scope, kn_db::NodeBinding::root("core-storage:reconcile"))
            .await?;
        tx.export_write_guard(ExportGuardMode::RowExclusive).await?;
        let items = match reconcile_tenant(&mut tx, registry, lock_timeout).await {
            Ok(items) => items,
            Err(error) => vec![Item {
                tenant,
                collection: None,
                object: format!("schema {}", scope.data_schema().as_str()),
                action: Action::Failed,
                detail: Some(error.to_string()),
            }],
        };
        let failed = items.iter().any(|i| i.action == Action::Failed);
        if failed {
            tracing::error!(%tenant, "reconcile failed; the tenant is rolled back");
            if let Err(error) = tx.rollback().await {
                tracing::warn!(%tenant, %error, "rollback after a failed reconcile");
            }
            report.tenants.failed += 1;
        } else {
            tx.commit().await?;
            if items.iter().any(|i| i.action == Action::Create) {
                report.tenants.reconciled += 1;
            } else {
                report.tenants.current += 1;
            }
        }
        report.items.extend(items);
    }
    for line in report.lines() {
        out(&line);
    }
    let mut failures = Failures::new();
    for item in report.items.iter().filter(|i| i.action == Action::Failed) {
        failures.push(format!(
            "tenant {} {}: {}",
            item.tenant,
            item.object,
            item.detail.as_deref().unwrap_or("failed")
        ));
    }
    failures.into_result().map(|()| report)
}

#[cfg(test)]
mod tests;
