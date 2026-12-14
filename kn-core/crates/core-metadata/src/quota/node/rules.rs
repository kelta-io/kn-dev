//! The write checks and effects of `node-quotas` (kn-dev spec p9/11 R1, R10, R33), the counter
//! effects of `member-quotas` (R34) and the guards that keep a capped collection counted.

use std::sync::Arc;
use std::time::Duration;

use core_model::{Collection, TreeScope};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_config::Live;
use kn_outbox::PendingReceipt;
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::meters::{self, Kind};
use super::{NODE_QUOTAS, RECORDS};
use crate::definitions::tenant_tx;
use crate::error::{FieldError, WriteError};
use crate::hooks::{DeleteEffect, DeleteGuard, EffectHook, HookContext, HooksBuilder, StoredRead, ValidatorHook};
use crate::quota::member::{MAX_LIMIT, MEMBER_QUOTAS, where_problems};
use crate::store::{Record, Tx, on_conn};

/// `422`: a `records` quota's collection is not a node-scoped tenant data collection.
pub const NODE_QUOTA_COLLECTION_INVALID: &str = "NODE_QUOTA_COLLECTION_INVALID";
/// `422`: the quota's `where` is not a spec p2/06 `where` of the collection.
pub const NODE_QUOTA_WHERE_INVALID: &str = "NODE_QUOTA_WHERE_INVALID";
/// `422`: the tenant already holds `quotas.node.max-active` active node quotas.
pub const NODE_QUOTA_LIMIT: &str = "NODE_QUOTA_LIMIT";
/// `400`: `collection` or `where` on a meter that takes none.
pub const NOT_APPLICABLE: &str = "notApplicable";
/// `400`: `nodeTypes` names the root's type.
pub const ROOT_TYPE_NOT_ALLOWED: &str = "rootTypeNotAllowed";
/// The setting: how many active node quotas a tenant may hold.
pub const MAX_ACTIVE: &str = "quotas.node.max-active";
const DEFAULT_MAX_ACTIVE: u64 = 50;
/// The root's node type (spec p9/01: reserved).
const ROOT_TYPE: &str = "root";
const COLLECTIONS: &str = "collections";
const IN_USE: &str = "IN_USE";

/// Binds the `node-quotas` checks and meter effects, the `member-quotas` meter effects and the
/// `collections` guards of a counted collection.
pub fn bind(builder: HooksBuilder, settings: &Settings, lock_timeout: Live<Duration>) -> HooksBuilder {
    let node = Arc::new(NodeMeter {
        kind: Kind::Node,
        lock_timeout: lock_timeout.clone(),
    });
    let member = Arc::new(NodeMeter {
        kind: Kind::Member,
        lock_timeout,
    });
    let counted = Arc::new(CountedCollection);
    builder
        .validator(
            NODE_QUOTAS,
            "node-quota-rules",
            Arc::new(NodeQuotaRules {
                settings: settings.clone(),
            }),
        )
        .effect(NODE_QUOTAS, "node-quota-meter", node.clone())
        .delete_effect(NODE_QUOTAS, "node-quota-meter", node)
        .effect(MEMBER_QUOTAS, "member-quota-meter", member.clone())
        .delete_effect(MEMBER_QUOTAS, "member-quota-meter", member)
        .validator(COLLECTIONS, "node-quota-counted", counted.clone())
        .delete_guard(COLLECTIONS, "node-quota-counted", counted)
}

fn refused(field: &str, code: &str, detail: impl Into<String>, meta: Map<String, Value>) -> WriteError {
    WriteError::View {
        status: 422,
        errors: vec![FieldError::new(field, code, detail).with_meta(meta)],
    }
}

fn present(record: &Record, field: &str) -> bool {
    record.get(field).is_some_and(|v| !v.is_null())
}

/// R1's `400`s: what each meter takes, no root type, the default's range.
pub fn row_problems(after: &Record) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let records = after.get("meter").and_then(Value::as_str) == Some(RECORDS);
    if records {
        if !present(after, "collection") {
            errors.push(FieldError::new(
                "collection",
                "required",
                "A records quota names its collection",
            ));
        }
    } else {
        if present(after, "collection") {
            errors.push(FieldError::new(
                "collection",
                NOT_APPLICABLE,
                "Only a records quota names a collection",
            ));
        }
        if present(after, "where") {
            errors.push(FieldError::new(
                "where",
                NOT_APPLICABLE,
                "Only a records quota has a where",
            ));
        }
    }
    if let Some(types) = after.get("nodeTypes").and_then(Value::as_array) {
        for (i, name) in types.iter().enumerate() {
            if name.as_str() == Some(ROOT_TYPE) {
                errors.push(FieldError::new(
                    &format!("nodeTypes/{i}"),
                    ROOT_TYPE_NOT_ALLOWED,
                    "The root is never capped by a node quota: its limits are the tenant's",
                ));
            }
        }
    }
    match after.get("default") {
        None | Some(Value::Null) => {}
        Some(Value::Number(n)) if n.as_i64().is_some_and(|n| (0..=MAX_LIMIT).contains(&n)) => {}
        Some(_) => errors.push(FieldError::new(
            "default",
            "type",
            format!("default is an integer from 0 to {MAX_LIMIT}, or null"),
        )),
    }
    errors
}

struct NodeQuotaRules {
    settings: Settings,
}

impl ValidatorHook for NodeQuotaRules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let errors = row_problems(after);
            if !errors.is_empty() || !matches!(tx, Tx::Tenant(_)) {
                return Ok(errors);
            }
            if let Some(name) = after.get("collection").and_then(Value::as_str) {
                let Some(collection) = meters::user_collection(context.registry, tx, name).await? else {
                    return Err(refused(
                        "collection",
                        NODE_QUOTA_COLLECTION_INVALID,
                        "A node quota counts a node-scoped tenant data collection",
                        Map::from_iter([("reason".to_owned(), json!("not-a-tenant-collection"))]),
                    ));
                };
                collection_problem(tx, &collection).await?;
                if let Some(matching) = after.get("where").filter(|v| !v.is_null()) {
                    let problems = where_problems(&collection.spec, matching);
                    if !problems.is_empty() {
                        return Err(refused(
                            "where",
                            NODE_QUOTA_WHERE_INVALID,
                            problems.join("; "),
                            Map::new(),
                        ));
                    }
                }
            }
            if after.get("active").and_then(Value::as_bool).unwrap_or(true) {
                let tenant = tx
                    .tenant()
                    .ok_or_else(|| WriteError::Internal("a node quota needs a tenant".to_owned()))?;
                let view = self
                    .settings
                    .tenant(tenant)
                    .await
                    .map_err(|_| WriteError::Internal("node quota settings unavailable".to_owned()))?;
                let limit = view.u64_or(MAX_ACTIVE, DEFAULT_MAX_ACTIVE);
                let own = after
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|id| Uuid::parse_str(id).ok());
                let held: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM node_quota WHERE active AND ($1::uuid IS NULL OR id <> $1)",
                )
                .bind(own)
                .fetch_one(tenant_tx(tx)?.conn())
                .await?;
                if u64::try_from(held).unwrap_or(u64::MAX) >= limit {
                    return Err(refused(
                        "active",
                        NODE_QUOTA_LIMIT,
                        format!("A tenant can hold at most {limit} active node quotas"),
                        Map::from_iter([("limit".to_owned(), json!(limit))]),
                    ));
                }
            }
            Ok(Vec::new())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

/// R1: a node quota counts a tenant data collection with `treeScope: node` that people write.
async fn collection_problem(tx: &mut Tx<'_, '_>, collection: &Collection) -> Result<(), WriteError> {
    let Some(id) = collection.id else {
        return Err(refused(
            "collection",
            NODE_QUOTA_COLLECTION_INVALID,
            "A node quota counts a tenant data collection",
            Map::from_iter([("reason".to_owned(), json!("not-a-tenant-collection"))]),
        ));
    };
    let writable_by: Option<String> = sqlx::query_scalar("SELECT writable_by FROM collection WHERE id = $1")
        .bind(id)
        .fetch_one(tenant_tx(tx)?.conn())
        .await?;
    if writable_by.is_some() {
        return Err(refused(
            "collection",
            NODE_QUOTA_COLLECTION_INVALID,
            "A collection only a module writes cannot carry a node quota",
            Map::from_iter([("reason".to_owned(), json!("writable-by"))]),
        ));
    }
    if collection.tree.scope != TreeScope::Node {
        return Err(refused(
            "collection",
            NODE_QUOTA_COLLECTION_INVALID,
            "A node quota counts a collection whose treeScope is node",
            Map::from_iter([("reason".to_owned(), json!("tree-scope"))]),
        ));
    }
    Ok(())
}

/// R10, R34: a quota's counter follows its row.
struct NodeMeter {
    kind: Kind,
    lock_timeout: Live<Duration>,
}

fn uuid_of(record: &Record, field: &str) -> Option<Uuid> {
    record
        .get(field)
        .and_then(Value::as_str)
        .and_then(|t| Uuid::parse_str(t).ok())
}

impl NodeMeter {
    /// Whether the row counts rows of a collection at all.
    fn counts(&self, record: &Record) -> bool {
        match self.kind {
            Kind::Node => record.get("meter").and_then(Value::as_str) == Some(RECORDS),
            Kind::Member => true,
        }
    }

    fn is_active(record: &Record) -> bool {
        record.get("active").and_then(Value::as_bool).unwrap_or(true)
    }

    /// What decides the counter: the collection, `where` and `active`.
    fn shape(record: &Record) -> (Option<&Value>, Option<&Value>, bool) {
        (record.get("collection"), record.get("where"), Self::is_active(record))
    }
}

impl EffectHook for NodeMeter {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            if !matches!(tx, Tx::Tenant(_)) || !self.counts(stored) {
                return Ok(Vec::new());
            }
            let Some(id) = uuid_of(stored, "id") else {
                return Ok(Vec::new());
            };
            let stored_table = meters::stored_table(tx, self.kind, id).await?;
            if previous.is_some_and(|p| Self::shape(p) == Self::shape(stored)) && stored_table.is_some() {
                return Ok(Vec::new());
            }
            let name = stored.get("collection").and_then(Value::as_str).unwrap_or_default();
            let collection = meters::user_collection(context.registry, tx, name).await?;
            let counted = collection.as_ref().map(|c| {
                let owner = match self.kind {
                    Kind::Node => None,
                    Kind::Member => Some(c.spec.owner.as_ref().map_or("createdBy", |o| o.field.as_str())),
                };
                meters::counted(c, stored.get("where"), owner)
            });
            meters::stamp(tx, self.kind, id, counted.as_ref()).await?;
            let now = counted
                .as_ref()
                .filter(|_| Self::is_active(stored))
                .map(|c| c.table.as_str());
            meters::rebuild(tx, self.lock_timeout.get(), self.kind, id, now, stored_table.as_deref()).await?;
            Ok(Vec::new())
        }
        .boxed()
    }
}

impl DeleteEffect for NodeMeter {
    fn after_delete<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        deleted: &'a Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if !matches!(tx, Tx::Tenant(_)) || !self.counts(deleted) {
                return Ok(());
            }
            let Some(id) = uuid_of(deleted, "id") else {
                return Ok(());
            };
            // The row is gone: its counter rows go by id (`member_quota_usage` by its foreign key
            // too), and the table's trigger once nothing else counts it. Only the collection's
            // table is known now: a user collection's table is its name (spec p1/07).
            let table = deleted.get("collection").and_then(Value::as_str);
            meters::rebuild(tx, self.lock_timeout.get(), self.kind, id, None, table).await
        }
        .boxed()
    }
}

/// R1, R33: a collection an active `records` node quota counts is not deleted, deactivated or
/// moved off `treeScope: node`: `409 IN_USE`, dependants `node-quotas`.
struct CountedCollection;

async fn quotas_counting(tx: &mut Tx<'_, '_>, collection: &str) -> Result<Vec<String>, WriteError> {
    let query = sqlx::query_scalar::<_, String>(
        "SELECT name FROM node_quota WHERE active AND meter = 'records' AND collection = $1 ORDER BY name",
    )
    .bind(collection);
    Ok(on_conn!(tx, |conn| query.fetch_all(conn).await)?)
}

fn in_use(collection: &str, quotas: &[String]) -> WriteError {
    let dependants: Vec<Value> = quotas
        .iter()
        .map(|name| json!({"type": NODE_QUOTAS, "key": name, "path": "/collection"}))
        .collect();
    let mut meta = Map::new();
    meta.insert("dependantCount".into(), json!(dependants.len()));
    meta.insert("dependants".into(), Value::Array(dependants));
    WriteError::Conflict {
        code: IN_USE,
        detail: format!(
            "collection '{collection}' is counted by node quota {}",
            quotas.join(", ")
        ),
        meta,
    }
}

impl ValidatorHook for CountedCollection {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(before) = before else {
                return Ok(Vec::new());
            };
            if !matches!(tx, Tx::Tenant(_)) {
                return Ok(Vec::new());
            }
            let deactivated =
                before.get("active") != Some(&Value::Bool(false)) && after.get("active") == Some(&Value::Bool(false));
            let scope = crate::tree_scope::SCOPE;
            let off_node = after.get(scope).is_some_and(|s| s.as_str() != Some("node"))
                && before.get(scope).and_then(Value::as_str).unwrap_or("node") == "node"
                && before.get(scope) != after.get(scope);
            if !deactivated && !off_node {
                return Ok(Vec::new());
            }
            let name = after.get("name").and_then(Value::as_str).unwrap_or_default();
            let quotas = quotas_counting(tx, name).await?;
            if quotas.is_empty() {
                return Ok(Vec::new());
            }
            Err(in_use(name, &quotas))
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

impl DeleteGuard for CountedCollection {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if !matches!(tx, Tx::Tenant(_)) {
                return Ok(());
            }
            let name = record.get("name").and_then(Value::as_str).unwrap_or_default();
            let quotas = quotas_counting(tx, name).await?;
            if quotas.is_empty() {
                Ok(())
            } else {
                Err(in_use(name, &quotas))
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}
