//! Node quotas (kn-dev spec p9/11 R1–R8, R16): write stage 8c, the caps it reads and the
//! subtree usage it compares them with.
//!
//! A node quota caps what a node of a listed type and everything below it may hold: rows of a
//! collection, seats, portal seats or child nodes. Stage 8c runs right after 8b for the same
//! writers. For each pair (quota Q, capped node X) the write adds to, it takes spec p2/06's
//! advisory lock on (tenant, Q, X) in R5's order, reads X's subtree usage and refuses
//! `409 QUOTA_EXCEEDED` with `meta.kind` `node` when `used + k` passes the cap.
//!
//! Direct usage per node lives in `org_node_usage`, kept by the triggers of migration 0150 and
//! kn-db's `DdlOp::AddNodeMeter`; nothing here writes it (`scans::org_node_usage_has_no_rust_writer`).
//! The stage reads it before the write's own statement, whose trigger runs at the store.
//!
//! [`meters`] builds a quota's counter in the write that defines it (R10), for node quotas and,
//! by Craig's decision of 2026-12-13 (R34), for member quotas too.

pub mod meters;
pub mod rules;

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::QUOTA_EXCEEDED;
use super::member::MAX_LIMIT;
use crate::actor::Actor;
use crate::error::WriteError;
use crate::store::{self, Record, Tx, on_conn};
use core_model::Collection;

/// The `node-quotas` collection.
pub const NODE_QUOTAS: &str = "node-quotas";
/// The `node-entitlements` collection.
pub const NODE_ENTITLEMENTS: &str = "node-entitlements";
const ORG_NODES: &str = "org-nodes";
const ORG_ASSIGNMENTS: &str = "org-assignments";
const USERS: &str = "users";

/// The meter of a `seats` quota.
pub const SEATS: &str = "seats";
/// The meter of a `portal-seats` quota.
pub const PORTAL_SEATS: &str = "portal-seats";
/// The meter of a `nodes` quota.
pub const NODES: &str = "nodes";
/// The meter of a `records` quota.
pub const RECORDS: &str = "records";

/// Where a node's cap came from (R3, R23 `limitSource`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitSource {
    /// The node's own `entitlementOverrides`.
    Override,
    /// The node's `node-entitlements` row.
    Entitlement,
    /// The quota's `default`.
    Default,
}

impl LimitSource {
    /// The wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            LimitSource::Override => "override",
            LimitSource::Entitlement => "entitlement",
            LimitSource::Default => "default",
        }
    }
}

/// One step of R3's order: `None` is "no value here, read the next step"; `Some(None)` is no
/// limit; `Some(Some(n))` a cap. `false` is 0, `true` and `null` are no limit, an integer is the
/// cap (clamped to 0..=1e9); an absent key, an array or any other value is no value.
pub fn step(value: Option<&Value>) -> Option<Option<i64>> {
    match value? {
        Value::Bool(false) => Some(Some(0)),
        Value::Bool(true) | Value::Null => Some(None),
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_u64().map(|_| MAX_LIMIT))
            .or_else(|| n.as_f64().map(|f| if f < 0.0 { 0 } else { MAX_LIMIT }))
            .map(|n| Some(n.clamp(0, MAX_LIMIT))),
        _ => None,
    }
}

/// R3: the cap of a node for one entitlement key, and where it came from. `overrides` is the
/// node's `entitlementOverrides`, `bought` its `node-entitlements` row's `values`, `default` the
/// quota's (`None`: no limit).
pub fn cap(
    overrides: Option<&Value>,
    bought: Option<&Value>,
    key: &str,
    default: Option<i64>,
) -> (Option<i64>, LimitSource) {
    if let Some(cap) = step(overrides.and_then(|o| o.get(key))) {
        return (cap, LimitSource::Override);
    }
    if let Some(cap) = step(bought.and_then(|b| b.get(key))) {
        return (cap, LimitSource::Entitlement);
    }
    (default, LimitSource::Default)
}

/// A quota's stored `default`: a number is the cap, JSON `null` or none is no limit.
pub fn default_of(value: Option<&Value>) -> Option<i64> {
    match value {
        Some(Value::Number(_)) => step(value).flatten(),
        _ => None,
    }
}

/// One active node quota, as stage 8c and the usage read run it.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeQuota {
    /// The row's id (a `records` meter is `quota:<id>`).
    pub id: Uuid,
    /// `name`.
    pub name: String,
    /// `label`.
    pub label: String,
    /// `meter`.
    pub meter: String,
    /// `collection` (`records` only).
    pub collection: Option<String>,
    /// `where`: field name → the values a counted row's field holds.
    pub matching: Vec<(String, Vec<Value>)>,
    /// `nodeTypes`.
    pub node_types: Vec<String>,
    /// `entitlement`.
    pub entitlement: String,
    /// `default`: `None` is no limit.
    pub default: Option<i64>,
    /// `message`.
    pub message: Option<String>,
}

impl NodeQuota {
    /// The counter's meter in `org_node_usage`.
    pub fn counter(&self) -> String {
        if self.meter == RECORDS {
            format!("quota:{}", self.id)
        } else {
            self.meter.clone()
        }
    }

    /// Whether `record` counts (a `records` quota's `where`).
    pub fn matches(&self, record: &Record) -> bool {
        self.matching
            .iter()
            .all(|(field, values)| values.contains(record.get(field).unwrap_or(&Value::Null)))
    }
}

type QuotaRow = (
    Uuid,
    String,
    String,
    String,
    Option<String>,
    Option<Value>,
    Value,
    String,
    Option<Value>,
    Option<String>,
);

fn quota_of(row: QuotaRow) -> NodeQuota {
    let (id, name, label, meter, collection, matching, node_types, entitlement, default, message) = row;
    let matching = matching
        .and_then(|m| m.as_object().cloned())
        .map(|m| {
            m.into_iter()
                .map(|(field, values)| (field, values.as_array().cloned().unwrap_or_default()))
                .collect()
        })
        .unwrap_or_default();
    let node_types = node_types
        .as_array()
        .map(|types| types.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default();
    NodeQuota {
        id,
        name,
        label,
        meter,
        collection,
        matching,
        node_types,
        entitlement,
        default: default_of(default.as_ref()),
        message,
    }
}

/// The tenant's active node quotas, by name.
pub async fn active(tx: &mut Tx<'_, '_>) -> Result<Vec<NodeQuota>, WriteError> {
    let query = sqlx::query_as::<_, QuotaRow>(
        "SELECT id, name, label, meter, collection, where_filter, node_types, entitlement, default_limit, message \
         FROM node_quota WHERE active ORDER BY name",
    );
    Ok(on_conn!(tx, |conn| query.fetch_all(conn).await)?
        .into_iter()
        .map(quota_of)
        .collect())
}

/// The active node quotas of `meter` (and, for `records`, of `collection`), by name.
async fn active_of(tx: &mut Tx<'_, '_>, meter: &str, collection: Option<&str>) -> Result<Vec<NodeQuota>, WriteError> {
    let query = sqlx::query_as::<_, QuotaRow>(
        "SELECT id, name, label, meter, collection, where_filter, node_types, entitlement, default_limit, message \
         FROM node_quota WHERE active AND meter = $1 AND ($2::text IS NULL OR collection = $2) ORDER BY name",
    )
    .bind(meter)
    .bind(collection);
    Ok(on_conn!(tx, |conn| query.fetch_all(conn).await)?
        .into_iter()
        .map(quota_of)
        .collect())
}

/// A node that may be capped: an ancestor-or-self, never the root.
#[derive(Clone, Debug)]
struct Capped {
    id: Uuid,
    depth: i32,
    node_type: String,
    overrides: Option<Value>,
    bought: Option<Value>,
}

/// The non-root ancestors-or-self of `node`, with what R3 reads (R16: root tables, the same
/// from every binding).
async fn ancestors(tx: &mut Tx<'_, '_>, tenant: Uuid, node: Uuid) -> Result<Vec<Capped>, WriteError> {
    let query = sqlx::query_as::<_, (Uuid, i32, String, Option<Value>, Option<Value>)>(
        "SELECT n.id, (SELECT max(r.depth)::int4 FROM org_node_closure r WHERE r.tenant_id = n.tenant_id \
         AND r.descendant_id = n.id), n.node_type, n.entitlement_overrides, e.\"values\" \
         FROM org_node_closure c JOIN org_node n ON n.tenant_id = c.tenant_id AND n.id = c.ancestor_id \
         LEFT JOIN node_entitlement e ON e.tenant_id = n.tenant_id AND e.node_id = n.id \
         WHERE c.tenant_id = $1 AND c.descendant_id = $2 AND n.id <> n.tenant_id",
    )
    .bind(tenant)
    .bind(node);
    Ok(on_conn!(tx, |conn| query.fetch_all(conn).await)?
        .into_iter()
        .map(|(id, depth, node_type, overrides, bought)| Capped {
            id,
            depth,
            node_type,
            overrides,
            bought,
        })
        .collect())
}

/// Whether `ancestor` is `node` or above it.
async fn is_under(tx: &mut Tx<'_, '_>, tenant: Uuid, ancestor: Uuid, node: Uuid) -> Result<bool, WriteError> {
    let query = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM org_node_closure WHERE tenant_id = $1 AND ancestor_id = $2 AND descendant_id = $3)",
    )
    .bind(tenant)
    .bind(ancestor)
    .bind(node);
    Ok(on_conn!(tx, |conn| query.fetch_one(conn).await)?)
}

/// R11: X's subtree usage of one counter: the sum of `org_node_usage` over the closure below X,
/// or, for `nodes`, the nodes strictly below X. Never asked of the root (its counters are live).
pub async fn subtree(tx: &mut Tx<'_, '_>, tenant: Uuid, node: Uuid, counter: &str) -> Result<i64, WriteError> {
    if counter == NODES {
        let query = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM org_node_closure WHERE tenant_id = $1 AND ancestor_id = $2 AND depth > 0",
        )
        .bind(tenant)
        .bind(node);
        return Ok(on_conn!(tx, |conn| query.fetch_one(conn).await)?);
    }
    let query = sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE(sum(u.used), 0)::bigint FROM org_node_closure c JOIN org_node_usage u \
         ON u.tenant_id = c.tenant_id AND u.org_node_id = c.descendant_id AND u.meter = $3 \
         WHERE c.tenant_id = $1 AND c.ancestor_id = $2",
    )
    .bind(tenant)
    .bind(node)
    .bind(counter);
    Ok(on_conn!(tx, |conn| query.fetch_one(conn).await)?)
}

/// R2: the seat meter a user's row counts in, or `None`.
pub fn seat_meter(user_type: Option<&str>, status: Option<&str>) -> Option<&'static str> {
    let counted = matches!(status, Some("ACTIVE" | "LOCKED" | "PENDING_ACTIVATION"));
    match user_type {
        Some("INTERNAL") if counted => Some(SEATS),
        Some("PORTAL") if counted => Some(PORTAL_SEATS),
        _ => None,
    }
}

/// What a write adds under a node: `k` of `meter` at `node` (and so under every ancestor of it),
/// except under the ancestors-or-self of `already`, where the stored row already counted.
#[derive(Clone, Debug, PartialEq)]
pub struct Add {
    /// `seats`, `portal-seats`, `nodes` or `records`.
    pub meter: String,
    /// The `records` quota, for a row of its collection.
    pub quota: Option<Uuid>,
    /// The node the write counts at.
    pub node: Uuid,
    /// How much it adds.
    pub k: i64,
    /// Where the stored row counted before the write, if it did.
    pub already: Option<Uuid>,
}

fn uuid_of(record: &Record, field: &str) -> Option<Uuid> {
    record
        .get(field)
        .and_then(Value::as_str)
        .and_then(|t| Uuid::parse_str(t).ok())
}

fn text_of<'r>(record: &'r Record, field: &str) -> Option<&'r str> {
    record.get(field).and_then(Value::as_str)
}

/// Stage 8c (R4, R5, R7): `before` on an update, `after` the row to store.
pub(crate) async fn check(
    tx: &mut Tx<'_, '_>,
    actor: &Actor,
    collection: &Collection,
    before: Option<&Record>,
    after: &Record,
) -> Result<(), WriteError> {
    let Tx::Tenant(tenant_tx) = tx else {
        return Ok(());
    };
    let tenant = tenant_tx.tenant().as_uuid();
    let adds = match collection.name() {
        ORG_ASSIGNMENTS => assignment_adds(tx, tenant, before, after).await?,
        USERS => user_adds(tx, tenant, before, after).await?,
        ORG_NODES => match (before, uuid_of(after, "parent")) {
            (None, Some(parent)) => vec![Add {
                meter: NODES.into(),
                quota: None,
                node: parent,
                k: 1,
                already: None,
            }],
            (Some(before), Some(parent)) => {
                retype(tx, actor, collection, tenant, before, after).await?;
                match uuid_of(before, "parent") {
                    Some(old) if old != parent => move_adds(tx, tenant, before, old, parent).await?,
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        },
        _ if collection.id.is_some() => record_adds(tx, collection, before, after).await?,
        _ => Vec::new(),
    };
    if adds.is_empty() {
        return Ok(());
    }
    enforce(tx, actor, collection, tenant, &adds).await
}

/// R4, R5: an `org-assignments` create, or one that turns `ACTIVE` or moves, adds a seat at its
/// node when its user counts, except under where it counted before. A create or a move locks the
/// node `FOR KEY SHARE` first (03 R25), so a node move waits for it (R6).
async fn assignment_adds(
    tx: &mut Tx<'_, '_>,
    tenant: Uuid,
    before: Option<&Record>,
    after: &Record,
) -> Result<Vec<Add>, WriteError> {
    let (Some(node), Some(user)) = (uuid_of(after, "orgNode"), uuid_of(after, "user")) else {
        return Ok(Vec::new());
    };
    let before_node = before.and_then(|b| uuid_of(b, "orgNode"));
    if before_node != Some(node) {
        let lock = sqlx::query("SELECT 1 FROM org_node WHERE tenant_id = $1 AND id = $2 FOR KEY SHARE")
            .bind(tenant)
            .bind(node);
        on_conn!(tx, |conn| lock.execute(conn).await)?;
    }
    let active = |r: &Record| text_of(r, "status").unwrap_or("ACTIVE") == "ACTIVE";
    let already = before.filter(|b| active(b)).and(before_node).filter(|n| *n != tenant);
    if !active(after) || node == tenant || already == Some(node) {
        return Ok(Vec::new());
    }
    let query = sqlx::query_as::<_, (String, String)>(
        "SELECT user_type, status FROM platform_user WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant)
    .bind(user);
    let Some((user_type, status)) = on_conn!(tx, |conn| query.fetch_optional(conn).await)? else {
        return Ok(Vec::new());
    };
    Ok(seat_meter(Some(&user_type), Some(&status))
        .map(|meter| Add {
            meter: meter.into(),
            quota: None,
            node,
            k: 1,
            already,
        })
        .into_iter()
        .collect())
}

/// R4, R5: a `users` update whose seat starts counting (or moves to the other meter) adds a seat
/// at each of the user's `ACTIVE` assignments below the root.
async fn user_adds(
    tx: &mut Tx<'_, '_>,
    tenant: Uuid,
    before: Option<&Record>,
    after: &Record,
) -> Result<Vec<Add>, WriteError> {
    let Some(before) = before else {
        return Ok(Vec::new());
    };
    let old = seat_meter(text_of(before, "userType"), text_of(before, "status"));
    let Some(new) = seat_meter(text_of(after, "userType"), text_of(after, "status")) else {
        return Ok(Vec::new());
    };
    if old == Some(new) {
        return Ok(Vec::new());
    }
    let Some(user) = uuid_of(after, "id") else {
        return Ok(Vec::new());
    };
    let query = sqlx::query_scalar::<_, Uuid>(
        "SELECT org_node_id FROM org_assignment WHERE tenant_id = $1 AND user_id = $2 \
         AND status = 'ACTIVE' AND org_node_id <> tenant_id ORDER BY org_node_id",
    )
    .bind(tenant)
    .bind(user);
    let nodes = on_conn!(tx, |conn| query.fetch_all(conn).await)?;
    Ok(nodes
        .into_iter()
        .map(|node| Add {
            meter: new.into(),
            quota: None,
            node,
            k: 1,
            already: None,
        })
        .collect())
}

/// R4, R5: a row of a collection an active `records` quota names: a new row that matches, or an
/// updated one that starts matching or moves to a node not under where it counted.
async fn record_adds(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    before: Option<&Record>,
    after: &Record,
) -> Result<Vec<Add>, WriteError> {
    let quotas = active_of(tx, RECORDS, Some(collection.name())).await?;
    let field = core_model::tree::ORG_NODE_FIELD;
    let mut adds = Vec::new();
    for quota in quotas {
        if !quota.matches(after) {
            continue;
        }
        let Some(node) = uuid_of(after, field) else {
            continue;
        };
        let already = before.filter(|b| quota.matches(b)).and_then(|b| uuid_of(b, field));
        if already == Some(node) {
            continue;
        }
        adds.push(Add {
            meter: RECORDS.into(),
            quota: Some(quota.id),
            node,
            k: 1,
            already,
        });
    }
    Ok(adds)
}

/// R6: a move of `before`'s subtree from under `old` to under `parent` adds the subtree's usage
/// of each meter under every capped ancestor of `parent` that is not one of `old`. The moved
/// nodes are locked `FOR UPDATE` first (the tree lock is held), so every writer holding 03 R25's
/// `FOR KEY SHARE` on one of them has finished, and later ones read the new closure.
async fn move_adds(
    tx: &mut Tx<'_, '_>,
    tenant: Uuid,
    before: &Record,
    old: Uuid,
    parent: Uuid,
) -> Result<Vec<Add>, WriteError> {
    let Some(id) = uuid_of(before, "id") else {
        return Ok(Vec::new());
    };
    let lock = sqlx::query(
        "SELECT n.id FROM org_node n JOIN org_node_closure c ON c.tenant_id = n.tenant_id AND c.descendant_id = n.id \
         WHERE c.tenant_id = $1 AND c.ancestor_id = $2 ORDER BY n.id FOR UPDATE OF n",
    )
    .bind(tenant)
    .bind(id);
    on_conn!(tx, |conn| lock.execute(conn).await)?;
    let mut adds = Vec::new();
    let mut push = |meter: &str, quota: Option<Uuid>, k: i64| {
        if k > 0 {
            adds.push(Add {
                meter: meter.into(),
                quota,
                node: parent,
                k,
                already: Some(old),
            });
        }
    };
    // `nodes`: the moved node and its descendants.
    let nodes = subtree(tx, tenant, id, NODES).await? + 1;
    push(NODES, None, nodes);
    for meter in [SEATS, PORTAL_SEATS] {
        let used = subtree(tx, tenant, id, meter).await?;
        push(meter, None, used);
    }
    for quota in active_of(tx, RECORDS, None).await? {
        let used = subtree(tx, tenant, id, &quota.counter()).await?;
        push(RECORDS, Some(quota.id), used);
    }
    Ok(adds)
}

/// `403`: a retype below the root that would leave a node quota's cap (R32).
pub const NODE_QUOTA_RETYPE: &str = "NODE_QUOTA_RETYPE";

/// R32: a retype out of a capped type is a root writer's; a retype into one is checked as a move:
/// refused when the node's subtree usage is already over its new cap.
async fn retype(
    tx: &mut Tx<'_, '_>,
    actor: &Actor,
    collection: &Collection,
    tenant: Uuid,
    before: &Record,
    after: &Record,
) -> Result<(), WriteError> {
    let (Some(old), Some(new), Some(id)) = (
        text_of(before, "nodeType"),
        text_of(after, "nodeType"),
        uuid_of(before, "id"),
    ) else {
        return Ok(());
    };
    if old == new {
        return Ok(());
    }
    let quotas = active(tx).await?;
    let lists = |q: &NodeQuota, t: &str| q.node_types.iter().any(|n| n == t);
    let below_root = matches!(tx, Tx::Tenant(t) if !t.is_root()) && !matches!(actor, Actor::Platform(_));
    if below_root && quotas.iter().any(|q| lists(q, old) && !lists(q, new)) {
        return Err(WriteError::Refused {
            code: NODE_QUOTA_RETYPE,
            detail: format!(
                "A node of type '{old}' is capped by a node quota; only a root writer retypes it out of the cap"
            ),
        });
    }
    let entering: Vec<NodeQuota> = quotas.into_iter().filter(|q| lists(q, new) && !lists(q, old)).collect();
    if entering.is_empty() {
        return Ok(());
    }
    let query = sqlx::query_as::<_, (Option<Value>, Option<Value>)>(
        "SELECT n.entitlement_overrides, e.\"values\" FROM org_node n \
         LEFT JOIN node_entitlement e ON e.tenant_id = n.tenant_id AND e.node_id = n.id \
         WHERE n.tenant_id = $1 AND n.id = $2",
    )
    .bind(tenant)
    .bind(id);
    let (overrides, bought) = on_conn!(tx, |conn| query.fetch_optional(conn).await)?.unwrap_or((None, None));
    // The write's own overrides, if it sets them with the retype.
    let overrides = after.get("entitlementOverrides").cloned().or(overrides);
    for quota in entering {
        let (Some(limit), _) = cap(overrides.as_ref(), bought.as_ref(), &quota.entitlement, quota.default) else {
            continue;
        };
        store::advisory_lock(tx, &lock_key(tenant, &quota.name, id)).await?;
        let used = subtree(tx, tenant, id, &quota.counter()).await?;
        if used > limit {
            let in_reach = in_reach(tx, actor, tenant, id).await?;
            return Err(exceeded(&quota, &wire_node(collection, id), limit, used, in_reach));
        }
    }
    Ok(())
}

/// R13: what a node's cap for `key` is without its own override: its `node-entitlements` value,
/// else the default of the first active node quota (by name) that reads `key`. `None` is no limit
/// (or no quota reads the key).
pub async fn cap_without_override(tx: &mut Tx<'_, '_>, node: Uuid, key: &str) -> Result<Option<i64>, WriteError> {
    let bought =
        sqlx::query_scalar::<_, Value>("SELECT \"values\" FROM node_entitlement WHERE node_id = $1").bind(node);
    let bought = on_conn!(tx, |conn| bought.fetch_optional(conn).await)?;
    if let Some(cap) = step(bought.as_ref().and_then(|b| b.get(key))) {
        return Ok(cap);
    }
    let default = sqlx::query_scalar::<_, Option<Value>>(
        "SELECT default_limit FROM node_quota WHERE active AND entitlement = $1 ORDER BY name LIMIT 1",
    )
    .bind(key);
    let default = on_conn!(tx, |conn| default.fetch_optional(conn).await)?.flatten();
    Ok(default_of(default.as_ref()))
}

/// R13: a node admin's change of one override key, `old` to `new` (`None`: absent), against the
/// cap the node has without it. `false` when it would raise the node above that cap.
pub fn override_allowed(old: Option<&Value>, new: Option<&Value>, cap: Option<i64>) -> bool {
    let value = |v: &Value| match v {
        Value::Bool(false) => Some(0),
        Value::Number(n) => n.as_i64().filter(|n| *n >= 0),
        _ => None,
    };
    match new {
        Some(new) => match (value(new), cap) {
            (None, _) => false,
            (Some(_), None) => true,
            (Some(n), Some(cap)) => n <= cap,
        },
        // Removing the key raises the node to the cap: allowed only from at or above it.
        None => match (old.and_then(value), cap) {
            (_, None) => old.is_none(),
            (Some(o), Some(cap)) => o >= cap,
            (None, Some(_)) => old.is_none_or(|o| step(Some(o)).is_some_and(|c| c.is_none())),
        },
    }
}

/// One pair (quota, capped node) a write adds to, with its cap.
struct Pair {
    quota: NodeQuota,
    node: Capped,
    limit: i64,
    k: i64,
}

/// R5 steps 1–2 for every pair the adds reach.
pub(crate) async fn enforce(
    tx: &mut Tx<'_, '_>,
    actor: &Actor,
    collection: &Collection,
    tenant: Uuid,
    adds: &[Add],
) -> Result<(), WriteError> {
    let mut quotas: BTreeMap<String, Vec<NodeQuota>> = BTreeMap::new();
    let mut pairs: BTreeMap<(Uuid, Uuid), Pair> = BTreeMap::new();
    for add in adds {
        if !quotas.contains_key(&add.meter) {
            let loaded = active_of(tx, &add.meter, None).await?;
            quotas.insert(add.meter.clone(), loaded);
        }
        let applicable: Vec<NodeQuota> = quotas[&add.meter]
            .iter()
            .filter(|q| add.quota.is_none_or(|id| id == q.id))
            .cloned()
            .collect();
        if applicable.is_empty() {
            continue;
        }
        let skip: Vec<Uuid> = match add.already {
            Some(already) => ancestors(tx, tenant, already)
                .await?
                .into_iter()
                .map(|c| c.id)
                .collect(),
            None => Vec::new(),
        };
        for node in ancestors(tx, tenant, add.node).await? {
            if skip.contains(&node.id) {
                continue;
            }
            for quota in &applicable {
                if !quota.node_types.contains(&node.node_type) {
                    continue;
                }
                let (limit, _) = cap(
                    node.overrides.as_ref(),
                    node.bought.as_ref(),
                    &quota.entitlement,
                    quota.default,
                );
                let Some(limit) = limit else {
                    continue;
                };
                pairs
                    .entry((quota.id, node.id))
                    .and_modify(|p| p.k += add.k)
                    .or_insert(Pair {
                        quota: quota.clone(),
                        node: node.clone(),
                        limit,
                        k: add.k,
                    });
            }
        }
    }
    let mut ordered: Vec<Pair> = pairs.into_values().collect();
    ordered.sort_by(|a, b| (a.node.depth, &a.quota.name, a.node.id).cmp(&(b.node.depth, &b.quota.name, b.node.id)));
    for pair in &ordered {
        store::advisory_lock(tx, &lock_key(tenant, &pair.quota.name, pair.node.id)).await?;
    }
    for pair in ordered {
        let used = subtree(tx, tenant, pair.node.id, &pair.quota.counter()).await?;
        if used + pair.k > pair.limit {
            let in_reach = in_reach(tx, actor, tenant, pair.node.id).await?;
            return Err(exceeded(
                &pair.quota,
                &wire_node(collection, pair.node.id),
                pair.limit,
                used,
                in_reach,
            ));
        }
    }
    Ok(())
}

/// The advisory-lock key of one node quota at one node (R5).
pub fn lock_key(tenant: Uuid, quota: &str, node: Uuid) -> String {
    format!("kn.node-quota:{tenant}:{quota}:{node}")
}

/// R7: whether the refusal may name the node: a system writer, a root binding, or a capped node
/// at or below the bound node.
async fn in_reach(tx: &mut Tx<'_, '_>, actor: &Actor, tenant: Uuid, node: Uuid) -> Result<bool, WriteError> {
    if matches!(actor, Actor::Platform(_)) {
        return Ok(true);
    }
    let bound = match tx {
        Tx::Tenant(t) if !t.is_root() => t.node(),
        _ => return Ok(true),
    };
    is_under(tx, tenant, bound, node).await
}

/// The wire id of an org node (spec p10/09 R14).
fn wire_node(collection: &Collection, node: Uuid) -> String {
    collection.prefixes.wire("org-nodes", &node.to_string())
}

/// R7: `409 QUOTA_EXCEEDED`, `meta.kind` `node`, `node` the capped node's wire id. Above the caller's node it names no node, limit
/// or usage: they count other customers' rows.
pub fn exceeded(quota: &NodeQuota, node: &str, limit: i64, used: i64, in_reach: bool) -> WriteError {
    let mut meta = Map::new();
    meta.insert("kind".into(), json!("node"));
    meta.insert("quota".into(), json!(quota.name));
    meta.insert("entitlement".into(), json!(quota.entitlement));
    let detail = if in_reach {
        meta.insert("orgNode".into(), json!(node));
        meta.insert("limit".into(), json!(limit));
        meta.insert("used".into(), json!(used));
        quota
            .message
            .clone()
            .unwrap_or_else(|| format!("Quota '{}' allows {limit}; {used} in use", quota.label))
    } else {
        meta.insert("scope".into(), json!("ancestor"));
        quota
            .message
            .clone()
            .unwrap_or_else(|| format!("Quota '{}' is used up above your node", quota.label))
    };
    WriteError::Conflict {
        code: QUOTA_EXCEEDED,
        detail,
        meta,
    }
}

#[cfg(test)]
mod tests;
