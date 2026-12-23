//! The `profiles` and grant hooks (spec p2/04 → Profiles, Grants), bound in `main()` by [`bind`]:
//!
//! - **Built-in profiles are the core package's** (C5, R13): an API write that changes a built-in
//!   profile's `name` or `description`, its delete, and any API write of its system grants answer
//!   `403 FORBIDDEN`. Its object and field grants are tenant rows like any other (R14). Trusted
//!   writes (package installs) pass. A system grant of a permission a module's package owns is
//!   the tenant's, on a built-in profile too (kn-dev spec p6/02 C4: a module's permission is held
//!   by no profile until an admin grants it, and an admin gives a connected app only what they
//!   hold, so the System Administrator must be able to take it).
//! - **A system grant names a grantable catalog entry** (C14): an unknown name, or a
//!   `platformOnly` one, answers `400 VALIDATION_FAILED` on `permissionName`.
//! - **One grant per profile and target** (R3–R5): [`NaturalKeyUnique`] on each grant collection.
//! - **A profile its users hold is not deleted** (R7): `409 REFERENCED_RECORD`, before anything is
//!   deleted; the database's `ON DELETE RESTRICT` backs it.
//! - **Grants go with their target** (R6, C10): a profile's, a collection's and a field's delete
//!   deletes the grants that name it first, through the pipeline, so each has its history row and
//!   its `ConfigChanged` (C12).
//! - **A service profile is its owner's** (kn-dev spec p4/02 C15, p5/08 C14): [`ServiceProfiles`]
//!   answers `403 MANAGED_BY_MODULE` (a module's) or `403 MANAGED_BY_CONNECTED_APP` (a connected
//!   app's, named `connected-app-<name>`) to every writer but its owner, a platform admin included,
//!   for the profile and its grant rows, and keeps them out of the config tree.
//! - **A signup profile stays harmless** (kn-dev spec p5/11 → The connected app): [`SignupProfiles`]
//!   answers `409 PROFILE_IN_USE` to a profile delete a connected app's `signupProfile` names, and
//!   `409 PROFILE_USED_BY_SIGNUP` to a system grant of a setup-grade permission on a profile an
//!   active `selfSignup` app signs users up with (`meta.connectedApp`, the app's name, only for a
//!   caller that reads `connected-apps`). Both are invariant checks, not caller reads: a
//!   `MANAGE_USERS` caller without `MANAGE_CONNECTED_APPS` writes grants (spec p2/24 C8) and is
//!   told only that an app uses the profile.

use std::sync::Arc;

use core_identity_data::users::PrincipalOwner;
use core_metadata::hooks::{
    DeleteGuard, HookContext, HooksBuilder, OwnershipCheck, Rows, StoredRead, Trigger, ValidatorHook,
};
use core_metadata::natural_key::{NaturalKeyUnique, UNIQUE_NATURAL_KEY};
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, FieldError, PlatformWriter, Request, WriteError};
use core_model::Collection;
use core_model::kernel::{COLLECTIONS, FIELDS, PROFILES, USERS};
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

/// The hook refusing a field grant on a collection that takes none.
pub const FIELD_GRANTS_OPEN: &str = "field-grants-open";

/// The hook name of the built-in guard.
pub const BUILT_IN: &str = "built-in-profiles";
/// The hook name of the rules of the built-in `Guest` profile (spec p2/25 C10, C12, C15).
pub const GUEST_RULES: &str = "guest-rules";
/// The hook name of the system grant validator.
pub const GRANTABLE: &str = "grantable-permission";
/// The hook name of the delete steps that remove a target's grants.
pub const GRANTS_FOLLOW: &str = "grants-follow-their-target";

/// The writer of the grants a profile's, collection's or field's delete removes: a platform
/// writer, as for a deleted collection's fields (spec p1/07 C16).
pub const GRANT_CLEANUP: Actor = Actor::Platform(PlatformWriter::GRANT_CLEANUP);
/// The one writer of a service profile and its grants (kn-dev spec p4/02 C15).
/// The service profile guard's name (kn-dev spec p4/02 C15).
pub const SERVICE_PROFILES: &str = "service-profiles";
/// The signup-profile guards' name in the binding snapshot (kn-dev spec p5/11).
pub const SIGNUP_PROFILES: &str = "signup-profiles";
/// `409`: a connected app's `signupProfile` names the profile to delete.
pub const PROFILE_IN_USE: &str = "PROFILE_IN_USE";
/// `409`: a setup-grade grant on a profile an active `selfSignup` app signs users up with.
pub const PROFILE_USED_BY_SIGNUP: &str = "PROFILE_USED_BY_SIGNUP";
/// The hook name of `assignableProfiles`' rules (kn-dev spec p9/07 R5).
pub const ASSIGNABLE_PROFILES: &str = "assignable-profiles";
/// `profiles.assignableProfiles` (kn-dev spec p9/07 R5).
pub const ASSIGNABLE_PROFILES_FIELD: &str = "assignableProfiles";
/// `400 profileNotAssignable`: a service or delegation profile is never granted (R5).
pub const PROFILE_NOT_ASSIGNABLE_FIELD: &str = "profileNotAssignable";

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
    let service = Arc::new(ServiceProfiles);
    let mut builder = builder;
    // First, so a service profile's refusal comes before any other answer.
    for collection in [PROFILES, SYSTEM_GRANTS, OBJECT_GRANTS, FIELD_GRANTS] {
        builder = builder
            .validator(collection, SERVICE_PROFILES, service.clone())
            .delete_guard(collection, SERVICE_PROFILES, service.clone())
            .ownership(collection, SERVICE_PROFILES, service.clone());
    }
    builder
        .normalize(PROFILES, ASSIGNABLE_PROFILES, Arc::new(AssignableProfiles))
        .validator(PROFILES, ASSIGNABLE_PROFILES, Arc::new(AssignableProfiles))
        .validator(PROFILES, BUILT_IN, built_in.clone())
        .delete_guard(PROFILES, BUILT_IN, built_in.clone())
        .delete_guard(PROFILES, GRANTS_FOLLOW, follow.clone())
        .validator(SYSTEM_GRANTS, BUILT_IN, built_in.clone())
        .delete_guard(SYSTEM_GRANTS, BUILT_IN, built_in)
        .validator(SYSTEM_GRANTS, GRANTABLE, Arc::new(Grantable))
        .validator(SYSTEM_GRANTS, SIGNUP_PROFILES, Arc::new(SignupProfiles))
        .delete_guard(PROFILES, SIGNUP_PROFILES, Arc::new(SignupProfiles))
        .validator(SYSTEM_GRANTS, UNIQUE_NATURAL_KEY, unique.clone())
        .validator(OBJECT_GRANTS, UNIQUE_NATURAL_KEY, unique.clone())
        .validator(OBJECT_GRANTS, GUEST_RULES, Arc::new(GuestRules))
        .validator(OBJECT_GRANTS, "owner-custodian", Arc::new(OwnerCustodian))
        .validator(USERS, GUEST_RULES, Arc::new(GuestRules))
        .validator(FIELD_GRANTS, UNIQUE_NATURAL_KEY, unique)
        .validator(FIELD_GRANTS, FIELD_GRANTS_OPEN, Arc::new(FieldGrantsOpen))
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

/// Whether a module's package owns the permission `name` in the transaction's tenant: a provenance
/// row whose package key is `module:<id>` (an installed module) or a bare id (a distribution
/// module's seed), and none of core's. A bundle's key (`<kind>:<name>`) is not a module's.
const MODULE_OWNED_PERMISSION: &str = "SELECT EXISTS (SELECT 1 FROM package_resource \
     WHERE tenant_id = $1 AND resource_type = 'permissions' AND natural_key = $2 \
     AND (package_key LIKE 'module:%' OR (package_key <> 'core' AND strpos(package_key, ':') = 0))) \
     AND NOT EXISTS (SELECT 1 FROM package_resource \
     WHERE tenant_id = $1 AND resource_type = 'permissions' AND natural_key = $2 AND package_key = 'core')";

async fn module_owned(tx: &mut Tx<'_, '_>, name: &str) -> Result<bool, WriteError> {
    if name.is_empty() {
        return Ok(false);
    }
    let tenant = tenant_of(tx)?;
    let query = sqlx::query_scalar::<_, bool>(MODULE_OWNED_PERMISSION)
        .bind(tenant)
        .bind(name);
    on_conn!(tx, |conn| query.fetch_one(conn).await).map_err(WriteError::Database)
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
                    // A module's permission is the tenant's to grant, before and after the write.
                    let names = [before, Some(record)]
                        .into_iter()
                        .flatten()
                        .map(|r| text(r, "permissionName"));
                    for name in names {
                        if !module_owned(tx, name.unwrap_or_default()).await? {
                            return Err(WriteError::Forbidden(built_in_detail(
                                text(&profile, "name").unwrap_or_default(),
                            )));
                        }
                    }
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

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        if collection.name() == PROFILES {
            // A built-in row refuses a change, and the refusal echoes its stored name.
            return ["name", "description"]
                .iter()
                .flat_map(|field| {
                    StoredRead::each(
                        &Trigger::Field((*field).to_owned()),
                        PROFILES,
                        &["isSystem", "name", field],
                    )
                })
                .collect();
        }
        // A system grant: its profile decides, the stored row's on update.
        let mut reads = StoredRead::each(&Trigger::Field("profileId".into()), PROFILES, &["isSystem", "name"]);
        reads.extend(StoredRead::each(&Trigger::AnyUpdate, PROFILES, &["isSystem", "name"]));
        reads.push(StoredRead::new(Trigger::AnyUpdate, collection.name(), "profileId"));
        reads
    }
}

/// Whether users of the transaction's tenant hold profile `$2`: an assignment at any node (kn-dev
/// spec p9/02 R6, C2: "who holds this profile" reads `org_assignment`, not the root projection).
const HELD_BY_USERS: &str = "SELECT EXISTS (SELECT 1 FROM org_assignment WHERE tenant_id = $1 AND profile_id = $2)";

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
                let id = context.pipeline.wire_id(PROFILES, id);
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

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        let mut reads = StoredRead::each(&Trigger::Delete, PROFILES, &["isSystem", "name"]);
        reads.push(if collection.name() == PROFILES {
            // R7: `HELD_BY_USERS`.
            StoredRead::new(Trigger::Delete, USERS, "profileId")
        } else {
            StoredRead::new(Trigger::Delete, collection.name(), "profileId")
        });
        reads
    }
}

/// Whether the tenant's catalog has `$2`, and whether it is `platformOnly`.
const CATALOG_ENTRY: &str = "SELECT platform_only FROM permission WHERE tenant_id = $1 AND name = $2";

/// The collection of field `$2`, in the transaction's tenant.
const FIELD_COLLECTION: &str = "SELECT c.name FROM field f \
     JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
     WHERE f.tenant_id = $1 AND f.id = $2";

/// `fieldGrantsClosed` (spec p2/24 R13): a field grant has an evaluator only where a collection is
/// read through a read scope, so a collection with `fieldGrants: false` takes none. A restriction
/// with no evaluator closes the capability, and closes it at grant time.
#[derive(Debug, Default)]
pub struct FieldGrantsOpen;

impl ValidatorHook for FieldGrantsOpen {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(field) = text(after, "fieldId").and_then(|id| Uuid::try_parse(id).ok()) else {
                return Ok(Vec::new());
            };
            let tenant = tenant_of(tx)?;
            let query = sqlx::query_scalar::<_, String>(FIELD_COLLECTION)
                .bind(tenant)
                .bind(field);
            let name = on_conn!(tx, |conn| query.fetch_optional(conn).await).map_err(WriteError::Database)?;
            let closed = name
                .as_deref()
                .and_then(|name| context.registry.get(name))
                .filter(|collection| !collection.spec.field_grants);
            Ok(closed
                .map(|collection| {
                    let message = format!("Collection '{}' takes no field grants", collection.name());
                    FieldError::new("fieldId", "fieldGrantsClosed", message)
                })
                .into_iter()
                .collect())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // A definition's flag, not a stored field value of a record.
        Vec::new()
    }
}

/// Whether profile `$2` is the tenant's built-in `Guest`.
const IS_GUEST: &str =
    "SELECT EXISTS (SELECT 1 FROM profile WHERE tenant_id = $1 AND id = $2 AND name = 'Guest' AND is_system IS TRUE)";
/// Whether collection `$2` is a system collection.
const IS_SYSTEM_COLLECTION: &str =
    "SELECT coalesce(system_collection, false) FROM collection WHERE tenant_id = $1 AND id = $2";

/// `Guest` is not a profile a person holds, and its object grants are `canRead` and `canCreate` on
/// data collections (spec p2/25 C10, C12, C15). The compiler ignores a row that skipped this.
#[derive(Debug)]
pub struct GuestRules;

impl ValidatorHook for GuestRules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let Some(profile) = id_of(after, "profileId") else {
                return Ok(Vec::new());
            };
            let tenant = tenant_of(tx)?;
            let query = sqlx::query_scalar::<_, bool>(IS_GUEST).bind(tenant).bind(profile);
            if !on_conn!(tx, |conn| query.fetch_one(conn).await).map_err(WriteError::Database)? {
                return Ok(Vec::new());
            }
            if context.collection.name() == USERS {
                let message = "Guest is not a profile a person can hold".to_owned();
                return Ok(vec![FieldError::new("profileId", VALIDATION_FAILED, message)]);
            }
            let mut errors = Vec::new();
            if let Some(collection) = id_of(after, "collectionId") {
                let query = sqlx::query_scalar::<_, bool>(IS_SYSTEM_COLLECTION)
                    .bind(tenant)
                    .bind(collection);
                let system = on_conn!(tx, |conn| query.fetch_optional(conn).await).map_err(WriteError::Database)?;
                if system == Some(true) {
                    let message = "Guest cannot be granted a system collection".to_owned();
                    errors.push(FieldError::new("collectionId", VALIDATION_FAILED, message));
                }
            }
            for field in ["canEdit", "canDelete", "ownerCustodian"] {
                if after.get(field).and_then(Value::as_bool) == Some(true) {
                    let message = format!("Guest cannot hold {field}");
                    errors.push(FieldError::new(field, VALIDATION_FAILED, message));
                }
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        let mut reads = StoredRead::each(&Trigger::Field("profileId".into()), PROFILES, &["isSystem", "name"]);
        if collection.name() != USERS {
            reads.extend(StoredRead::each(
                &Trigger::Field("collectionId".into()),
                COLLECTIONS,
                &["systemCollection"],
            ));
        }
        reads
    }
}

/// Custody is a security-administration change, limited to ALL-scoped user collections.
#[derive(Debug)]
struct OwnerCustodian;

impl ValidatorHook for OwnerCustodian {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let enabled = after.get("ownerCustodian").and_then(Value::as_bool) == Some(true);
            let previous = before.and_then(|row| row.get("ownerCustodian")).and_then(Value::as_bool) == Some(true);
            if enabled != previous
                && context.actor.is_api_caller()
                && crate::author::held(&context, tx).await?.is_some_and(|held| !held.contains("MODIFY_ALL_DATA"))
            {
                return Ok(vec![FieldError::new("ownerCustodian", VALIDATION_FAILED,
                    "Modify All Data is required to change collection custody".to_owned())]);
            }
            if !enabled { return Ok(Vec::new()); }
            let (Some(profile), Some(collection)) = (id_of(after, "profileId"), id_of(after, "collectionId")) else {
                return Ok(Vec::new());
            };
            let tenant = tenant_of(tx)?;
            let query = sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM collection c JOIN profile p ON p.tenant_id = c.tenant_id WHERE c.tenant_id = $1 AND c.id = $2 AND p.id = $3 AND NOT coalesce(c.system_collection, false) AND c.owner_scope = 'ALL' AND c.owner_field IS NOT NULL AND p.name <> 'Guest' AND NOT coalesce(p.delegation, false) AND NOT coalesce(p.service_principal, false))")
                .bind(tenant).bind(collection).bind(profile);
            let eligible = on_conn!(tx, |conn| query.fetch_one(conn).await).map_err(WriteError::Database)?;
            if !eligible || after.get("canRead").and_then(Value::as_bool) != Some(true) {
                return Ok(vec![FieldError::new("ownerCustodian", VALIDATION_FAILED,
                    "Custody requires read access to an ALL owner-scoped data collection and a regular profile".to_owned())]);
            }
            Ok(Vec::new())
        }.boxed()
    }

    fn reads(&self, _: &Collection) -> Vec<StoredRead> {
        // This invariant check reports no profile or collection data to the caller.
        Vec::new()
    }
}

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

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        // `after` holds the stored name on an update that does not send it, and the answer echoes it.
        let catalog = ["name", "platformOnly"];
        let mut reads = StoredRead::each(&Trigger::Field("permissionName".into()), "permissions", &catalog);
        reads.extend(StoredRead::each(&Trigger::AnyUpdate, "permissions", &catalog));
        reads.push(StoredRead::new(Trigger::AnyUpdate, collection.name(), "permissionName"));
        reads
    }
}

/// The first connected app (by name) whose `signupProfile` names profile `$2`.
const SIGNUP_PROFILE_OF: &str = "SELECT name FROM connected_app WHERE tenant_id = $1 AND signup_profile = $2 \
     ORDER BY name LIMIT 1";
/// The first active `selfSignup` app (by name) that signs users up with profile `$2` (its
/// `signupProfile`, or `Portal User` when it names none), when permission `$3` is setup grade.
const SIGNUP_APP_OF_GRANT: &str = "SELECT a.name FROM connected_app a JOIN profile p ON p.tenant_id = a.tenant_id \
     AND p.name = coalesce(a.signup_profile, 'Portal User') \
     WHERE a.tenant_id = $1 AND p.id = $2 AND a.active AND a.self_signup \
     AND EXISTS (SELECT 1 FROM permission m WHERE m.tenant_id = $1 AND m.name = $3 AND m.setup_grade) \
     ORDER BY a.name LIMIT 1";

/// The permission that reads `connected-apps` (kn-dev spec p5/08 C1).
const MANAGE_CONNECTED_APPS: &str = "MANAGE_CONNECTED_APPS";

/// A signup guard's `409`: `named` (the detail naming the app) and `meta.connectedApp` when the
/// caller may read `connected-apps`, else `anonymous` and no meta. The guards look the app up as
/// an invariant check (the platform's own lookup, like a reference guard's), so they declare no
/// read of `connected-apps` and never disclose its name to a caller that cannot read it.
async fn in_use(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    code: &'static str,
    app: String,
    named: String,
    anonymous: String,
) -> WriteError {
    let reads_apps = match crate::author::held(context, tx).await {
        Ok(held) => held.is_none_or(|held| held.contains(MANAGE_CONNECTED_APPS)),
        Err(error) => return error,
    };
    if reads_apps {
        WriteError::Conflict {
            code,
            detail: named,
            meta: serde_json::Map::from_iter([("connectedApp".to_owned(), Value::String(app))]),
        }
    } else {
        WriteError::Conflict {
            code,
            detail: anonymous,
            meta: serde_json::Map::new(),
        }
    }
}

/// The signup-profile guards (kn-dev spec p5/11, review finding 3), for every writer: a profile a
/// `signupProfile` names is not deleted, and a profile an active `selfSignup` app signs users up
/// with gets no setup-grade permission. The admin first points the app at another profile or turns
/// signup off.
#[derive(Debug, Default)]
pub struct SignupProfiles;

impl ValidatorHook for SignupProfiles {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let (Some(profile), Some(permission)) = (id_of(after, "profileId"), text(after, "permissionName")) else {
                return Ok(Vec::new());
            };
            let tenant = tenant_of(tx)?;
            let query = sqlx::query_scalar::<_, String>(SIGNUP_APP_OF_GRANT)
                .bind(tenant)
                .bind(profile)
                .bind(permission);
            let app = on_conn!(tx, |conn| query.fetch_optional(conn).await).map_err(WriteError::Database)?;
            match app {
                Some(app) => {
                    let named = format!(
                        "The connected app '{app}' signs users up with this profile: it cannot hold {permission}"
                    );
                    let anonymous =
                        format!("A connected app signs users up with this profile: it cannot hold {permission}");
                    Err(in_use(&context, tx, PROFILE_USED_BY_SIGNUP, app, named, anonymous).await)
                }
                None => Ok(Vec::new()),
            }
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        let mut reads = StoredRead::each(&Trigger::AnyUpdate, collection.name(), &["profileId", "permissionName"]);
        reads.extend(StoredRead::each(
            &Trigger::Field("permissionName".into()),
            "permissions",
            &["name", "setupGrade"],
        ));
        // The app lookup is an invariant check, not a caller read (see [`in_use`]).
        reads
    }
}

impl DeleteGuard for SignupProfiles {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let Some(name) = text(record, "name") else {
                return Ok(());
            };
            let tenant = tenant_of(tx)?;
            let query = sqlx::query_scalar::<_, String>(SIGNUP_PROFILE_OF)
                .bind(tenant)
                .bind(name);
            let app = on_conn!(tx, |conn| query.fetch_optional(conn).await).map_err(WriteError::Database)?;
            match app {
                Some(app) => {
                    let named = format!("The connected app '{app}' signs users up with this profile");
                    let anonymous = "A connected app signs users up with this profile".to_owned();
                    Err(in_use(&context, tx, PROFILE_IN_USE, app, named, anonymous).await)
                }
                None => Ok(()),
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // The app lookup is an invariant check, not a caller read (see [`in_use`]).
        StoredRead::each(&Trigger::Delete, PROFILES, &["name"])
    }
}

/// Whether `profile` (stored form) is a module install's service profile.
fn is_service_profile(profile: &Record) -> bool {
    profile.get("servicePrincipal").and_then(Value::as_bool) == Some(true)
}

/// A service profile and its system, object and field grant rows belong to their owner: the module
/// host (kn-dev spec p4/02 C15), or `CONNECTED_APPS` for a profile named `connected-app-<name>`
/// (spec p5/08 C14). Every other writer, a platform admin or another platform writer included, gets
/// `403 MANAGED_BY_MODULE` or `403 MANAGED_BY_CONNECTED_APP`, except that a grant whose collection or field is deleted is deleted with
/// it: by [`GRANT_CLEANUP`], or by the reference cascade (`DEFINITIONS`) that deletes a field's
/// dependants first. None of them is in the config tree: the ownership check marks them the platform's,
/// so an export leaves them out and a plan that names one refuses it.
#[derive(Debug, Default)]
pub struct ServiceProfiles;

impl ServiceProfiles {
    /// The refusal of a write of `record` (`before` on update and delete).
    async fn check(
        context: HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        before: Option<&Record>,
        record: &Record,
        deleting: bool,
    ) -> Result<(), WriteError> {
        let writer = PrincipalOwner::of_actor(context.actor);
        // The service profile the write touches, if any: its stored form on update and delete.
        let service = if context.collection.name() == PROFILES {
            [before, Some(record)]
                .into_iter()
                .flatten()
                .find(|p| is_service_profile(p))
                .cloned()
        } else {
            // The grant of a deleted collection or field: the grants' cleanup, or the reference
            // cascade's own delete of a dependant (its root passed its own guards).
            if deleting
                && (*context.actor == GRANT_CLEANUP || *context.actor == core_metadata::definitions::DEFINITIONS)
            {
                return Ok(());
            }
            // A grant's profile is immutable: the stored row's decides, a create's body's.
            match id_of(before.unwrap_or(record), "profileId") {
                Some(id) => profile(&context, tx, id).await?.filter(is_service_profile),
                None => None,
            }
        };
        let Some(service) = service else {
            return Ok(());
        };
        // Its owner by its name (kn-dev spec p5/08 C14): `connected-app-<name>` is a connected
        // app's, every other one a module install's. A profile's name is immutable to its owner.
        let name = before
            .filter(|_| context.collection.name() == PROFILES)
            .unwrap_or(&service);
        let owner = PrincipalOwner::of_profile_name(name.get("name").and_then(Value::as_str).unwrap_or_default());
        if writer != Some(owner) {
            return Err(owner.refusal());
        }
        Ok(())
    }

    fn stored_reads(collection: &Collection, trigger: &Trigger) -> Vec<StoredRead> {
        if collection.name() == PROFILES {
            return vec![
                StoredRead::new(trigger.clone(), PROFILES, "servicePrincipal"),
                StoredRead::new(trigger.clone(), PROFILES, "name"),
            ];
        }
        vec![
            StoredRead::new(trigger.clone(), collection.name(), "profileId"),
            StoredRead::new(trigger.clone(), PROFILES, "servicePrincipal"),
            StoredRead::new(trigger.clone(), PROFILES, "name"),
        ]
    }
}

impl ValidatorHook for ServiceProfiles {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            Self::check(context, tx, before, after, false).await?;
            Ok(Vec::new())
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        let mut reads = Self::stored_reads(collection, &Trigger::AnyUpdate);
        if collection.name() != PROFILES {
            // A create names its profile.
            reads.push(StoredRead::new(
                Trigger::Field("profileId".into()),
                PROFILES,
                "servicePrincipal",
            ));
            reads.push(StoredRead::new(Trigger::Field("profileId".into()), PROFILES, "name"));
        }
        reads
    }
}

impl DeleteGuard for ServiceProfiles {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move { Self::check(context, tx, Some(record), record, true).await }.boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        Self::stored_reads(collection, &Trigger::Delete)
    }
}

impl OwnershipCheck for ServiceProfiles {
    fn platform_owned(&self, record: &Record, rows: &dyn Rows) -> bool {
        if is_service_profile(record) {
            return true;
        }
        // A grant: its profile's row.
        text(record, "profileId")
            .and_then(|id| rows.get(PROFILES, id))
            .is_some_and(is_service_profile)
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
            let request = Request::platform(PlatformWriter::GRANT_CLEANUP, context.correlation_id, None);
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

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `check` always passes, and `prepare` deletes without answering the caller.
        Vec::new()
    }
}

/// Kn-dev spec p9/07 R5: `profiles.assignableProfiles` is a set of profile names, sorted and
/// deduplicated on write. An unknown name is the reference guard's (G1, through `x-kn-ref`); a
/// service or delegation profile is `400 profileNotAssignable` at its index.
pub struct AssignableProfiles;

/// The names of `value`, sorted and deduplicated; `None` when it is not an array of strings.
pub fn sorted_names(value: &Value) -> Option<Vec<Value>> {
    let items = value.as_array()?;
    let mut names: Vec<&str> = items.iter().map(Value::as_str).collect::<Option<_>>()?;
    names.sort_unstable();
    names.dedup();
    Some(names.into_iter().map(|n| Value::String(n.to_owned())).collect())
}

impl core_metadata::hooks::NormalizeHook for AssignableProfiles {
    fn normalize<'a>(
        &'a self,
        _context: HookContext<'a>,
        _before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        if let Some(value) = body.get_mut(ASSIGNABLE_PROFILES_FIELD)
            && let Some(sorted) = sorted_names(value)
        {
            *value = Value::Array(sorted);
        }
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // It rewrites the value sent and reads nothing stored.
        Vec::new()
    }
}

const NOT_ASSIGNABLE_NAMES: &str = "SELECT name FROM profile WHERE tenant_id = $1 AND name = ANY($2) \
     AND (service_principal OR delegation)";

impl ValidatorHook for AssignableProfiles {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let value = after.get(ASSIGNABLE_PROFILES_FIELD);
            if before.is_some_and(|b| b.get(ASSIGNABLE_PROFILES_FIELD) == value) {
                return Ok(Vec::new());
            }
            let names: Vec<String> = value
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            let Some(tenant) = tx.tenant() else {
                return Ok(Vec::new());
            };
            if names.is_empty() {
                return Ok(Vec::new());
            }
            let refused: Vec<String> = match tx {
                Tx::Tenant(t) => {
                    sqlx::query_scalar(NOT_ASSIGNABLE_NAMES)
                        .bind(tenant.as_uuid())
                        .bind(&names)
                        .fetch_all(t.conn())
                        .await?
                }
                Tx::PlatformFor(t, _) | Tx::Platform(t) => {
                    sqlx::query_scalar(NOT_ASSIGNABLE_NAMES)
                        .bind(tenant.as_uuid())
                        .bind(&names)
                        .fetch_all(t.conn())
                        .await?
                }
            };
            Ok(names
                .iter()
                .enumerate()
                .filter(|(_, name)| refused.contains(name))
                .map(|(i, _)| {
                    FieldError::new(
                        &format!("{ASSIGNABLE_PROFILES_FIELD}/{i}"),
                        PROFILE_NOT_ASSIGNABLE_FIELD,
                        "A service or delegation profile is never assigned",
                    )
                })
                .collect())
        }
        .boxed()
    }

    fn reads(&self, collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::AnyUpdate, collection.name(), &[ASSIGNABLE_PROFILES_FIELD])
    }
}

#[cfg(test)]
mod assignable_tests {
    use serde_json::json;

    use super::sorted_names;

    /// Kn-dev spec p9/07 R5: the list is a set of names, sorted on write.
    #[test]
    fn assignable_profiles_are_sorted_and_deduplicated() {
        assert_eq!(
            sorted_names(&json!(["b", "a", "b"])),
            Some(vec![json!("a"), json!("b")])
        );
        assert_eq!(sorted_names(&json!([])), Some(vec![]));
        assert_eq!(sorted_names(&json!(["a", 1])), None, "left to the schema");
        assert_eq!(sorted_names(&json!(null)), None);
    }
}
