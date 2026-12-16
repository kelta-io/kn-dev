//! The key hierarchy's scheduled jobs (spec p10/18 R22, R24, R25). Each runs in a tenant's
//! schedule and works that tenant's keys (the first two also the platform's, idempotently: a
//! second run of the day finds nothing to do). They never log or return a key or a value.
//!
//! - `core.protection.rewrap-keys`: R25. Every key row off the configured KEK moves to it through
//!   the provider's `rewrap`; values are never touched.
//! - `core.protection.rotate-keys`: R22. An `ACTIVE` DEK older than `protection.dek.max-age-days`,
//!   or sealed more than `protection.dek.max-seals` times, gets a new `ACTIVE` DEK (the old one
//!   `DECRYPT_ONLY`).
//! - `core.protection.rewrap-values`: R24. Every protected value and vault secret of the tenant
//!   off its owner's `ACTIVE` DEK is sealed again under it, without changing `updatedAt`, versions
//!   or events: the re-seal after a rotation.

use std::sync::Arc;

use core_catalogs::FieldTypeCatalog;
use core_jobs::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
use core_protection::{FieldKeys, Owner, PURPOSES};
use futures::future::BoxFuture;
use kn_db::Db;
use serde_json::json;

use super::Outcome;
use super::keys::{ActionError, DbDirectory};

/// R25's type.
pub const REWRAP_KEYS: &str = "core.protection.rewrap-keys";
/// R22's type.
pub const ROTATE_KEYS: &str = "core.protection.rotate-keys";
/// R24's type.
pub const REWRAP_VALUES: &str = "core.protection.rewrap-values";

/// Rows per transaction of the value re-seal.
const BATCH: i64 = 500;

fn failure(error: ActionError) -> TypeFailure {
    match error {
        ActionError::Unavailable => TypeFailure::Transient("the key service did not answer".to_owned()),
        // A refusal by the provider is final for this run: the next one tries again.
        other => TypeFailure::Failed(other.to_string()),
    }
}

/// R25.
pub struct RewrapKeys {
    directory: Arc<DbDirectory>,
}

impl RewrapKeys {
    /// The handler.
    pub fn new(directory: Arc<DbDirectory>) -> Arc<Self> {
        Arc::new(Self { directory })
    }
}

impl TypeHandler for RewrapKeys {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        Box::pin(async move {
            let mut changed = self
                .directory
                .rewrap_keys(Owner::Tenant(run.tenant.id().as_uuid()))
                .await
                .map_err(failure)?;
            changed += self.directory.rewrap_keys(Owner::Platform).await.map_err(failure)?;
            Ok(TypeOutput {
                output: json!({"changed": changed}),
                dry_run: Some(false),
            })
        })
    }
}

/// R22.
pub struct RotateKeys {
    directory: Arc<DbDirectory>,
}

impl RotateKeys {
    /// The handler.
    pub fn new(directory: Arc<DbDirectory>) -> Arc<Self> {
        Arc::new(Self { directory })
    }
}

impl TypeHandler for RotateKeys {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        Box::pin(async move {
            let mut rotated = Vec::new();
            for owner in [Owner::Tenant(run.tenant.id().as_uuid()), Owner::Platform] {
                for purpose in self.directory.rotation_due(owner).await.map_err(failure)? {
                    // Only the purposes core seals under (R5): a stray row is left alone.
                    if !PURPOSES.contains(&purpose.as_str()) {
                        continue;
                    }
                    self.directory.rotate(owner, &purpose).await.map_err(failure)?;
                    rotated.push(format!("{}:{purpose}", owner.context()));
                }
            }
            Ok(TypeOutput {
                output: json!({"rotated": rotated}),
                dry_run: Some(false),
            })
        })
    }
}

/// R24.
pub struct RewrapValues {
    db: Db,
    keys: Arc<FieldKeys>,
    catalog: FieldTypeCatalog,
}

impl RewrapValues {
    /// The handler.
    pub fn new(db: Db, keys: Arc<FieldKeys>, catalog: FieldTypeCatalog) -> Arc<Self> {
        Arc::new(Self { db, keys, catalog })
    }
}

impl TypeHandler for RewrapValues {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        Box::pin(async move {
            let tenant = run.tenant.id().as_uuid();
            let mut sink = Vec::new();
            let outcome = super::rewrap_tenant(&self.db, &self.catalog, &self.keys, tenant, BATCH, &mut sink)
                .await
                .map_err(|e| TypeFailure::Transient(e.to_string()))?;
            Ok(TypeOutput {
                output: json!({"complete": outcome == Outcome::Done}),
                dry_run: Some(false),
            })
        })
    }
}
