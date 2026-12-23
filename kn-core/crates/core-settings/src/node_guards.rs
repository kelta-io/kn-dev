//! What a node value holds keeps (kn-dev spec p9/08 R3, R4, C14). Node values are kept out of
//! the config graph (`nodeField`), so the generic reference guard (spec p2/08 G2) never sees
//! them; these delete guards probe the node rows instead:
//!
//! - **The node:** an `org-nodes` row that has values is not deleted (`409 IN_USE`,
//!   `meta.dependants` `{type: "setting-values", key, path: "/orgNodeId"}`). The foreign key
//!   `setting_value_org_node_fkey` (`RESTRICT`) backs it.
//! - **What a value names:** a row of a collection a definition that allows `org-node` names
//!   through `x-kn-ref` (`by: key`, `onDelete: restrict`: `ui-themes`, `ui-routes`), on the value
//!   or on the items of a list value (kn-dev spec p9/07 R30's choices; kn-identity's
//!   `identity.sign-in.allowed-methods` names `auth-methods`, kn-dev spec p9/09 R24), is not deleted
//!   while a node value names it (`409 IN_USE`, `path: "/value"`). The guard reads the live
//!   definitions at each delete, so a module's definition takes part without a new binding, and
//!   a delete of a collection no such definition names makes no query.

use std::sync::Arc;

use core_metadata::WriteError;
use core_metadata::hooks::{DeleteGuard, HookContext, StoredRead};
use core_metadata::store::{Record, Tx};
use core_model::Collection;
use futures::FutureExt;
use futures::future::BoxFuture;
use kn_settings::{Registry, SETTING_VALUES, Scope, Settings};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The `org-nodes` collection.
pub const ORG_NODES: &str = "org-nodes";
/// The node guard's name.
pub const NODE_VALUES_HOOK: &str = "org-node-setting-values";
/// The reference guard's name.
pub const NODE_REFERENCES_HOOK: &str = "org-node-setting-references";
/// The most dependants one refusal lists.
const DEPENDANTS: i64 = 20;

macro_rules! run {
    ($tx:expr, $query:expr, $fetch:ident) => {
        match $tx {
            Tx::Tenant(t) => $query.$fetch(t.conn()).await,
            Tx::PlatformFor(t, _) | Tx::Platform(t) => $query.$fetch(t.conn()).await,
        }
    };
}

fn failed(what: &'static str) -> impl Fn(sqlx::Error) -> WriteError {
    move |error| WriteError::Internal(format!("read the node values ({what}): {error}"))
}

fn in_use(context: &HookContext<'_>, ids: &[Uuid], count: i64, path: &str, detail: String) -> WriteError {
    let dependants: Vec<Value> = ids
        .iter()
        .map(|id| json!({"type": SETTING_VALUES, "key": context.pipeline.wire_id(SETTING_VALUES, id), "path": path}))
        .collect();
    WriteError::Conflict {
        code: core_metadata::guards::references::IN_USE,
        detail,
        meta: Map::from_iter([
            ("dependantCount".to_owned(), json!(count)),
            ("dependants".to_owned(), Value::Array(dependants)),
        ]),
    }
}

/// Which node values a probe counts.
enum Probe<'p> {
    /// The values of one node.
    Node(Uuid),
    /// The node values of `keys` whose value is `name` or an array that holds it.
    Naming { keys: &'p [String], name: &'p str },
}

/// The node values `probe` names: the first [`DEPENDANTS`] ids and the count.
async fn probe(tx: &mut Tx<'_, '_>, tenant: Uuid, probe: Probe<'_>) -> Result<(Vec<Uuid>, i64), WriteError> {
    const NODE_COUNT: &str = "SELECT count(*) FROM setting_value WHERE tenant_id = $1 AND org_node_id = $2";
    const NODE_IDS: &str = "SELECT id FROM setting_value WHERE tenant_id = $1 AND org_node_id = $2 \
         ORDER BY id LIMIT 20";
    const NAMING_COUNT: &str = "SELECT count(*) FROM setting_value WHERE tenant_id = $1 \
         AND org_node_id IS NOT NULL AND key = ANY($2) \
         AND (value = to_jsonb($3::text) OR value @> jsonb_build_array($3::text))";
    const NAMING_IDS: &str = "SELECT id FROM setting_value WHERE tenant_id = $1 \
         AND org_node_id IS NOT NULL AND key = ANY($2) \
         AND (value = to_jsonb($3::text) OR value @> jsonb_build_array($3::text)) \
         ORDER BY id LIMIT 20";
    const _: () = assert!(DEPENDANTS == 20);
    let (count, ids) = match probe {
        Probe::Node(node) => {
            let count = sqlx::query_scalar::<_, i64>(NODE_COUNT).bind(tenant).bind(node);
            let count = run!(tx, count, fetch_one).map_err(failed("count"))?;
            if count == 0 {
                return Ok((Vec::new(), 0));
            }
            let ids = sqlx::query_scalar::<_, Uuid>(NODE_IDS).bind(tenant).bind(node);
            (count, run!(tx, ids, fetch_all).map_err(failed("ids"))?)
        }
        Probe::Naming { keys, name } => {
            let count = sqlx::query_scalar::<_, i64>(NAMING_COUNT)
                .bind(tenant)
                .bind(keys)
                .bind(name);
            let count = run!(tx, count, fetch_one).map_err(failed("count"))?;
            if count == 0 {
                return Ok((Vec::new(), 0));
            }
            let ids = sqlx::query_scalar::<_, Uuid>(NAMING_IDS)
                .bind(tenant)
                .bind(keys)
                .bind(name);
            (count, run!(tx, ids, fetch_all).map_err(failed("ids"))?)
        }
    };
    Ok((ids, count))
}

fn tenant_of(tx: &Tx<'_, '_>) -> Option<Uuid> {
    tx.tenant().map(|tenant| tenant.as_uuid())
}

/// R4: a node that has values is not deleted.
#[derive(Debug)]
pub struct NodeValues;

impl DeleteGuard for NodeValues {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let (Some(tenant), Some(node)) = (
                tenant_of(tx),
                record
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|id| id.parse::<Uuid>().ok()),
            ) else {
                return Ok(());
            };
            let (ids, count) = probe(tx, tenant, Probe::Node(node)).await?;
            if count == 0 {
                return Ok(());
            }
            Err(in_use(
                &context,
                &ids,
                count,
                "/orgNodeId",
                format!("The node holds {count} setting values"),
            ))
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

/// The keys of the definitions that allow `org-node` and name `collection` by key with
/// `onDelete: restrict`, on the value or on a list value's items.
pub fn restricting_keys(registry: &Registry, collection: &str) -> Vec<String> {
    let restricts = |reference: Option<&Value>| {
        reference.is_some_and(|reference| {
            reference.get("type").and_then(Value::as_str) == Some(collection)
                && reference.get("by").and_then(Value::as_str) == Some("key")
                && reference.get("onDelete").and_then(Value::as_str) == Some("restrict")
        })
    };
    registry
        .definitions()
        .filter(|d| d.allows(Scope::OrgNode))
        .filter(|d| {
            restricts(d.schema.get("x-kn-ref"))
                || restricts(d.schema.get("items").and_then(|items| items.get("x-kn-ref")))
        })
        .map(|d| d.key.clone())
        .collect()
}

/// R3: a row a node value names is not deleted.
pub struct NodeReferences(pub Arc<Settings>);

impl std::fmt::Debug for NodeReferences {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeReferences").finish_non_exhaustive()
    }
}

impl DeleteGuard for NodeReferences {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let keys = restricting_keys(&self.0.registry(), context.collection.name());
            let Some(tenant) = tenant_of(tx) else {
                return Ok(());
            };
            if keys.is_empty() {
                return Ok(());
            }
            let Some(name) = core_model::registry::record_key(context.collection, record) else {
                return Ok(());
            };
            let (ids, count) = probe(
                tx,
                tenant,
                Probe::Naming {
                    keys: &keys,
                    name: &name,
                },
            )
            .await?;
            if count == 0 {
                return Ok(());
            }
            Err(in_use(
                &context,
                &ids,
                count,
                "/value",
                format!("{count} org-node setting values name {name}"),
            ))
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// R3: core's theme and home route keys guard their targets; no other key does.
    #[test]
    fn branding_references_restrict() {
        let registry = crate::definitions::fallback_registry();
        let sorted = |mut keys: Vec<String>| {
            keys.sort();
            keys
        };
        assert_eq!(
            sorted(restricting_keys(&registry, "ui-themes")),
            ["ui.theme.active", "ui.theme.choices"]
        );
        assert_eq!(
            sorted(restricting_keys(&registry, "ui-routes")),
            ["ui.home.choices", "ui.home.route"]
        );
        assert!(restricting_keys(&registry, "profiles").is_empty());
    }

    /// Kn-dev spec p9/09 R24: an array whose items name a collection restricts it too.
    #[test]
    fn array_items_restrict() {
        let definition = |key: &str, schema: Value| kn_settings::Definition {
            key: key.to_owned(),
            label: key.to_owned(),
            description: String::new(),
            category: "sign-in-policy".to_owned(),
            schema,
            default: Value::Null,
            allowed_scopes: vec![Scope::OrgNode],
            exposure: kn_settings::Exposure::Admin,
            write_permission: "MANAGE_USERS".to_owned(),
            user_editable: false,
            protected: false,
            guard: true,
            local: false,
            combine: Some(kn_settings::Combine::Intersect),
            owner: "module:kn-identity".to_owned(),
        };
        let reference = json!({"type": "auth-methods", "by": "key", "onDelete": "restrict"});
        let registry = Registry::from_layers(kn_settings::Layers {
            definitions: vec![
                definition(
                    "identity.sign-in.allowed-methods",
                    json!({"type": ["array", "null"], "items": {"type": "string", "x-kn-ref": reference}}),
                ),
                definition("identity.mfa.required", json!({"type": ["boolean", "null"]})),
            ],
            ..kn_settings::Layers::default()
        });
        assert_eq!(
            restricting_keys(&registry, "auth-methods"),
            ["identity.sign-in.allowed-methods"]
        );
    }
}
