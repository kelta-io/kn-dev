//! The writer of `user-entitlements` (kn-dev spec p4/13 C3): the module install whose consent holds
//! a write grant on it, and only that one (the one-writer plan rule is
//! [`crate::contributors::permissions`]). **Security path** (CODEOWNERS; kn-dev CLAUDE.md rule 10).
//!
//! - **The provider stamp** ([`Provider`]): core sets `provider` on every row a module principal
//!   creates, to that module's id, whatever the body says. A principal edits or deletes only rows
//!   whose `provider` is its own module (`403 FORBIDDEN`). Anyone but a module's principal and
//!   core's own writers (`Actor::Platform`, the user cascade) is refused too: the bundle already
//!   clamps every person to read (kn-dev spec p4/13 C2), so this is the second lock.
//! - **Losing the grant** ([`Entitlements`], a contributor): an uninstall, or an upgrade whose
//!   consent holds no write on the collection any more, deletes the rows the module wrote, in the
//!   apply's transaction. The plan counts them under `destructive` ([`rows`]).

use core_metadata::actor::Actor;
use core_metadata::error::WriteError;
use core_metadata::hooks::{Access, AccessHook, DefaultsHook, HookContext, HooksBuilder, StoredRead, Trigger};
use core_metadata::store::{Record, Tx};
use core_model::Collection;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use kn_outbox::PendingReceipt;
use serde_json::Value;
use std::sync::Arc;

use crate::contributors::permissions;
use crate::contributors::{Contributor, Lifecycle, Planned, Target};
use crate::installs::grants;

/// The stamped field.
pub const PROVIDER: &str = "provider";

const MODULE_OF_PRINCIPAL: &str = "SELECT module_id FROM tenant_module WHERE tenant_id = $1 AND principal_id = $2";
// Kn-dev spec p9/11 R15: a writer's rows of both collections, counted and deleted together.
const COUNT: &str = "SELECT (SELECT count(*) FROM user_entitlement WHERE tenant_id = $1 AND provider = $2) \
     + (SELECT count(*) FROM node_entitlement WHERE tenant_id = $1 AND provider = $2)";
const DELETE_MEMBERS: &str = "DELETE FROM user_entitlement WHERE tenant_id = $1 AND provider = $2";
const DELETE_NODES: &str = "DELETE FROM node_entitlement WHERE tenant_id = $1 AND provider = $2";

/// The rows of `user-entitlements` module `module_id` wrote.
///
/// # Errors
/// The database's.
pub async fn rows(tx: &mut TenantTx<'_>, module_id: &str) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(COUNT)
        .bind(tx.tenant().as_uuid())
        .bind(module_id)
        .fetch_one(tx.conn())
        .await
}

/// Whether an upgrade to `after` (the target manifest) or an uninstall (`after` none) takes the
/// write grant on `user-entitlements` from an install whose stored grants are `stored`.
pub fn drops_writer(stored: &Value, after: Option<&Value>) -> bool {
    permissions::writes(&grants::of_stored(stored)) && after.is_none_or(|m| !permissions::writes(&grants::declared(m)))
}

/// What a write of `user-entitlements` may do, for `who` (pure; the hook reads the facts).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Core's own write: no stamp, no check.
    Core,
    /// A module's principal: the module id.
    Module(String),
    /// Anyone else.
    Refused,
}

/// The stamp and ownership rule, over the stored row's `provider` and the writer's module.
pub fn judge(
    verdict: &Verdict,
    access: Access,
    stored: Option<&Record>,
    body: Option<&Record>,
) -> Result<Option<String>, String> {
    let module = match verdict {
        Verdict::Core => return Ok(None),
        Verdict::Refused => {
            return Err("Only the module that holds the write grant writes the entitlements".to_owned());
        }
        Verdict::Module(module) => module,
    };
    let own = |record: &Record| record.get(PROVIDER).and_then(Value::as_str) == Some(module.as_str());
    match access {
        Access::Create => Ok(Some(module.clone())),
        Access::Update | Access::Delete => {
            if stored.is_some_and(own) {
                // `provider` is core's: a body may not move the row to another module.
                if let Some(sent) = body.and_then(|b| b.get(PROVIDER))
                    && !sent.is_null()
                    && sent.as_str() != Some(module.as_str())
                {
                    return Err("provider is set by core".to_owned());
                }
                Ok(None)
            } else {
                Err("An entitlements row is changed only by the module that wrote it".to_owned())
            }
        }
    }
}

async fn verdict(context: &HookContext<'_>, tx: &mut Tx<'_, '_>) -> Result<Verdict, WriteError> {
    let user = match context.actor {
        Actor::Platform(_) => return Ok(Verdict::Core),
        Actor::User { user_id, .. } => *user_id,
        Actor::Guest { .. } | Actor::PlatformAdmin { .. } => return Ok(Verdict::Refused),
    };
    let tenant = tx.tenant().map(|t| t.as_uuid());
    let Some(tenant) = tenant else {
        return Ok(Verdict::Refused);
    };
    let found: Option<String> = match tx {
        Tx::Tenant(tx) => sqlx::query_scalar(MODULE_OF_PRINCIPAL)
            .bind(tenant)
            .bind(user)
            .fetch_optional(tx.conn())
            .await
            .map_err(WriteError::Database)?,
        _ => None,
    };
    Ok(found.map_or(Verdict::Refused, Verdict::Module))
}

/// The hook of `user-entitlements`: refuses a write that is not the owning module's (access stage)
/// and stamps `provider` on a create (defaults stage).
#[derive(Debug)]
pub struct Provider;

impl AccessHook for Provider {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        access: Access,
        stored: Option<&'a Record>,
        body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let who = verdict(&context, tx).await?;
            judge(&who, access, stored, body)
                .map(|_| ())
                .map_err(WriteError::Forbidden)
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        let name = collection.name();
        vec![
            StoredRead::new(Trigger::AnyUpdate, name, PROVIDER),
            StoredRead::new(Trigger::Delete, name, PROVIDER),
        ]
    }
}

impl DefaultsHook for Provider {
    fn fill<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let who = verdict(&context, tx).await?;
            if let Some(module) = judge(&who, Access::Create, None, None).map_err(WriteError::Forbidden)? {
                record.insert(PROVIDER.to_owned(), Value::String(module));
            }
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        Vec::new()
    }
}

/// Binds [`Provider`] to `user-entitlements` and (kn-dev spec p9/11 R15) `node-entitlements`.
pub fn bind(builder: HooksBuilder) -> HooksBuilder {
    let provider = Arc::new(Provider);
    let mut builder = builder;
    for collection in permissions::ENTITLEMENT_COLLECTIONS {
        builder =
            builder
                .access(collection, "provider", provider.clone())
                .defaults(collection, "provider", provider.clone());
    }
    builder
}

/// The contributor that deletes a module's rows when it loses the write grant.
#[derive(Clone, Copy, Debug)]
pub struct Entitlements;

impl Contributor for Entitlements {
    fn list(&self) -> &'static str {
        "permissions"
    }

    fn plan(&self, _manifest: &Value, _lifecycle: Lifecycle) -> Planned {
        Planned::default()
    }

    fn apply<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        target: Target<'a>,
        lifecycle: Lifecycle,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, String>> {
        async move {
            // An uninstall, or an upgrade whose consent no longer writes the collection.
            let drop = match lifecycle {
                Lifecycle::Uninstall => true,
                Lifecycle::Upgrade => !permissions::writes(&grants::declared(target.manifest)),
                _ => false,
            };
            if drop {
                for delete in [DELETE_MEMBERS, DELETE_NODES] {
                    sqlx::query(delete)
                        .bind(tx.tenant().as_uuid())
                        .bind(target.module_id)
                        .execute(tx.conn())
                        .await
                        .map_err(|e| e.to_string())?;
                }
            }
            Ok(Vec::new())
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;
    use crate::contributors::permissions::{ENTITLEMENTS, NODE_ENTITLEMENTS};

    fn stored(provider: Option<&str>) -> Record {
        let mut record = Record::new();
        if let Some(provider) = provider {
            record.insert(PROVIDER.into(), json!(provider));
        }
        record
    }

    /// C3: the stamp and ownership rule. A module's create is stamped with its id; its edit or
    /// delete of its own row passes (no stamp change), of another's or of an unstamped row is
    /// refused; an edit that moves `provider` is refused; core's own writes pass unstamped; anyone
    /// else is refused.
    #[test]
    fn the_stamp_and_ownership_rule() {
        let me = Verdict::Module("acc-writer".into());
        assert_eq!(
            judge(&me, Access::Create, None, None),
            Ok(Some("acc-writer".to_owned()))
        );
        for access in [Access::Update, Access::Delete] {
            assert_eq!(judge(&me, access, Some(&stored(Some("acc-writer"))), None), Ok(None));
            assert!(judge(&me, access, Some(&stored(Some("acc-other"))), None).is_err());
            assert!(judge(&me, access, Some(&stored(None)), None).is_err());
        }
        let keeps = stored(Some("acc-writer"));
        assert_eq!(judge(&me, Access::Update, Some(&keeps), Some(&keeps)), Ok(None));
        assert!(judge(&me, Access::Update, Some(&keeps), Some(&stored(Some("acc-other")))).is_err());
        assert_eq!(
            judge(&Verdict::Core, Access::Delete, Some(&stored(None)), None),
            Ok(None)
        );
        assert_eq!(judge(&Verdict::Core, Access::Create, None, None), Ok(None));
        assert!(judge(&Verdict::Refused, Access::Create, None, None).is_err());
    }

    /// C3: an uninstall, or an upgrade whose consent holds no write on the collection, takes the
    /// write grant from a module that held it; one that never held it, or keeps a write, loses
    /// nothing.
    #[test]
    fn dropping_the_writer() {
        let writes =
            json!({"system": [], "objects": [{"collection": ENTITLEMENTS, "actions": ["read", "edit"]}], "fields": []});
        let reads = json!({"system": [], "objects": [{"collection": ENTITLEMENTS, "actions": ["read"]}], "fields": []});
        let manifest = |grants: &Value| json!({"permissions": grants});
        assert!(drops_writer(&writes, None));
        assert!(drops_writer(&writes, Some(&manifest(&reads))));
        assert!(!drops_writer(&writes, Some(&manifest(&writes))));
        assert!(!drops_writer(&reads, None));
        // Kn-dev spec p9/11 R15: a write on node-entitlements is the writer's grant too.
        let nodes =
            json!({"system": [], "objects": [{"collection": NODE_ENTITLEMENTS, "actions": ["create"]}], "fields": []});
        assert!(drops_writer(&nodes, None));
        assert!(drops_writer(&nodes, Some(&manifest(&reads))));
        assert!(!drops_writer(&reads, Some(&manifest(&reads))));
    }
}
