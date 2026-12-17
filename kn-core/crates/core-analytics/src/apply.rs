//! Applying a declaration (kn-dev spec p10/17 R12-R14, R20, R24, R28, R30-R33): the published
//! schema, its views and grants rendered in the tenant's DDL session, the applied contract and the
//! change rows stored, the drift set. Every function runs in the caller's [`TenantTx`], so a
//! failure rolls the saving write back (R32).

use std::collections::BTreeSet;
use std::time::Duration;

use core_metadata::WriteError;
use core_model::SystemCollectionRegistry;
use core_storage::engine::{self, StorageError};
use kn_db::analytics::{AnalyticsOp, AnalyticsSchema, AnalyticsView, DataView, MetaRows, MetaValue, schema_name};
use kn_db::{ColumnType, DdlOp, TenantId, TenantTx};
use kn_settings::Settings;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::contract::{Change, ChangeKind, Contract, diff};
use crate::declaration::{self, Problem};
use crate::plan::{Planned, Switches, plan};
use crate::world::World;

/// The settings an apply reads (R7, R18, R20, R30).
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// `analytics.enabled`.
    pub enabled: bool,
    /// The planner's switches and limits.
    pub switches: Switches,
    /// `analytics.deprecation.min-days`.
    pub min_days: i64,
    /// `analytics.index.sync-rows`.
    pub sync_rows: i64,
    /// `analytics.watermark-lag-seconds`.
    pub watermark_lag: u32,
    /// `analytics.tombstone.retention-days`.
    pub retention_days: i64,
}

fn count(value: u64) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// The limits of `tenant` now.
pub async fn limits(settings: &Settings, tenant: TenantId) -> Result<Limits, WriteError> {
    let platform = settings.platform();
    let view = settings
        .tenant(tenant)
        .await
        .map_err(|e| WriteError::Internal(e.to_string()))?;
    Ok(Limits {
        enabled: platform.get_or("analytics.enabled", false),
        switches: Switches {
            pii_allowed: view.get_or("analytics.pii.allowed", false),
            sensitive_allowed: view.get_or("analytics.sensitive.allowed", false),
            max_views: count(view.u64_or("analytics.max-views", 50)),
            max_columns: count(view.u64_or("analytics.max-columns", 200)),
        },
        min_days: i64::try_from(view.u64_or("analytics.deprecation.min-days", 30)).unwrap_or(30),
        sync_rows: i64::try_from(platform.u64_or("analytics.index.sync-rows", 5_000_000)).unwrap_or(i64::MAX),
        watermark_lag: u32::try_from(view.u64_or("analytics.watermark-lag-seconds", 60)).unwrap_or(60),
        retention_days: i64::try_from(view.u64_or("analytics.tombstone.retention-days", 90)).unwrap_or(90),
    })
}

/// The stored item of an `analytics-schemas` row.
#[derive(Clone, Debug)]
pub struct Item {
    /// The declaration's name.
    pub name: String,
    /// Its version.
    pub version: u32,
    /// `active`, `deprecated`, `retired`, `applying` or `blocked`.
    pub status: String,
    /// `sunsetAt`, `YYYY-MM-DD`.
    pub sunset_at: Option<String>,
    /// `views`.
    pub views: Value,
    /// `policy`.
    pub policy: Value,
}

impl Item {
    /// The item of a record (the API's attribute names).
    pub fn of(record: &serde_json::Map<String, Value>) -> Option<Self> {
        Some(Self {
            name: record.get("name")?.as_str()?.to_owned(),
            version: u32::try_from(record.get("version")?.as_i64()?).ok()?,
            status: record
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("active")
                .to_owned(),
            sunset_at: record.get("sunsetAt").and_then(Value::as_str).map(str::to_owned),
            views: record.get("views").cloned().unwrap_or_else(|| json!([])),
            policy: record.get("policy").cloned().unwrap_or_else(|| json!({})),
        })
    }

    /// The collections its views read.
    pub fn collections(&self) -> BTreeSet<String> {
        self.views
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.get("collection").and_then(Value::as_str))
            .map(str::to_owned)
            .collect()
    }

    /// Whether its published schema exists: `active` or `deprecated` (or `applying`).
    pub fn published(&self) -> bool {
        matches!(self.status.as_str(), "active" | "deprecated" | "applying")
    }
}

/// Why a declaration did not plan.
#[derive(Debug)]
pub enum PlanFailure {
    /// The declaration's own problems.
    Problems(Vec<Problem>),
    /// The write itself failed.
    Write(WriteError),
}

impl From<WriteError> for PlanFailure {
    fn from(e: WriteError) -> Self {
        PlanFailure::Write(e)
    }
}

fn sql(e: sqlx::Error) -> WriteError {
    WriteError::Database(e)
}

/// The contract applied before for `(name, version)`.
pub async fn previous_contract(
    tx: &mut TenantTx<'_>,
    name: &str,
    version: u32,
) -> Result<Option<Contract>, WriteError> {
    let row: Option<Value> =
        sqlx::query_scalar("SELECT contract FROM analytics_schema_applied WHERE name = $1 AND version = $2")
            .bind(name)
            .bind(i32::try_from(version).unwrap_or(i32::MAX))
            .fetch_optional(tx.conn())
            .await
            .map_err(sql)?;
    Ok(row.and_then(|v| serde_json::from_value(v).ok()))
}

/// Parses and plans `item` against the tenant's collections (R2-R11, R31).
pub async fn plan_item(
    tx: &mut TenantTx<'_>,
    registry: &SystemCollectionRegistry,
    item: &Item,
    limits: &Limits,
    previous: Option<&Contract>,
) -> Result<(World, Planned), PlanFailure> {
    let declaration = declaration::parse(&item.views, &item.policy).map_err(PlanFailure::Problems)?;
    let world = World::load(tx, registry, &item.collections()).await?;
    let planned =
        plan(&item.name, &declaration, &world, &world, limits.switches, previous).map_err(PlanFailure::Problems)?;
    Ok((world, planned))
}

fn storage_error(e: StorageError) -> WriteError {
    match e {
        StorageError::Busy => WriteError::Unavailable {
            code: "SCHEMA_BUSY",
            detail: "The tenant's schema is busy; retry the change".into(),
            retry_after_secs: 1,
        },
        e => WriteError::Internal(e.to_string()),
    }
}

/// A change to tell the audit log and the `_schema_changes` view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    /// `view_added`, `column_added`, `deprecated`, `sunset_set`, `retired`, `redaction_tightened`
    /// or `blocked_column` (R33).
    pub kind: &'static str,
    /// The view, when the change is one's.
    pub view: Option<String>,
    /// The column.
    pub column: Option<String>,
}

fn notice_of(change: &Change) -> Option<Notice> {
    let kind = match change.kind {
        ChangeKind::ViewAdded => "view_added",
        ChangeKind::ColumnAdded => "column_added",
        ChangeKind::RedactionTightened => "redaction_tightened",
        _ => return None,
    };
    Some(Notice {
        kind,
        view: Some(change.view.clone()),
        column: change.column.clone(),
    })
}

/// What an apply did, for the audit log (R41) and the caller.
#[derive(Debug, Default)]
pub struct Outcome {
    /// The changes of the published surface (R33).
    pub notices: Vec<Notice>,
    /// Every published column as `view.column`.
    pub columns: Vec<String>,
    /// Columns now forced to null (R31).
    pub blocked: Vec<String>,
    /// Tables whose cursor index the job `analytics.index` builds (R20).
    pub deferred_indexes: Vec<String>,
    /// The analytics were disabled: nothing was rendered.
    pub disabled: bool,
}

/// A grant that applies to the tenant (R24).
#[derive(Clone, Debug)]
pub struct GrantRow {
    /// The login.
    pub role: String,
    /// The declarations named; empty means every one.
    pub declarations: Vec<String>,
    /// The node of a node-scoped grant.
    pub org_node: Option<Uuid>,
}

/// The live grants that name the transaction's tenant (R24), through `kn_analytics_grants()`, which pins the tenant.
pub async fn grants(tx: &mut TenantTx<'_>) -> Result<Vec<GrantRow>, WriteError> {
    let rows: Vec<(String, Vec<String>, Option<Uuid>)> = sqlx::query_as(
        "SELECT role, declarations, org_node FROM kn_analytics_grants() \
         WHERE state <> 'EXPIRED' AND (expires_at IS NULL OR expires_at > now()) ORDER BY id",
    )
    .fetch_all(tx.conn())
    .await
    .map_err(sql)?;
    Ok(rows
        .into_iter()
        .map(|(role, declarations, org_node)| GrantRow {
            role,
            declarations,
            org_node,
        })
        .collect())
}

fn text(s: impl Into<String>) -> MetaValue {
    MetaValue::Text(s.into())
}

fn meta_view(
    schema: &str,
    item: &Item,
    contract: &Contract,
    limits: &Limits,
    applied_at: &str,
    declared_at: &str,
) -> MetaRows {
    MetaRows {
        name: "_meta".into(),
        columns: vec![
            ("schema_name".into(), ColumnType::Text),
            ("declaration".into(), ColumnType::Text),
            ("version".into(), ColumnType::BigInt),
            ("status".into(), ColumnType::Text),
            ("declared_at".into(), ColumnType::Text),
            ("applied_at".into(), ColumnType::Text),
            ("contract_sha256".into(), ColumnType::Text),
            ("watermark".into(), ColumnType::Timestamptz),
            ("tombstone_retention_days".into(), ColumnType::BigInt),
        ],
        rows: vec![vec![
            text(schema),
            text(&item.name),
            MetaValue::Int(i64::from(item.version)),
            text(&item.status),
            text(declared_at),
            text(applied_at),
            text(contract.sha256()),
            MetaValue::WatermarkLag(limits.watermark_lag),
            MetaValue::Int(limits.retention_days),
        ]],
    }
}

fn columns_view(contract: &Contract) -> MetaRows {
    let mut rows = Vec::new();
    for view in &contract.views {
        for (index, column) in view.columns.iter().enumerate() {
            rows.push(vec![
                text(&view.name),
                text(&column.name),
                MetaValue::Int(i64::try_from(index + 1).unwrap_or(i64::MAX)),
                text(&column.data_type),
                text(&column.description),
                text(&column.classification),
                text(&column.redaction),
                MetaValue::Bool(column.nullable),
                text(&column.source_field),
            ]);
        }
    }
    MetaRows {
        name: "_columns".into(),
        columns: vec![
            ("view_name".into(), ColumnType::Text),
            ("column_name".into(), ColumnType::Text),
            ("ordinal".into(), ColumnType::BigInt),
            ("data_type".into(), ColumnType::Text),
            ("description".into(), ColumnType::Text),
            ("classification".into(), ColumnType::Text),
            ("redaction".into(), ColumnType::Text),
            ("nullable".into(), ColumnType::Boolean),
            ("source_field".into(), ColumnType::Text),
        ],
        rows,
    }
}

fn subtree_view(view: &DataView, node: Uuid) -> DataView {
    let mut scoped = view.clone();
    let has_node = view
        .columns
        .iter()
        .any(|c| c.source.as_deref() == Some(kn_db::policy::ORG_NODE_COLUMN));
    scoped.subtree = has_node.then_some(node);
    scoped
}

/// The statements that render one schema: the views, the meta views and the changes view.
fn schema_ops(
    schema: &AnalyticsSchema,
    item: &Item,
    planned: &Planned,
    limits: &Limits,
    node: Option<Uuid>,
    applied_at: &str,
    declared_at: &str,
) -> Vec<DdlOp> {
    let mut ops = vec![DdlOp::Analytics(AnalyticsOp::CreateSchema(schema.clone()))];
    for view in &planned.views {
        let data = match node {
            Some(node) => subtree_view(view, node),
            None => view.clone(),
        };
        ops.push(DdlOp::Analytics(AnalyticsOp::ReplaceView {
            schema: schema.clone(),
            view: AnalyticsView::Data(data),
        }));
    }
    for meta in [
        meta_view(
            schema.as_str(),
            item,
            &planned.contract,
            limits,
            applied_at,
            declared_at,
        ),
        columns_view(&planned.contract),
    ] {
        ops.push(DdlOp::Analytics(AnalyticsOp::ReplaceView {
            schema: schema.clone(),
            view: AnalyticsView::Meta(meta),
        }));
    }
    ops.push(DdlOp::Analytics(AnalyticsOp::ReplaceView {
        schema: schema.clone(),
        view: AnalyticsView::Changes,
    }));
    ops
}

fn names_declaration(grant: &GrantRow, name: &str) -> bool {
    grant.declarations.is_empty() || grant.declarations.iter().any(|d| d == name)
}

/// Every published schema of `(name, version)`: the tenant-wide one and a node-scoped one per
/// grant that names a node.
pub fn schemas_of(
    tx: &TenantTx<'_>,
    name: &str,
    version: u32,
    grants: &[GrantRow],
) -> Result<Vec<(AnalyticsSchema, Option<Uuid>)>, WriteError> {
    let internal = |e: kn_db::DbError| WriteError::Internal(e.to_string());
    let mut out = vec![(
        schema_name(tx.data_schema(), name, version, None).map_err(internal)?,
        None,
    )];
    let mut nodes = BTreeSet::new();
    for grant in grants.iter().filter(|g| names_declaration(g, name)) {
        if let Some(node) = grant.org_node
            && nodes.insert(node)
        {
            out.push((
                schema_name(tx.data_schema(), name, version, Some(node)).map_err(internal)?,
                Some(node),
            ));
        }
    }
    Ok(out)
}

async fn estimated_rows(tx: &mut TenantTx<'_>, table: &str) -> Result<i64, WriteError> {
    let qualified = format!("{}.\"{}\"", tx.data_schema().quoted(), table.replace('"', "\"\""));
    let rows: Option<i64> =
        sqlx::query_scalar("SELECT c.reltuples::bigint FROM pg_class c WHERE c.oid = to_regclass($1)")
            .bind(qualified)
            .fetch_optional(tx.conn())
            .await
            .map_err(sql)?;
    Ok(rows.unwrap_or(0))
}

/// Whether the cursor index of `table` exists and is valid (R20): a later apply of a large table
/// whose index the job built does not defer again.
pub async fn cursor_index_ready(tx: &mut TenantTx<'_>, table: &str) -> Result<bool, WriteError> {
    let name = kn_db::analytics::cursor_index(table).replace('"', "\"\"");
    let qualified = format!("{}.\"{name}\"", tx.data_schema().quoted());
    let valid: Option<bool> =
        sqlx::query_scalar("SELECT i.indisvalid FROM pg_index i WHERE i.indexrelid = to_regclass($1)")
            .bind(qualified)
            .fetch_optional(tx.conn())
            .await
            .map_err(sql)?;
    Ok(valid.unwrap_or(false))
}

// A declaration's rows belong to the tenant's root node, whose id is the tenant's (spec p9/01).
async fn record_change(tx: &mut TenantTx<'_>, schema: &str, notice: &Notice) -> Result<(), WriteError> {
    sqlx::query(
        "INSERT INTO analytics_schema_change (id, tenant_id, org_node_id, schema_name, at, kind, view_name, column_name, detail, updated_at) \
         VALUES ($1, $2, $2, $3, clock_timestamp(), $4, $5, $6, NULL, clock_timestamp())",
    )
    .bind(Uuid::now_v7())
    .bind(tx.tenant().as_uuid())
    .bind(schema)
    .bind(notice.kind)
    .bind(notice.view.as_deref())
    .bind(notice.column.as_deref())
    .execute(tx.conn())
    .await
    .map_err(sql)?;
    Ok(())
}

fn contract_columns(contract: &Contract) -> Vec<String> {
    contract
        .views
        .iter()
        .flat_map(|v| v.columns.iter().map(move |c| format!("{}.{}", v.name, c.name)))
        .collect()
}

/// Applies `item` (R32): renders the published schemas, the cursor indexes and the grants, stores
/// the applied contract and the change rows, sets `drift`. `previous` is the item before this
/// write, for the lifecycle notices.
pub async fn apply(
    tx: &mut TenantTx<'_>,
    registry: &SystemCollectionRegistry,
    lock_timeout: Duration,
    limits: &Limits,
    item: &Item,
    previous: Option<&Item>,
) -> Result<Outcome, WriteError> {
    let mut outcome = Outcome::default();
    if !limits.enabled {
        sqlx::query("UPDATE analytics_schema SET status = 'blocked', updated_at = clock_timestamp() WHERE name = $1 AND version = $2")
            .bind(&item.name)
            .bind(i32::try_from(item.version).unwrap_or(i32::MAX))
            .execute(tx.conn())
            .await
            .map_err(sql)?;
        outcome.disabled = true;
        return Ok(outcome);
    }
    let old = previous_contract(tx, &item.name, item.version).await?;
    let (_world, planned) = match plan_item(tx, registry, item, limits, old.as_ref()).await {
        Ok(planned) => planned,
        Err(PlanFailure::Write(e)) => return Err(e),
        Err(PlanFailure::Problems(problems)) => {
            let detail = problems
                .iter()
                .map(|p| format!("{}: {}", p.pointer, p.message))
                .collect::<Vec<_>>()
                .join("; ");
            return Err(WriteError::Internal(format!(
                "a validated declaration did not plan: {detail}"
            )));
        }
    };
    let grants = grants(tx).await?;
    let schemas = schemas_of(tx, &item.name, item.version, &grants)?;
    let now = jiff::Timestamp::now().to_string();
    let declared_at: String = sqlx::query_scalar(
        "SELECT to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') FROM analytics_schema WHERE name = $1 AND version = $2",
    )
    .bind(&item.name)
    .bind(i32::try_from(item.version).unwrap_or(i32::MAX))
    .fetch_optional(tx.conn())
    .await
    .map_err(sql)?
    .unwrap_or_else(|| now.clone());

    let mut ops = Vec::new();
    if planned.views.iter().any(|v| {
        v.columns
            .iter()
            .any(|c| c.redaction == kn_db::analytics::Redaction::Hash)
    }) {
        ops.push(DdlOp::Analytics(AnalyticsOp::EnsureKey {
            declaration: item.name.clone(),
        }));
    }
    let mut tables = BTreeSet::new();
    for view in planned.views.iter().filter(|v| !v.public) {
        tables.insert(view.table.clone());
    }
    for table in &tables {
        if estimated_rows(tx, table).await? > limits.sync_rows && !cursor_index_ready(tx, table).await? {
            outcome.deferred_indexes.push(table.clone());
        } else {
            ops.push(DdlOp::Analytics(AnalyticsOp::CreateCursorIndex {
                table: table.clone(),
            }));
        }
    }
    for (schema, node) in &schemas {
        ops.extend(schema_ops(schema, item, &planned, limits, *node, &now, &declared_at));
        for grant in grants
            .iter()
            .filter(|g| names_declaration(g, &item.name) && g.org_node == *node)
        {
            ops.push(DdlOp::Analytics(AnalyticsOp::Grant {
                schema: schema.clone(),
                role: grant.role.clone(),
            }));
        }
    }
    engine::apply(tx, lock_timeout, &ops).await.map_err(storage_error)?;

    // The contract and the change rows (R28, R33).
    let mut notices: Vec<Notice> = old
        .as_ref()
        .map(|old| diff(old, &planned.contract).iter().filter_map(notice_of).collect())
        .unwrap_or_default();
    if let Some(before) = previous {
        if item.status == "deprecated" && before.status != "deprecated" {
            notices.push(Notice {
                kind: "deprecated",
                view: None,
                column: None,
            });
        }
        if item.status == "deprecated" && before.sunset_at != item.sunset_at {
            notices.push(Notice {
                kind: "sunset_set",
                view: None,
                column: None,
            });
        }
    }
    for blocked in &planned.blocked {
        notices.push(Notice {
            kind: "blocked_column",
            view: Some(blocked.view.clone()),
            column: Some(blocked.column.clone()),
        });
        outcome.blocked.push(format!("{}.{}", blocked.view, blocked.column));
    }
    for (schema, _) in &schemas {
        for notice in &notices {
            record_change(tx, schema.as_str(), notice).await?;
        }
    }
    let contract = serde_json::to_value(&planned.contract).map_err(|e| WriteError::Internal(e.to_string()))?;
    sqlx::query(
        "INSERT INTO analytics_schema_applied (id, tenant_id, org_node_id, name, version, schema_name, contract, contract_sha256, applied_at, updated_at) \
         VALUES ($1, $2, $2, $3, $4, $5, $6, $7, clock_timestamp(), clock_timestamp()) \
         ON CONFLICT (tenant_id, name, version) DO UPDATE SET schema_name = EXCLUDED.schema_name, \
             contract = EXCLUDED.contract, contract_sha256 = EXCLUDED.contract_sha256, \
             applied_at = clock_timestamp(), updated_at = clock_timestamp()",
    )
    .bind(Uuid::now_v7())
    .bind(tx.tenant().as_uuid())
    .bind(&item.name)
    .bind(i32::try_from(item.version).unwrap_or(i32::MAX))
    .bind(schemas[0].0.as_str())
    .bind(contract)
    .bind(planned.contract.sha256())
    .execute(tx.conn())
    .await
    .map_err(sql)?;
    let drift = if outcome.blocked.is_empty() {
        "NONE"
    } else {
        "BLOCKED_COLUMN"
    };
    let status = if outcome.deferred_indexes.is_empty() {
        item.status.as_str()
    } else {
        "applying"
    };
    sqlx::query("UPDATE analytics_schema SET drift = $3, status = $4, updated_at = clock_timestamp() WHERE name = $1 AND version = $2")
        .bind(&item.name)
        .bind(i32::try_from(item.version).unwrap_or(i32::MAX))
        .bind(drift)
        .bind(status)
        .execute(tx.conn())
        .await
        .map_err(sql)?;
    outcome.columns = contract_columns(&planned.contract);
    outcome.notices = notices;
    Ok(outcome)
}

/// Retires `item` (R30): drops every published schema of it (their grants go with them), the cursor
/// index of a table no other published declaration reads, and records the change.
pub async fn retire(tx: &mut TenantTx<'_>, lock_timeout: Duration, item: &Item) -> Result<Outcome, WriteError> {
    let grants = grants(tx).await?;
    let schemas = schemas_of(tx, &item.name, item.version, &grants)?;
    let mut ops: Vec<DdlOp> = schemas
        .iter()
        .map(|(schema, _)| DdlOp::Analytics(AnalyticsOp::DropSchema(schema.clone())))
        .collect();
    // The tables this declaration's views read, and who else still reads them.
    let contract = previous_contract(tx, &item.name, item.version).await?;
    let others: Vec<(Value, String, i32)> = sqlx::query_as(
        "SELECT views, name, version FROM analytics_schema WHERE status IN ('active', 'deprecated', 'applying')",
    )
    .fetch_all(tx.conn())
    .await
    .map_err(sql)?;
    let still: BTreeSet<String> = others
        .iter()
        .filter(|(_, name, version)| !(name == &item.name && u32::try_from(*version).ok() == Some(item.version)))
        .flat_map(|(views, _, _)| {
            views
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.get("collection").and_then(Value::as_str).map(str::to_owned))
        })
        .collect();
    if let Some(contract) = contract {
        for view in &contract.views {
            if !still.contains(&view.collection) {
                // A system collection has no cursor index of ours: dropping is a no-op for it.
                ops.push(DdlOp::Analytics(AnalyticsOp::DropCursorIndex {
                    table: view.collection.clone(),
                }));
            }
        }
    }
    engine::apply(tx, lock_timeout, &ops).await.map_err(storage_error)?;
    let notice = Notice {
        kind: "retired",
        view: None,
        column: None,
    };
    for (schema, _) in &schemas {
        record_change(tx, schema.as_str(), &notice).await?;
    }
    Ok(Outcome {
        notices: vec![notice],
        ..Outcome::default()
    })
}

/// The declarations of the tenant whose schema is published: `active`, `deprecated` or `applying`.
pub async fn published_items(tx: &mut TenantTx<'_>) -> Result<Vec<Item>, WriteError> {
    items_where(tx, false).await
}

/// [`published_items`] and the `blocked` ones, whose schema may still exist (the catalog self-check
/// reads them, R38).
pub async fn checked_items(tx: &mut TenantTx<'_>) -> Result<Vec<Item>, WriteError> {
    items_where(tx, true).await
}

/// The status a declaration returns to after the job that held it `applying` or `blocked`: a
/// declaration with a sunset date is `deprecated` (R30), else `active`.
pub fn resting_status(item: &Item) -> &'static str {
    if item.sunset_at.is_some() {
        "deprecated"
    } else {
        "active"
    }
}

async fn items_where(tx: &mut TenantTx<'_>, blocked: bool) -> Result<Vec<Item>, WriteError> {
    let rows: Vec<(String, i32, String, Option<String>, Value, Value)> = sqlx::query_as(
        "SELECT name, version, status, to_char(sunset_at, 'YYYY-MM-DD'), views, policy FROM analytics_schema \
         WHERE status IN ('active', 'deprecated', 'applying') OR ($1 AND status = 'blocked') ORDER BY name, version",
    )
    .bind(blocked)
    .fetch_all(tx.conn())
    .await
    .map_err(sql)?;
    Ok(rows
        .into_iter()
        .filter_map(|(name, version, status, sunset_at, views, policy)| {
            Some(Item {
                name,
                version: u32::try_from(version).ok()?,
                status,
                sunset_at,
                views,
                policy,
            })
        })
        .collect())
}

/// Renders every published declaration `grant` names (the grant row is stored): the schemas exist
/// and the login holds them (R24, R25). Nothing is rendered while analytics are off.
pub async fn grant(
    tx: &mut TenantTx<'_>,
    registry: &SystemCollectionRegistry,
    lock_timeout: Duration,
    limits: &Limits,
    grant: &GrantRow,
) -> Result<(), WriteError> {
    if !limits.enabled {
        return Ok(());
    }
    for item in published_items(tx).await? {
        if names_declaration(grant, &item.name) {
            apply(tx, registry, lock_timeout, limits, &item, None).await?;
        }
    }
    Ok(())
}

/// Takes `grant` (already removed from the table, or expired) away: the login's privileges on each
/// schema it named, and a node-scoped schema no other grant uses (R24, R25).
pub async fn ungrant(tx: &mut TenantTx<'_>, lock_timeout: Duration, grant: &GrantRow) -> Result<(), WriteError> {
    let remaining: Vec<GrantRow> = grants(tx)
        .await?
        .into_iter()
        .filter(|g| g.role != grant.role || g.org_node != grant.org_node)
        .collect();
    let mut ops = Vec::new();
    for item in published_items(tx).await? {
        if !names_declaration(grant, &item.name) {
            continue;
        }
        let internal = |e: kn_db::DbError| WriteError::Internal(e.to_string());
        let schema = schema_name(tx.data_schema(), &item.name, item.version, grant.org_node).map_err(internal)?;
        let shared = grant.org_node.is_some()
            && remaining
                .iter()
                .any(|g| g.org_node == grant.org_node && names_declaration(g, &item.name));
        if grant.org_node.is_some() && !shared {
            ops.push(DdlOp::Analytics(AnalyticsOp::DropSchema(schema)));
        } else {
            ops.push(DdlOp::Analytics(AnalyticsOp::Revoke {
                schema,
                role: grant.role.clone(),
            }));
        }
    }
    engine::apply(tx, lock_timeout, &ops).await.map_err(storage_error)
}

/// Blocks `item` (R38): every login that holds one of its schemas loses it at once, and the
/// declaration is `blocked` until the catalog is clean again (the health job re-applies it then).
pub async fn block(
    tx: &mut TenantTx<'_>,
    lock_timeout: Duration,
    item: &Item,
    grants: &[GrantRow],
) -> Result<(), WriteError> {
    let mut ops = Vec::new();
    for (schema, node) in schemas_of(tx, &item.name, item.version, grants)? {
        for grant in grants
            .iter()
            .filter(|g| names_declaration(g, &item.name) && g.org_node == node)
        {
            ops.push(DdlOp::Analytics(AnalyticsOp::Revoke {
                schema: schema.clone(),
                role: grant.role.clone(),
            }));
        }
    }
    engine::apply(tx, lock_timeout, &ops).await.map_err(storage_error)?;
    sqlx::query("UPDATE analytics_schema SET status = 'blocked', updated_at = clock_timestamp() WHERE name = $1 AND version = $2")
        .bind(&item.name)
        .bind(i32::try_from(item.version).unwrap_or(i32::MAX))
        .execute(tx.conn())
        .await
        .map_err(sql)?;
    Ok(())
}

/// Stores the drift of `(name, version)` (R36).
pub async fn set_drift(tx: &mut TenantTx<'_>, item: &Item, drift: &str) -> Result<(), WriteError> {
    sqlx::query(
        "UPDATE analytics_schema SET drift = $3, updated_at = clock_timestamp() WHERE name = $1 AND version = $2",
    )
    .bind(&item.name)
    .bind(i32::try_from(item.version).unwrap_or(i32::MAX))
    .bind(drift)
    .execute(tx.conn())
    .await
    .map_err(sql)?;
    Ok(())
}

/// The stored drift of `(name, version)`.
pub async fn stored_drift(tx: &mut TenantTx<'_>, item: &Item) -> Result<Option<String>, WriteError> {
    let found: Option<Option<String>> =
        sqlx::query_scalar("SELECT drift FROM analytics_schema WHERE name = $1 AND version = $2")
            .bind(&item.name)
            .bind(i32::try_from(item.version).unwrap_or(i32::MAX))
            .fetch_optional(tx.conn())
            .await
            .map_err(sql)?;
    Ok(found.flatten())
}

/// Stores when the newest change of `item`'s tables happened (R35), as Unix seconds; written only
/// when it moved.
pub async fn set_last_change(tx: &mut TenantTx<'_>, item: &Item, newest: Option<f64>) -> Result<(), WriteError> {
    sqlx::query(
        "UPDATE analytics_schema SET last_change_at = to_timestamp($3::float8) \
         WHERE name = $1 AND version = $2 AND last_change_at IS DISTINCT FROM to_timestamp($3::float8)",
    )
    .bind(&item.name)
    .bind(i32::try_from(item.version).unwrap_or(i32::MAX))
    .bind(newest)
    .execute(tx.conn())
    .await
    .map_err(sql)?;
    Ok(())
}
