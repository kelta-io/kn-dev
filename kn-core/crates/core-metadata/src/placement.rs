//! Where a record of a user collection sits in the org tree (kn-dev spec p9/03 R24–R29, R31).
//!
//! The write pipeline runs these steps for every collection that serves `orgNode` (every user
//! collection): [`writable`] before the record's lock (R27), [`place`] after authorization and
//! before validation (R24–R26, R29), and [`references`] after validation (R28). Each reads in the
//! write's own transaction, under its binding: a target the binding cannot read is missing.
//! Row-level security refuses the same writes if a step were skipped (R9, R10).

use core_catalogs::Relationship;
use core_model::tree::{ORG_NODE_COLUMN, ORG_NODE_FIELD};
use core_model::{Collection, SystemCollectionRegistry, Tree, TreeScope};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::error::{FieldError, WriteError};
use crate::store::{Record, Tx};

/// Runs `$body` with `$conn` bound to the transaction's executor.
macro_rules! on_conn {
    ($tx:expr, |$conn:ident| $body:expr) => {
        match $tx {
            Tx::Tenant(tx) => {
                let $conn = tx.conn();
                $body
            }
            Tx::PlatformFor(tx, _) | Tx::Platform(tx) => {
                let $conn = tx.conn();
                $body
            }
        }
    };
}

/// `403 ORG_NODE_READ_ONLY` (R27).
pub const ORG_NODE_READ_ONLY: &str = "ORG_NODE_READ_ONLY";

/// `400 orgNodeNotInReach` (R24, R26).
pub const NOT_IN_REACH: &str = "orgNodeNotInReach";

/// `400 referenceNotInReach` (R28).
pub const REFERENCE_NOT_IN_REACH: &str = "referenceNotInReach";

/// `400 orgNodeFollowsMaster` (R29).
pub const FOLLOWS_MASTER: &str = "orgNodeFollowsMaster";

/// The bound tenant and node of a write's transaction: a platform transaction writing a tenant's
/// rows (`migrate`, a package install) is the root's; one writing platform tables has none.
#[derive(Clone, Copy, Debug)]
struct Bound {
    tenant: Uuid,
    node: Uuid,
    /// The bound assignment, whose live `write` extra nodes widen the write reach (kn-dev spec
    /// p10/10 R13).
    assignment: Option<Uuid>,
}

impl Bound {
    fn of(tx: &Tx<'_, '_>) -> Option<Self> {
        match tx {
            Tx::Tenant(tx) => Some(Self {
                tenant: tx.tenant().as_uuid(),
                node: tx.node(),
                assignment: tx.assignment(),
            }),
            Tx::PlatformFor(_, tenant) => Some(Self {
                tenant: tenant.as_uuid(),
                node: tenant.as_uuid(),
                assignment: None,
            }),
            Tx::Platform(_) => None,
        }
    }

    fn is_root(self) -> bool {
        self.node == self.tenant
    }
}

/// Whether `collection` places its records (it serves `orgNode`: a user collection).
pub fn places(collection: &Collection) -> bool {
    collection.tree.scope != TreeScope::Root && collection.own_field(ORG_NODE_FIELD).is_some()
}

fn read_only() -> WriteError {
    WriteError::Refused {
        code: ORG_NODE_READ_ONLY,
        detail: "This record is read-only at the org node your sign-in is bound to".to_owned(),
    }
}

fn not_in_reach() -> WriteError {
    WriteError::Validation(vec![FieldError::new(
        ORG_NODE_FIELD,
        NOT_IN_REACH,
        "The org node is not within the reach of your sign-in",
    )])
}

fn follows_master(master: &str) -> WriteError {
    WriteError::Validation(vec![FieldError::new(
        ORG_NODE_FIELD,
        FOLLOWS_MASTER,
        format!("The record sits at the org node of its master '{master}'"),
    )])
}

fn node_of(value: Option<&Value>) -> Option<Uuid> {
    value.and_then(Value::as_str).and_then(|s| Uuid::parse_str(s).ok())
}

/// R27, before the record's lock: a non-root binding's `PATCH` or `DELETE` of a `tenant`
/// collection's record, or of an ancestor's record it reads only through `down-and-up`, is
/// `403 ORG_NODE_READ_ONLY`. A record it cannot read at all stays a missing one (`404`).
pub async fn writable(tx: &mut Tx<'_, '_>, collection: &Collection, id: Uuid) -> Result<(), WriteError> {
    if !places(collection) {
        return Ok(());
    }
    let Some(bound) = Bound::of(tx) else {
        return Ok(());
    };
    if bound.is_root() {
        return Ok(());
    }
    match collection.tree.scope {
        TreeScope::Tenant => Err(read_only()),
        TreeScope::Node if collection.tree.up() => {
            let Tx::Tenant(tenant_tx) = tx else {
                return Ok(());
            };
            let table = table_of(tenant_tx, collection)?;
            // Read through the binding's `SELECT` policy (down and up).
            let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                "SELECT t.{ORG_NODE_COLUMN} FROM {table} AS t WHERE t.tenant_id = "
            ));
            qb.push_bind(bound.tenant).push(" AND t.id = ").push_bind(id);
            let node: Option<Uuid> = qb.build_query_scalar().fetch_optional(tenant_tx.conn()).await?;
            match node {
                Some(node) if !below(tx, bound, node, false).await? => Err(read_only()),
                _ => Ok(()),
            }
        }
        // Kn-dev spec p10/10 R13: a record the binding reads only through a `read` extra node is
        // read-only: the node is not in its write reach.
        TreeScope::Node if bound.assignment.is_some() => {
            let Tx::Tenant(tenant_tx) = tx else {
                return Ok(());
            };
            let table = table_of(tenant_tx, collection)?;
            let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                "SELECT t.{ORG_NODE_COLUMN} FROM {table} AS t WHERE t.tenant_id = "
            ));
            qb.push_bind(bound.tenant).push(" AND t.id = ").push_bind(id);
            let node: Option<Uuid> = qb.build_query_scalar().fetch_optional(tenant_tx.conn()).await?;
            match node {
                Some(node) if !below(tx, bound, node, false).await? => Err(read_only()),
                _ => Ok(()),
            }
        }
        _ => Ok(()),
    }
}

/// Whether `node` is in `bound`'s subtree (`down`), or, with `lock`, also locks the node row
/// `FOR KEY SHARE` (R25): a node delete running at the same time either sees the record or waits.
async fn below(tx: &mut Tx<'_, '_>, bound: Bound, node: Uuid, lock: bool) -> Result<bool, WriteError> {
    let sql = if lock {
        "SELECT n.id FROM public.org_node n \
         WHERE n.tenant_id = $1 AND n.id = $3 AND EXISTS (SELECT 1 FROM public.org_node_closure c \
         WHERE c.tenant_id = $1 AND c.ancestor_id = $2 AND c.descendant_id = n.id) FOR KEY SHARE OF n"
    } else {
        "SELECT c.descendant_id FROM public.org_node_closure c \
         WHERE c.tenant_id = $1 AND c.ancestor_id = $2 AND c.descendant_id = $3"
    };
    let found: Option<Uuid> = on_conn!(tx, |conn| sqlx::query_scalar(sql)
        .bind(bound.tenant)
        .bind(bound.node)
        .bind(node)
        .fetch_optional(conn)
        .await)?;
    if found.is_some() {
        return Ok(true);
    }
    // Kn-dev spec p10/10 R13: the subtrees of the live `write` extra nodes of the bound
    // assignment reach for writes as the bound node's does; `read` extras never do.
    if bound.assignment.is_none() {
        return Ok(false);
    }
    match tx {
        Tx::Tenant(tenant_tx) => Ok(tenant_tx.writes_node_by_extra(node, lock).await?),
        _ => Ok(false),
    }
}

/// Whether `ancestor` is an ancestor of `descendant`, or the same node.
async fn above(tx: &mut Tx<'_, '_>, tenant: Uuid, ancestor: Uuid, descendant: Uuid) -> Result<bool, WriteError> {
    let found: Option<Uuid> = on_conn!(tx, |conn| sqlx::query_scalar(
        "SELECT c.descendant_id FROM public.org_node_closure c \
         WHERE c.tenant_id = $1 AND c.ancestor_id = $2 AND c.descendant_id = $3"
    )
    .bind(tenant)
    .bind(ancestor)
    .bind(descendant)
    .fetch_optional(conn)
    .await)?;
    Ok(found.is_some())
}

/// A `MASTER_DETAIL` field of `collection` with its master's id in the write (R29).
fn master_of<'a>(collection: &'a Collection, after: &Record) -> Option<(&'a core_model::Field, Uuid)> {
    collection
        .fields
        .iter()
        .filter(|f| f.entry.relationship == Some(Relationship::MasterDetail))
        .find_map(|f| node_of(after.get(f.name())).map(|id| (f, id)))
}

/// The node of record `id` of the user collection `target`, read through the binding, with its
/// tree settings; `None` when the binding does not read it (or `target` is no user collection).
async fn target_node(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    target: &str,
    id: Uuid,
) -> Result<Option<(Tree, Uuid)>, WriteError> {
    if registry.get(target).is_some() {
        return Ok(None);
    }
    let Tx::Tenant(tenant_tx) = tx else {
        return Ok(None);
    };
    let tenant = tenant_tx.tenant().as_uuid();
    let settings: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT c.tree_scope, c.tree_reads FROM collection c \
         WHERE c.tenant_id = $1 AND c.name = $2 AND c.system_collection IS NOT TRUE AND coalesce(c.active, true)",
    )
    .bind(tenant)
    .bind(target)
    .fetch_optional(tenant_tx.conn())
    .await?;
    let Some((scope, reads)) = settings else {
        return Ok(None);
    };
    let tree = Tree::stored(Some(&scope), reads.as_deref());
    let table = tenant_tx.user_table(target)?.quoted();
    let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
        "SELECT t.{ORG_NODE_COLUMN} FROM {table} AS t WHERE t.tenant_id = "
    ));
    qb.push_bind(tenant).push(" AND t.id = ").push_bind(id);
    let node: Option<Uuid> = qb.build_query_scalar().fetch_optional(tenant_tx.conn()).await?;
    Ok(node.map(|node| (tree, node)))
}

/// The quoted table of `collection`: a user collection's in the tenant's data schema, a system
/// collection's in `public` (a placement read of a system collection, such as a bulk job, is the
/// same query).
fn table_of(tx: &kn_db::TenantTx<'_>, collection: &Collection) -> Result<String, WriteError> {
    if collection.origin == core_model::Origin::User {
        return Ok(tx.user_table(collection.table())?.quoted());
    }
    let table = collection.table();
    if table.is_empty()
        || !table
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err(WriteError::Internal(format!("not a system table name: {table}")));
    }
    Ok(format!("public.\"{table}\""))
}

/// The pointer of a record's placement.
const PLACEMENT_POINTER: &str = "/data/relationships/orgNode";

/// The offboarding that freezes `node` of `tenant` (kn-dev spec p9/12 R24: it or an ancestor has
/// an `offboarding_id`), with its status; one closure probe.
///
/// # Errors
/// A database error.
pub async fn frozen(tx: &mut Tx<'_, '_>, tenant: Uuid, node: Uuid) -> Result<Option<(Uuid, String)>, WriteError> {
    let found: Option<(Uuid, String)> = on_conn!(tx, |conn| sqlx::query_as(
        "SELECT o.id, o.status FROM public.org_node_closure c \
         JOIN public.org_node a ON a.tenant_id = c.tenant_id AND a.id = c.ancestor_id \
         JOIN public.org_node_offboarding o ON o.tenant_id = a.tenant_id AND o.id = a.offboarding_id \
         WHERE c.tenant_id = $1 AND c.descendant_id = $2 AND a.offboarding_id IS NOT NULL LIMIT 1"
    )
    .bind(tenant)
    .bind(node)
    .fetch_optional(conn)
    .await)?;
    Ok(found)
}

/// `409 ORG_NODE_OFFBOARDING` at `pointer` when `node` is frozen (kn-dev spec p9/12 R25, R26). A
/// delete passes while the freezing offboarding is `PURGING` (R43), as the trigger lets it.
///
/// # Errors
/// The refusal, or a database error.
pub async fn refuse_frozen(
    tx: &mut Tx<'_, '_>,
    tenant: Uuid,
    node: Uuid,
    pointer: Option<&str>,
    delete: bool,
) -> Result<(), WriteError> {
    match frozen(tx, tenant, node).await? {
        Some((_, status)) if delete && status == "PURGING" => Ok(()),
        Some((offboarding, _)) => Err(WriteError::frozen(&offboarding.to_string(), pointer)),
        None => Ok(()),
    }
}

/// Kn-dev spec p9/12 R25: an update or delete of a record at a frozen node is refused before its
/// statement (the trigger `kn_org_node_frozen` is the guarantee).
///
/// # Errors
/// `409 ORG_NODE_OFFBOARDING`, or a database error.
pub async fn stored_frozen(
    tx: &mut Tx<'_, '_>,
    collection: &Collection,
    stored: &Record,
    delete: bool,
) -> Result<(), WriteError> {
    if !places(collection) {
        return Ok(());
    }
    let Some(bound) = Bound::of(tx) else {
        return Ok(());
    };
    match node_of(stored.get(ORG_NODE_FIELD)) {
        Some(node) => refuse_frozen(tx, bound.tenant, node, None, delete).await,
        None => Ok(()),
    }
}

/// R24–R26 and R29, after authorization and before validation: a create's `orgNode` is stamped
/// with the bound node or checked against the reach and locked; a move (an update that changes
/// `orgNode`) is checked the same way. A `tenant` collection's records sit at the root and only a
/// root binding writes them. A `MASTER_DETAIL` child sits at its master's node.
///
/// Kn-dev spec p9/12 R25: then a create, or a move, to a frozen node is `409 ORG_NODE_OFFBOARDING`
/// at `/data/relationships/orgNode`, and any update of a record at a frozen node (a move out
/// included) is the same `409`.
pub async fn place(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    collection: &Collection,
    stored: Option<&Record>,
    body: &mut Record,
) -> Result<(), WriteError> {
    place_in_reach(tx, registry, collection, stored, body).await?;
    if !places(collection) {
        return Ok(());
    }
    let Some(bound) = Bound::of(tx) else {
        return Ok(());
    };
    if (stored.is_none() || moved(stored, body))
        && let Some(node) = node_of(body.get(ORG_NODE_FIELD))
    {
        refuse_frozen(tx, bound.tenant, node, Some(PLACEMENT_POINTER), false).await?;
    }
    if let Some(stored) = stored {
        stored_frozen(tx, collection, stored, false).await?;
    }
    Ok(())
}

async fn place_in_reach(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    collection: &Collection,
    stored: Option<&Record>,
    body: &mut Record,
) -> Result<(), WriteError> {
    if !places(collection) {
        return Ok(());
    }
    let Some(bound) = Bound::of(tx) else {
        return Ok(());
    };
    let root = Value::String(bound.tenant.hyphenated().to_string());
    match collection.tree.scope {
        TreeScope::Root | TreeScope::RootWrite => Ok(()),
        TreeScope::Tenant => {
            if !bound.is_root() {
                return Err(read_only());
            }
            match body.get(ORG_NODE_FIELD) {
                None if stored.is_none() => {
                    body.insert(ORG_NODE_FIELD.to_owned(), root);
                    Ok(())
                }
                None => Ok(()),
                Some(value) if *value == root => Ok(()),
                Some(_) => Err(not_in_reach()),
            }
        }
        TreeScope::Node => {
            let mut after: Record = stored.cloned().unwrap_or_default();
            after.extend(body.iter().map(|(k, v)| (k.clone(), v.clone())));
            // R29: a child sits at its master's node. A master the binding cannot read is the
            // reference check's `400 reference`, later.
            if let Some((field, master)) = master_of(collection, &after)
                && let Some(target) = field.target()
                && let Some((_, node)) = target_node(tx, registry, target, master).await?
            {
                let master_node = Value::String(node.hyphenated().to_string());
                let named = body.get(ORG_NODE_FIELD);
                if named.is_some_and(|value| *value != master_node) {
                    return Err(follows_master(field.name()));
                }
                let current = stored.and_then(|s| s.get(ORG_NODE_FIELD));
                if current == Some(&master_node) {
                    body.remove(ORG_NODE_FIELD);
                    return Ok(());
                }
                if !below(tx, bound, node, true).await? {
                    return Err(not_in_reach());
                }
                body.insert(ORG_NODE_FIELD.to_owned(), master_node);
                return Ok(());
            }
            match body.get(ORG_NODE_FIELD) {
                None if stored.is_none() => {
                    body.insert(
                        ORG_NODE_FIELD.to_owned(),
                        Value::String(bound.node.hyphenated().to_string()),
                    );
                    // The bound node is live: the request's binding was checked (p9/02 R26).
                    Ok(())
                }
                None => Ok(()),
                Some(value) => {
                    if stored.and_then(|s| s.get(ORG_NODE_FIELD)) == Some(value) {
                        return Ok(());
                    }
                    let Some(node) = node_of(Some(value)) else {
                        return Err(not_in_reach());
                    };
                    if below(tx, bound, node, true).await? {
                        Ok(())
                    } else {
                        Err(not_in_reach())
                    }
                }
            }
        }
    }
}

/// Whether `after`'s node changed from `stored`'s: a move (R26).
pub fn moved(stored: Option<&Record>, body: &Record) -> bool {
    match (stored, body.get(ORG_NODE_FIELD)) {
        (Some(stored), Some(node)) => stored.get(ORG_NODE_FIELD) != Some(node),
        _ => false,
    }
}

/// R28, after validation: each reference to a record of a `node` collection must name a record
/// every node that reads the referencing record reads. With the record at `X` and the target at
/// `Y`:
///
/// - a `node`/`down` record: a `down` target in `X`'s subtree; a `down-and-up` target in `X`'s
///   subtree or among its ancestors;
/// - a `node`/`down-and-up` record: a `down-and-up` target at `X` or an ancestor; never a `down`
///   target;
/// - a `tenant` record: a `down-and-up` target at the root; never a `down` target.
///
/// A target of a `tenant` or `root` collection is checked as before. A target the binding cannot
/// read was validation's `400 reference`. A move re-checks every outgoing reference.
pub async fn references(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    collection: &Collection,
    stored: Option<&Record>,
    body: &Record,
) -> Result<(), WriteError> {
    if !places(collection) {
        return Ok(());
    }
    let Some(bound) = Bound::of(tx) else {
        return Ok(());
    };
    let all = stored.is_none() || moved(stored, body);
    let mut after: Record = stored.cloned().unwrap_or_default();
    after.extend(body.iter().map(|(k, v)| (k.clone(), v.clone())));
    let Some(x) = node_of(after.get(ORG_NODE_FIELD)) else {
        return Ok(());
    };
    let mut errors = Vec::new();
    for field in &collection.fields {
        if field.name() == ORG_NODE_FIELD || field.audit || field.entry.relationship.is_none() {
            continue;
        }
        if !all && !body.contains_key(field.name()) {
            continue;
        }
        let (Some(target), Some(id)) = (field.target(), node_of(after.get(field.name()))) else {
            continue;
        };
        let Some((tree, y)) = target_node(tx, registry, target, id).await? else {
            continue;
        };
        // Kn-dev spec p9/12 R25: no reference into a frozen subtree appears after the start;
        // clearing one (a null) never reaches here.
        if body.contains_key(field.name()) {
            refuse_frozen(
                tx,
                bound.tenant,
                y,
                Some(&format!("/data/relationships/{}", field.name())),
                false,
            )
            .await?;
        }
        if tree.scope != TreeScope::Node {
            continue;
        }
        let ok = match (collection.tree.scope, collection.tree.up(), tree.up()) {
            (TreeScope::Node, false, false) => above(tx, bound.tenant, x, y).await?,
            (TreeScope::Node, false, true) => {
                above(tx, bound.tenant, x, y).await? || above(tx, bound.tenant, y, x).await?
            }
            (TreeScope::Node, true, true) => above(tx, bound.tenant, y, x).await?,
            (TreeScope::Tenant, _, true) => y == bound.tenant,
            _ => false,
        };
        if !ok {
            let mut meta = Map::new();
            meta.insert("field".to_owned(), Value::String(field.name().to_owned()));
            errors.push(
                FieldError::new(
                    field.name(),
                    REFERENCE_NOT_IN_REACH,
                    format!(
                        "The record referenced by '{}' is not read by every org node that reads this record",
                        field.name()
                    ),
                )
                .with_meta(meta),
            );
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(WriteError::Validation(errors))
    }
}

/// `409 CASCADE_TOO_LARGE` for a master's move past `limit` records (R29).
fn too_large(limit: u64, counts: &std::collections::BTreeMap<String, u64>) -> WriteError {
    let mut meta = Map::new();
    meta.insert(
        "counts".to_owned(),
        Value::Object(counts.iter().map(|(k, v)| (k.clone(), Value::from(*v))).collect()),
    );
    WriteError::Conflict {
        code: "CASCADE_TOO_LARGE",
        detail: format!("Moving this record would move more than {limit} records with it"),
        meta,
    }
}

impl crate::Pipeline {
    /// The `MASTER_DETAIL` children of record `id` of `master`: each child collection with the
    /// field that points at it and the children's ids, read through the binding.
    async fn children(
        &self,
        tx: &mut Tx<'_, '_>,
        master: &Collection,
        ids: &[Uuid],
    ) -> Result<Vec<(Collection, Vec<Uuid>)>, WriteError> {
        let Tx::Tenant(tenant_tx) = tx else {
            return Ok(Vec::new());
        };
        let registry = self.registry();
        let types: Vec<&str> = registry
            .catalog()
            .entries()
            .filter(|entry| entry.relationship == Some(Relationship::MasterDetail))
            .map(|entry| entry.key.as_str())
            .collect();
        let referrers = core_storage::definition::cascade_referrers(tenant_tx, master.name(), &types).await?;
        let mut found = Vec::new();
        for user in referrers.into_iter().filter(|c| c.active) {
            let child = user
                .resolve(registry)
                .map_err(|problems| WriteError::Internal(problems.join("; ")))?;
            let table = tenant_tx.user_table(child.table())?.quoted();
            let mut children = Vec::new();
            for field in child.fields.iter().filter(|f| {
                f.entry.relationship == Some(Relationship::MasterDetail) && f.target() == Some(master.name())
            }) {
                let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                    "SELECT t.id FROM {table} AS t WHERE t.tenant_id = "
                ));
                qb.push_bind(tenant_tx.tenant().as_uuid())
                    .push(format!(" AND t.{} = ANY(", crate::store::quote(&field.column)))
                    .push_bind(ids)
                    .push(") ORDER BY t.id");
                let ids: Vec<Uuid> = qb.build_query_scalar().fetch_all(tenant_tx.conn()).await?;
                children.extend(ids);
            }
            children.sort_unstable();
            children.dedup();
            if !children.is_empty() {
                found.push((child, children));
            }
        }
        Ok(found)
    }

    /// R29: a master's move moves its children, and theirs, to `node` in the same transaction,
    /// each as a pipeline update under the same checks. The first move counts the whole set
    /// against the request's `query.cascade.max-records` before it writes.
    pub(crate) async fn move_children(
        &self,
        tx: &mut Tx<'_, '_>,
        request: &crate::Request<'_>,
        master: &Collection,
        id: Uuid,
        node: &Value,
    ) -> Result<Vec<kn_outbox::PendingReceipt>, WriteError> {
        if !places(master) {
            return Ok(Vec::new());
        }
        if let Some(limit) = request.cascade_max() {
            let mut counts = std::collections::BTreeMap::<String, u64>::new();
            let mut total = 0u64;
            let mut queue: Vec<(Collection, Vec<Uuid>)> = vec![(master.clone(), vec![id])];
            while let Some((parent, ids)) = queue.pop() {
                for (child, ids) in self.children(tx, &parent, &ids).await? {
                    let n = u64::try_from(ids.len()).unwrap_or(u64::MAX);
                    total = total.saturating_add(n);
                    *counts.entry(child.name().to_owned()).or_default() += n;
                    if total > limit {
                        return Err(too_large(limit, &counts));
                    }
                    queue.push((child, ids));
                }
            }
        }
        let nested = request.unbounded();
        let mut pending = Vec::new();
        for (child, ids) in self.children(tx, master, &[id]).await? {
            for child_id in ids {
                let body = Record::from_iter([(ORG_NODE_FIELD.to_owned(), node.clone())]);
                let written = Box::pin(self.update(tx, &nested, &child, child_id, body)).await?;
                pending.extend(written.pending);
            }
        }
        Ok(pending)
    }
}
