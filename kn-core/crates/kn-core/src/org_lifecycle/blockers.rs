//! Kn-dev spec p9/12 R39: what blocks a purge of the subtree S under a node, read through a root
//! binding under [`LABEL`] so no read rule of the requester hides one. The export (R32) and the
//! confirm run the same queries.
//!
//! - `{kind: "reference", collection, field, count}`: records outside S whose reference field (a
//!   `LOOKUP` or `MASTER_DETAIL` by its id column, or a polymorphic reference by its type and id
//!   columns) names a record in S. A record is in S when its `orgNode` is a node of S; a
//!   reference to an `org-nodes` row of S counts too. The `orgNode` field itself is the placement,
//!   never a reference.
//! - `{kind: "domain", id}`: a custom domain at a node of S (slice 10 R7).
//! - `{kind: "config", collection, id}`: a node-bound sign-in row at a node of S (slice 09 R5,
//!   R12): an `org-node-email-domains`, `oidc-providers` or `auth-methods` item, removed through
//!   its API first.
//! - `{kind: "keptDocument", id, keepUntil}`: a signed document that must still be kept (kn-dev
//!   spec p6/17 R33).

use core_model::tree::TreeScope;
use core_model::{Collection, SystemCollectionRegistry};
use kn_db::TenantTx;
use serde_json::{Value, json};
use uuid::Uuid;

/// The root binding's label (R39, `scans::ROOT_BINDINGS`).
pub const LABEL: &str = "offboarding-blockers";
/// The manifest holds at most this many (`export-manifest.v1` `blockers.maxItems`).
pub const MAX: usize = 100;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

const DOMAINS: &str = "SELECT d.id FROM org_node_domain d JOIN org_node_closure c \
     ON c.tenant_id = d.tenant_id AND c.descendant_id = d.org_node_id AND c.ancestor_id = $2 \
     WHERE d.tenant_id = $1 ORDER BY d.id LIMIT 100";

/// The documents at a node of S whose `keepUntil` is ahead, the last to go first.
const KEPT_DOCUMENTS: &str = "SELECT d.id, (EXTRACT(EPOCH FROM d.keep_until) * 1000000)::bigint, d.time_zone \
     FROM document d JOIN org_node_closure c \
     ON c.tenant_id = d.tenant_id AND c.descendant_id = d.org_node_id AND c.ancestor_id = $2 \
     WHERE d.tenant_id = $1 AND d.keep_until > now() ORDER BY d.keep_until DESC, d.id LIMIT 100";

/// Slice 09's node-bound configuration at a node of S, by collection and table (R39).
const CONFIG: [(&str, &str); 3] = [
    ("org-node-email-domains", "org_node_email_domain"),
    ("oidc-providers", "oidc_provider"),
    ("auth-methods", "auth_method"),
];

/// A target a reference may name: its collection name, its table and whether its rows sit at a
/// node (`None`: the `org-nodes` table, whose row is the node).
struct Target {
    name: String,
    table: String,
    node_scoped: bool,
}

/// The blockers of S under `node`, in a transaction bound at the root under [`LABEL`].
pub async fn find(
    tx: &mut TenantTx<'_>,
    registry: &SystemCollectionRegistry,
    settings: &kn_settings::Settings,
    node: Uuid,
) -> Result<Vec<Value>, BoxError> {
    find_in(tx, registry, Some(settings), node, None).await
}

/// `found` as an answer names it: a domain's, a config row's or a kept document's `id` as its wire id (kn-dev spec
/// p10/09 R14). The manifest and the offboarding's row keep the stored ids.
pub fn served(prefixes: &core_model::Prefixes, mut found: Vec<Value>) -> Vec<Value> {
    for blocker in &mut found {
        let collection = match blocker["kind"].as_str() {
            Some("domain") => "org-node-domains".to_owned(),
            Some("keptDocument") => crate::documents::DOCUMENTS.to_owned(),
            Some("config") => blocker["collection"].as_str().unwrap_or_default().to_owned(),
            _ => continue,
        };
        if let Some(id) = blocker["id"].as_str() {
            blocker["id"] = json!(prefixes.wire(&collection, id));
        }
    }
    found
}

/// R43's defect guard: the references from outside S to the rows `ids` of collection `target`
/// (no domain is read).
pub async fn into(
    tx: &mut TenantTx<'_>,
    registry: &SystemCollectionRegistry,
    node: Uuid,
    target: &str,
    ids: &[Uuid],
) -> Result<Vec<Value>, BoxError> {
    find_in(tx, registry, None, node, Some((target, ids))).await
}

async fn find_in(
    tx: &mut TenantTx<'_>,
    registry: &SystemCollectionRegistry,
    settings: Option<&kn_settings::Settings>,
    node: Uuid,
    only: Option<(&str, &[Uuid])>,
) -> Result<Vec<Value>, BoxError> {
    let tenant = tx.tenant().as_uuid();
    let mut found = Vec::new();
    let mut collections: Vec<Collection> = Vec::new();
    for user in core_storage::definition::load_all(tx).await? {
        if !user.active {
            continue;
        }
        if let Ok(collection) = user.resolve(registry) {
            collections.push(collection);
        }
    }
    let mut targets = vec![Target {
        name: "org-nodes".into(),
        table: "org_node".into(),
        node_scoped: false,
    }];
    for collection in &collections {
        if collection.tree.scope == TreeScope::Node {
            targets.push(Target {
                name: collection.name().to_owned(),
                table: tx.user_table(collection.table())?.quoted(),
                node_scoped: true,
            });
        }
    }
    if let Some((name, _)) = only {
        targets.retain(|t| t.name == name);
    }
    for source in &collections {
        let table = tx.user_table(source.table())?.quoted();
        let source_scoped = source.tree.scope == TreeScope::Node;
        for field in &source.fields {
            if field.name() == core_model::tree::ORG_NODE_FIELD || field.companion_of.is_some() {
                continue;
            }
            let (named, type_column): (Vec<&Target>, Option<String>) = match (field.target(), field.type_field()) {
                (_, Some(type_field)) => {
                    let Some(column) = source
                        .fields
                        .iter()
                        .find(|f| f.name() == type_field)
                        .map(|f| f.column.clone())
                    else {
                        continue;
                    };
                    (targets.iter().collect(), Some(column))
                }
                (Some(target), None) => (targets.iter().filter(|t| t.name == target).collect(), None),
                (None, None) => continue,
            };
            let mut count: i64 = 0;
            for target in named {
                let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
                    "SELECT count(*) FROM {table} AS r JOIN {} AS t ON t.tenant_id = r.tenant_id AND t.id = r.{} \
                     JOIN org_node_closure c ON c.tenant_id = t.tenant_id AND c.ancestor_id = ",
                    target.table, field.column
                ));
                qb.push_bind(node).push(format!(
                    " AND c.descendant_id = t.{} WHERE r.tenant_id = ",
                    if target.node_scoped {
                        kn_db::ORG_NODE_COLUMN
                    } else {
                        "id"
                    }
                ));
                qb.push_bind(tenant);
                if let Some((_, ids)) = only {
                    qb.push(" AND t.id = ANY(").push_bind(ids.to_vec()).push(")");
                }
                if let Some(column) = &type_column {
                    qb.push(format!(" AND r.{column} = ")).push_bind(target.name.clone());
                }
                if source_scoped {
                    // A record in S referencing S blocks nothing: both go.
                    qb.push(format!(
                        " AND NOT EXISTS (SELECT 1 FROM org_node_closure s WHERE s.tenant_id = r.tenant_id \
                         AND s.descendant_id = r.{} AND s.ancestor_id = ",
                        kn_db::ORG_NODE_COLUMN
                    ))
                    .push_bind(node)
                    .push(")");
                }
                let n: i64 = qb.build_query_scalar().fetch_one(tx.conn()).await?;
                count += n;
            }
            if count > 0 && found.len() < MAX {
                found.push(json!({
                    "kind": "reference",
                    "collection": source.name(),
                    "field": field.name(),
                    "count": count,
                }));
            }
        }
    }
    if only.is_some() {
        return Ok(found);
    }
    let domains: Vec<Uuid> = sqlx::query_scalar(DOMAINS)
        .bind(tenant)
        .bind(node)
        .fetch_all(tx.conn())
        .await?;
    for id in domains {
        if found.len() < MAX {
            found.push(json!({"kind": "domain", "id": id}));
        }
    }
    for (collection, table) in CONFIG {
        let ids: Vec<Uuid> = sqlx::QueryBuilder::<sqlx::Postgres>::new(format!(
            "SELECT d.id FROM {table} d JOIN org_node_closure c \
             ON c.tenant_id = d.tenant_id AND c.descendant_id = d.org_node_id AND c.ancestor_id = $2 \
             WHERE d.tenant_id = $1 ORDER BY d.id LIMIT 100"
        ))
        .build_query_scalar()
        .bind(tenant)
        .bind(node)
        .fetch_all(tx.conn())
        .await?;
        for id in ids {
            if found.len() < MAX {
                found.push(json!({"kind": "config", "collection": collection, "id": id}));
            }
        }
    }
    // Kn-dev spec p6/17 R33: a signed document of a record in S that must still be kept.
    let kept: Vec<(Uuid, i64, String)> = sqlx::query_as(KEPT_DOCUMENTS)
        .bind(tenant)
        .bind(node)
        .fetch_all(tx.conn())
        .await?;
    for (id, until, zone) in kept {
        if found.len() < MAX {
            let until = crate::documents::read::day(until, &zone);
            found.push(json!({"kind": "keptDocument", "id": id, "keepUntil": until}));
        }
    }
    // Kn-dev spec p10/08 R45: an active legal hold that matches a record at a node of S.
    if let Some(settings) = settings {
        for name in holds(tx, settings, &collections, node).await? {
            if found.len() < MAX {
                found.push(json!({"kind": "legalHold", "name": name}));
            }
        }
    }
    Ok(found)
}

/// R45: the names of the active holds that hold a record at a node of S (no reason). A collection
/// hold counts when its collection has a record in S (its condition is not evaluated: the purge
/// stays blocked until the hold is released, which is the safe side); a subject hold counts when its
/// subject, or a record below it, sits in S.
async fn holds(
    tx: &mut TenantTx<'_>,
    settings: &kn_settings::Settings,
    collections: &[Collection],
    node: Uuid,
) -> Result<Vec<String>, BoxError> {
    use core_metadata::erasure::{HoldScope, active_holds, held_set};
    use core_metadata::store::Tx;
    let mut wrapped = Tx::Tenant(tx);
    let active = active_holds(&mut wrapped).await?;
    if active.is_empty() {
        return Ok(Vec::new());
    }
    let set = held_set(&mut wrapped, settings).await?;
    let Tx::Tenant(tx) = wrapped else { return Ok(Vec::new()) };
    let tenant = tx.tenant().as_uuid();
    let mut names: Vec<String> = Vec::new();
    // The held records in S, by collection: the first hold naming the record's subject or collection.
    for collection in collections.iter().filter(|c| c.tree.scope == TreeScope::Node) {
        let table = tx.user_table(collection.table())?.quoted();
        let collection_held = set.collections.iter().any(|c| c == collection.name());
        let mut qb =
            sqlx::QueryBuilder::<sqlx::Postgres>::new(format!("SELECT count(*) FROM {table} r WHERE r.tenant_id = "));
        qb.push_bind(tenant).push(format!(
            " AND EXISTS (SELECT 1 FROM org_node_closure c WHERE c.tenant_id = r.tenant_id \
             AND c.descendant_id = r.{} AND c.ancestor_id = ",
            kn_db::ORG_NODE_COLUMN
        ));
        qb.push_bind(node).push(") AND (").push_bind(collection_held);
        qb.push(" OR r.id = ANY(").push_bind(set.records.clone()).push("))");
        let n: i64 = qb.build_query_scalar().fetch_one(tx.conn()).await?;
        if n == 0 {
            continue;
        }
        for hold in &active {
            let matches = match &hold.scope {
                HoldScope::Collection { collection: held, .. } => held == collection.name(),
                // A subject hold counts for a record of S it holds; which hold is not tracked per
                // record, so every subject hold whose subject is a record of S, or any subject hold
                // when a descendant of its subject is in S, names itself.
                HoldScope::Subject { .. } => true,
            };
            if matches && !names.contains(&hold.name) {
                names.push(hold.name.clone());
            }
        }
    }
    Ok(names)
}
