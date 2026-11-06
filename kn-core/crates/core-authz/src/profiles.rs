//! The `profiles` and grant hooks (spec p2/04 → Profiles, Grants), bound in `main()` by [`bind`]:
//!
//! - **Built-in profiles are the core package's** (C5, R13): an API write that changes a built-in
//!   profile's `name` or `description`, its delete, and any API write of its system grants answer
//!   `403 FORBIDDEN`. Its object and field grants are tenant rows like any other (R14). Trusted
//!   writes (package installs) pass.
//! - **A system grant names a grantable catalog entry** (C14): an unknown name, or a
//!   `platformOnly` one, answers `400 VALIDATION_FAILED` on `permissionName`.
//! - **One grant per profile and target** (R3–R5): [`NaturalKeyUnique`] on each grant collection.
//! - **A profile its users hold is not deleted** (R7): `409 REFERENCED_RECORD`, before anything is
//!   deleted; the database's `ON DELETE RESTRICT` backs it.
//! - **Grants go with their target** (R6, C10): a profile's, a collection's and a field's delete
//!   deletes the grants that name it first, through the pipeline, so each has its history row and
//!   its `ConfigChanged` (C12).

use std::sync::Arc;

use core_metadata::hooks::{DeleteGuard, HookContext, HooksBuilder, ValidatorHook};
use core_metadata::natural_key::{NaturalKeyUnique, UNIQUE_NATURAL_KEY};
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, FieldError, Request, WriteError};
use core_model::kernel::{COLLECTIONS, FIELDS, PROFILES};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_outbox::PendingReceipt;
use serde_json::Value;
use uuid::Uuid;

/// The system grants.
pub const SYSTEM_GRANTS: &str = "profile-system-permissions";
/// The object grants.
pub const OBJECT_GRANTS: &str = "profile-object-permissions";
/// The field grants.
pub const FIELD_GRANTS: &str = "profile-field-permissions";

/// The hook name of the built-in guard.
pub const BUILT_IN: &str = "built-in-profiles";
/// The hook name of the system grant validator.
pub const GRANTABLE: &str = "grantable-permission";
/// The hook name of the delete steps that remove a target's grants.
pub const GRANTS_FOLLOW: &str = "grants-follow-their-target";

/// The writer of the grants a profile's, collection's or field's delete removes: a platform
/// writer, as for a deleted collection's fields (spec p1/07 C16).
pub const GRANT_CLEANUP: Actor = Actor::Platform("profile-grants");

/// The detail of the built-in guard's refusal of a change.
pub fn built_in_detail(name: &str) -> String {
    format!("Profile '{name}' is built in: its name, description and system permissions cannot be changed")
}

/// The detail of the built-in guard's refusal of a delete.
pub fn built_in_delete_detail(name: &str) -> String {
    format!("Profile '{name}' is built in and cannot be deleted")
}

/// `400 VALIDATION_FAILED` for a name not in the catalog.
pub fn unknown_permission(name: &str) -> String {
    format!("Unknown permission '{name}'")
}

/// `400 VALIDATION_FAILED` for a `platformOnly` name.
pub fn platform_only_permission(name: &str) -> String {
    format!("Permission '{name}' is held only through the platform-admin grant")
}

const VALIDATION_FAILED: &str = "VALIDATION_FAILED";
const REFERENCED_RECORD: &str = "REFERENCED_RECORD";

/// Binds the hooks of this module (after the permission hook, so a refused caller learns
/// nothing from them).
pub fn bind(builder: HooksBuilder) -> HooksBuilder {
    let built_in = Arc::new(BuiltInProfiles);
    let unique = Arc::new(NaturalKeyUnique);
    let follow = Arc::new(GrantsFollow);
    builder
        .validator(PROFILES, BUILT_IN, built_in.clone())
        .delete_guard(PROFILES, BUILT_IN, built_in.clone())
        .delete_guard(PROFILES, GRANTS_FOLLOW, follow.clone())
        .validator(SYSTEM_GRANTS, BUILT_IN, built_in.clone())
        .delete_guard(SYSTEM_GRANTS, BUILT_IN, built_in)
        .validator(SYSTEM_GRANTS, GRANTABLE, Arc::new(Grantable))
        .validator(SYSTEM_GRANTS, UNIQUE_NATURAL_KEY, unique.clone())
        .validator(OBJECT_GRANTS, UNIQUE_NATURAL_KEY, unique.clone())
        .validator(FIELD_GRANTS, UNIQUE_NATURAL_KEY, unique)
        .delete_guard(COLLECTIONS, GRANTS_FOLLOW, follow.clone())
        .delete_guard(FIELDS, GRANTS_FOLLOW, follow)
}

fn text<'r>(record: &'r Record, name: &str) -> Option<&'r str> {
    record.get(name).and_then(Value::as_str)
}

fn id_of(record: &Record, name: &str) -> Option<Uuid> {
    text(record, name).and_then(|s| Uuid::parse_str(s).ok())
}

fn is_built_in(profile: &Record) -> bool {
    profile.get("isSystem").and_then(Value::as_bool) == Some(true)
}

fn tenant_of(tx: &Tx<'_, '_>) -> Result<Uuid, WriteError> {
    tx.tenant()
        .map(|t| t.as_uuid())
        .ok_or_else(|| WriteError::Internal("a profile write runs in a tenant transaction".into()))
}

/// Runs `query` on the transaction's connection.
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

/// The profile `id`, as stored.
async fn profile(context: &HookContext<'_>, tx: &mut Tx<'_, '_>, id: Uuid) -> Result<Option<Record>, WriteError> {
    let profiles = context
        .registry
        .get(PROFILES)
        .ok_or_else(|| WriteError::Internal("no profiles collection".into()))?;
    core_metadata::store::find(tx, profiles, id, false).await
}

/// The built-in guard (C5).
#[derive(Debug, Default)]
pub struct BuiltInProfiles;

impl BuiltInProfiles {
    /// The refusal of a write of `record` (`before` on update) of the bound collection.
    async fn check(
        context: HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        before: Option<&Record>,
        record: &Record,
    ) -> Result<(), WriteError> {
        if !context.actor.is_api_caller() {
            return Ok(());
        }
        match context.collection.name() {
            PROFILES => {
                let Some(before) = before.filter(|b| is_built_in(b)) else {
                    return Ok(());
                };
                let changed = ["name", "description"]
                    .iter()
                    .any(|f| before.get(*f).unwrap_or(&Value::Null) != record.get(*f).unwrap_or(&Value::Null));
                if changed {
                    return Err(WriteError::Forbidden(built_in_detail(
                        text(before, "name").unwrap_or_default(),
                    )));
                }
                Ok(())
            }
            _ => {
                // A system grant: its profile decides (the stored row on update and delete).
                let row = before.unwrap_or(record);
                let Some(id) = id_of(row, "profileId") else {
                    return Ok(());
                };
                if let Some(profile) = profile(&context, tx, id).await?
                    && is_built_in(&profile)
                {
                    return Err(WriteError::Forbidden(built_in_detail(
                        text(&profile, "name").unwrap_or_default(),
                    )));
                }
                Ok(())
            }
        }
    }
}

impl ValidatorHook for BuiltInProfiles {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            Self::check(context, tx, before, after).await?;
            Ok(Vec::new())
        }
        .boxed()
    }
}

/// Whether users of the transaction's tenant hold profile `$2`.
const HELD_BY_USERS: &str = "SELECT EXISTS (SELECT 1 FROM platform_user WHERE tenant_id = $1 AND profile_id = $2)";

impl DeleteGuard for BuiltInProfiles {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if context.collection.name() != PROFILES {
                return Self::check(context, tx, Some(record), record).await;
            }
            if context.actor.is_api_caller() && is_built_in(record) {
                return Err(WriteError::Forbidden(built_in_delete_detail(
                    text(record, "name").unwrap_or_default(),
                )));
            }
            // R7: refused before anything is deleted.
            let id = id_of(record, "id").ok_or_else(|| WriteError::Internal("a profile without an id".into()))?;
            let tenant = tenant_of(tx)?;
            let query = sqlx::query_scalar::<_, bool>(HELD_BY_USERS).bind(tenant).bind(id);
            let held = on_conn!(tx, |conn| query.fetch_one(conn).await).map_err(WriteError::Database)?;
            if held {
                return Err(WriteError::Conflict {
                    code: REFERENCED_RECORD,
                    detail: format!(
                        "Record '{id}' in collection '{PROFILES}' is still referenced by other records and cannot be deleted"
                    ),
                    meta: serde_json::Map::new(),
                });
            }
            Ok(())
        }
        .boxed()
    }
}

/// Whether the tenant's catalog has `$2`, and whether it is `platformOnly`.
const CATALOG_ENTRY: &str = "SELECT platform_only FROM permission WHERE tenant_id = $1 AND name = $2";

/// The system grant validator (C14).
#[derive(Debug, Default)]
pub struct Grantable;

impl ValidatorHook for Grantable {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            // Packages are checked when they are built (package check 10, spec p2/04 C1).
            if !context.actor.is_api_caller() {
                return Ok(Vec::new());
            }
            let Some(name) = text(after, "permissionName") else {
                return Ok(Vec::new());
            };
            let tenant = tenant_of(tx)?;
            let query = sqlx::query_scalar::<_, bool>(CATALOG_ENTRY).bind(tenant).bind(name);
            let entry = on_conn!(tx, |conn| query.fetch_optional(conn).await).map_err(WriteError::Database)?;
            let message = match entry {
                None => unknown_permission(name),
                Some(true) => platform_only_permission(name),
                Some(false) => return Ok(Vec::new()),
            };
            Ok(vec![FieldError::new("permissionName", VALIDATION_FAILED, message)])
        }
        .boxed()
    }
}

/// The grants that name a profile, a collection or a field: `(grant collection, id)`, in
/// delete order.
const PROFILE_GRANTS: &str = "SELECT 'profile-field-permissions', id FROM profile_field_permission \
     WHERE tenant_id = $1 AND profile_id = $2 \
     UNION ALL SELECT 'profile-object-permissions', id FROM profile_object_permission \
     WHERE tenant_id = $1 AND profile_id = $2 \
     UNION ALL SELECT 'profile-system-permissions', id FROM profile_system_permission \
     WHERE tenant_id = $1 AND profile_id = $2";
const COLLECTION_GRANTS: &str = "SELECT 'profile-object-permissions', id FROM profile_object_permission \
     WHERE tenant_id = $1 AND collection_id = $2";
const FIELD_GRANTS_OF: &str = "SELECT 'profile-field-permissions', id FROM profile_field_permission \
     WHERE tenant_id = $1 AND field_id = $2";

/// The delete step that removes a target's grants (R6, C10).
#[derive(Debug, Default)]
pub struct GrantsFollow;

impl DeleteGuard for GrantsFollow {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async { Ok(()) })
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let sql = match context.collection.name() {
                PROFILES => PROFILE_GRANTS,
                COLLECTIONS => COLLECTION_GRANTS,
                _ => FIELD_GRANTS_OF,
            };
            let id = id_of(record, "id").ok_or_else(|| WriteError::Internal("a record without an id".into()))?;
            let tenant = tenant_of(tx)?;
            let query = sqlx::query_as::<_, (String, Uuid)>(sql).bind(tenant).bind(id);
            let grants = on_conn!(tx, |conn| query.fetch_all(conn).await).map_err(WriteError::Database)?;
            let request = Request {
                actor: &GRANT_CLEANUP,
                correlation_id: context.correlation_id,
                client: None,
            };
            let mut pending = Vec::new();
            for (collection, grant) in grants {
                let collection = context
                    .registry
                    .get(&collection)
                    .ok_or_else(|| WriteError::Internal(format!("no {collection} collection")))?;
                match context.pipeline.delete(tx, &request, collection, grant, true).await {
                    Ok(written) => pending.extend(written.pending),
                    // Another step of this delete removed it first.
                    Err(WriteError::NotFound) => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(pending)
        }
        .boxed()
    }
}
