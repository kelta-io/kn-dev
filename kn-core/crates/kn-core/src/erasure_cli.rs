//! `kn erasure reapply` (kn-dev spec p10/08 R40; **security path**): the restore runbook's step,
//! run **before** a restored database serves traffic.
//!
//! A backup cannot be edited, so the tombstones (`record_tombstone` rows with an `erasure_mode`) are
//! the ledger of what was erased. For each tombstone whose record exists again in the restored
//! tables, this re-applies the erasure R11 did: a `delete` tombstone deletes the row again, an
//! `anonymize` one clears the fields again (the collection's effective erasure actions now), and
//! both remove the record's history and search rows (R14). It is idempotent, prints ids never and
//! counts only, and fails (exit `1`) when a tombstone names a collection or a field that no longer
//! exists, so a restore from before a schema change is noticed. It writes through the store, under
//! one root binding per tenant labelled `kn-core:erasure_reapply` (an operator command,
//! `scans::ROOT_BINDINGS`): no hold, seal or approval is consulted, because the first erasure
//! already passed them.

use std::collections::BTreeMap;
use std::io::Write;

use clap::Subcommand;
use core_metadata::store::{self, Tx};
use core_metadata::{erasure, store::Record};
use core_model::{Collection, SystemCollectionRegistry};
use core_tenancy::registry::read_by_slug;
use kn_db::{Db, NodeBinding, TenantScope};
use kn_service::BoxError;
use serde_json::Value;
use uuid::Uuid;

/// The binding label.
pub const BINDING: &str = "kn-core:erasure_reapply";

/// `kn-core erasure …`: `DATABASE_*` only.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum ErasureCommand {
    /// Re-apply every erasure tombstone to the rows of a restored database (R40).
    Reapply {
        /// Only this tenant, by slug.
        #[arg(long)]
        tenant: Option<String>,
    },
}

const TOMBSTONES: &str = "SELECT collection, record_id, erasure_mode, erased_fields FROM record_tombstone \
     WHERE tenant_id = $1 AND erasure_mode IS NOT NULL ORDER BY collection, record_id";

/// What one tenant's pass did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Tally {
    /// Tombstones read.
    pub tombstones: u64,
    /// Rows deleted again.
    pub deleted: u64,
    /// Rows anonymized again.
    pub anonymized: u64,
    /// Tombstones whose collection or field is gone: each is a failure.
    pub problems: Vec<String>,
}

/// One tenant's tombstones re-applied in one transaction.
pub async fn reapply_tenant(
    db: &Db,
    registry: &SystemCollectionRegistry,
    scope: &TenantScope,
) -> Result<Tally, BoxError> {
    let mut tx = db.begin_tenant(scope, NodeBinding::root(BINDING)).await?;
    let mut collections: BTreeMap<String, Collection> = BTreeMap::new();
    for user in core_storage::definition::load_all(&mut tx).await? {
        if user.active
            && let Ok(collection) = user.resolve(registry)
        {
            collections.insert(user.name.clone(), collection);
        }
    }
    let rows: Vec<(String, Uuid, String, Value)> = sqlx::query_as(TOMBSTONES)
        .bind(scope.id().as_uuid())
        .fetch_all(tx.conn())
        .await?;
    let mut tally = Tally::default();
    let now = jiff::Timestamp::now().to_string();
    for (name, id, mode, fields) in rows {
        tally.tombstones += 1;
        let Some(collection) = collections.get(&name) else {
            // `users` and a collection of a platform package are not user collections: their
            // tombstones (R18) are anonymizations the identity tables replay with their own status.
            if name != core_model::kernel::USERS {
                tally.problems.push(format!("collection {name} no longer exists"));
            }
            continue;
        };
        let missing: Vec<&str> = fields
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|field| collection.field(field).is_none())
            .collect();
        if !missing.is_empty() {
            tally.problems.push(format!(
                "collection {name}: {} erased field(s) no longer exist: {}",
                missing.len(),
                missing.join(", ")
            ));
            continue;
        }
        let mut inner = Tx::Tenant(&mut tx);
        let Some(before) = store::find(&mut inner, collection, id, true).await? else {
            continue;
        };
        if mode == "delete" {
            store::delete(&mut inner, collection, id).await?;
            erasure::remove_history_and_search(&mut inner, collection, &[id], None).await?;
            tally.deleted += 1;
            continue;
        }
        let done = before
            .get(core_model::tree::ERASED_AT_FIELD)
            .is_some_and(|value| !value.is_null());
        if done {
            continue;
        }
        let erased = erasure::erased_fields(collection);
        let (keys, field_ids) = erasure::history_keys(collection, &erased);
        let body: Record = erasure::anonymize_body(collection, id, &now);
        if collection.ledger.is_some()
            && let Tx::Tenant(t) = &mut inner
        {
            t.erasure_write().await?;
        }
        erasure::remove_history_and_search(&mut inner, collection, &[id], Some((&keys, &field_ids))).await?;
        store::update(&mut inner, collection, id, &body).await?;
        tally.anonymized += 1;
    }
    if tally.problems.is_empty() {
        tx.commit().await?;
    } else {
        tx.rollback().await?;
    }
    Ok(tally)
}

/// `reapply`: every tenant, or `tenant`. `Ok(false)` when a tombstone names what no longer exists
/// or the tenant is unknown (exit `1`).
pub async fn reapply(
    db: &Db,
    registry: &SystemCollectionRegistry,
    tenant: Option<&str>,
    out: &mut dyn Write,
) -> Result<bool, BoxError> {
    let scopes: Vec<(String, TenantScope)> = match tenant {
        Some(slug) => {
            let mut lookup = db.begin_platform("erasure-reapply").await?;
            let found = read_by_slug(&mut lookup, slug).await?;
            lookup.commit().await?;
            let Some(found) = found else {
                writeln!(out, "no tenant {slug:?}")?;
                return Ok(false);
            };
            vec![(slug.to_owned(), found.scope())]
        }
        None => {
            let mut lookup = db.begin_platform("erasure-reapply").await?;
            let all = core_tenancy::registry::read_all(&mut lookup).await?;
            lookup.rollback().await?;
            all.into_iter()
                .filter(|t| t.status != kn_service::TenantStatus::Decommissioned)
                .map(|t| (t.slug.clone(), t.scope()))
                .collect()
        }
    };
    let mut ok = true;
    for (slug, scope) in scopes {
        let tally = reapply_tenant(db, registry, &scope).await?;
        for problem in &tally.problems {
            writeln!(out, "tenant {slug}: {problem}")?;
        }
        ok &= tally.problems.is_empty();
        writeln!(
            out,
            "tenant {slug}: {} tombstones, {} rows deleted again, {} anonymized again{}",
            tally.tombstones,
            tally.deleted,
            tally.anonymized,
            if tally.problems.is_empty() {
                ""
            } else {
                " (nothing written)"
            }
        )?;
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R40: the command is `erasure reapply [--tenant <slug>]`.
    #[test]
    fn reapply_takes_an_optional_tenant() {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(subcommand)]
            command: ErasureCommand,
        }
        let all = Cli::try_parse_from(["kn", "reapply"]).unwrap();
        assert_eq!(all.command, ErasureCommand::Reapply { tenant: None });
        let one = Cli::try_parse_from(["kn", "reapply", "--tenant", "acme"]).unwrap();
        assert_eq!(
            one.command,
            ErasureCommand::Reapply {
                tenant: Some("acme".to_owned())
            }
        );
    }
}
