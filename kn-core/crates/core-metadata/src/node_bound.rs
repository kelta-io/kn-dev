//! Providers and methods bound to an org node (kn-dev spec p9/09 R12): the rules `oidc-providers`
//! and `auth-methods` share about their `orgNodeId`. A security path
//! (`.github/security-paths.yaml`).
//!
//! - `orgNodeId` never names the root: a tenant-wide row leaves it empty (`400 orgNodeIsRoot` at
//!   `/data/relationships/orgNodeId`). Another tenant's node is the reference check's `400
//!   reference`, and the field is immutable (`immutableFields`).
//! - A node-bound row's `name` is unique in the tenant across node-bound and tenant-wide rows: a
//!   create that reuses one answers `409 CONFLICT` with `meta.id`, so a config apply, which reads
//!   only shared rows (08 R7), never hides a collision behind a skipped read. [`NameConflict`] is
//!   a defaults hook (stage 6), so it answers before the field's `400 unique` (stage 7) would.
//!   Two tenant-wide rows keep the field's `400 unique` and the reference guard's `409
//!   UNIQUE_VIOLATION` (K1).

use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::error::{FieldError, WriteError};
use crate::hooks::{DefaultsHook, HookContext, StoredRead};
use crate::store::{Record, Tx, on_conn};

/// The defaults hook of R12's name rule on a create of `oidc-providers` or `auth-methods`.
#[derive(Clone, Copy, Debug)]
pub struct NameConflict(pub Table);

/// The hook's name.
pub const NAME_CONFLICT: &str = "node-bound-name";

impl DefaultsHook for NameConflict {
    fn fill<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move { name_conflict(&context, tx, self.0, record).await }.boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Reads other rows of the tenant by name, no stored field of this one.
        Vec::new()
    }
}

/// The field.
pub const ORG_NODE_ID: &str = "orgNodeId";
/// The root is never named (p9/08 R2's code).
pub const ORG_NODE_IS_ROOT: &str = "orgNodeIsRoot";

/// The node `record` is bound to, if any.
pub fn node_of(record: &Record) -> Option<Uuid> {
    record
        .get(ORG_NODE_ID)
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
}

/// `400 orgNodeIsRoot` when `record` names the root of `tx`'s tenant (whose id is the tenant's).
pub fn root_problem(tx: &Tx<'_, '_>, record: &Record) -> Option<FieldError> {
    let tenant = tx.tenant()?;
    (node_of(record) == Some(tenant.as_uuid())).then(|| {
        FieldError::new(
            ORG_NODE_ID,
            ORG_NODE_IS_ROOT,
            "The root is the tenant: a tenant-wide row names no node",
        )
    })
}

/// Which table a name is unique in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Table {
    /// `oidc_provider`.
    Providers,
    /// `auth_method`.
    Methods,
}

/// On a create (the name is immutable): `409 CONFLICT` with `meta.id` when another row of the
/// tenant has `after`'s name and either row is node-bound.
async fn name_conflict(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    table: Table,
    after: &Record,
) -> Result<(), WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(());
    };
    let Some(name) = after.get("name").and_then(Value::as_str).map(str::to_owned) else {
        return Ok(());
    };
    let own = after
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok());
    let sql = match table {
        Table::Providers => {
            "SELECT id, org_node_id FROM oidc_provider WHERE tenant_id = $1 AND name = $2 \
             AND ($3::uuid IS NULL OR id <> $3)"
        }
        Table::Methods => {
            "SELECT id, org_node_id FROM auth_method WHERE tenant_id = $1 AND name = $2 \
             AND ($3::uuid IS NULL OR id <> $3)"
        }
    };
    let found: Option<(Uuid, Option<Uuid>)> = on_conn!(tx, |conn| {
        sqlx::query_as(sql)
            .bind(tenant.as_uuid())
            .bind(&name)
            .bind(own)
            .fetch_optional(conn)
            .await?
    });
    match found {
        Some((id, node)) if node.is_some() || node_of(after).is_some() => Err(WriteError::Conflict {
            code: "CONFLICT",
            detail: format!("The tenant already has a row named '{name}'"),
            meta: Map::from_iter([(
                "id".to_owned(),
                json!(context.pipeline.wire_id(context.collection.name(), id)),
            )]),
        }),
        _ => Ok(()),
    }
}
