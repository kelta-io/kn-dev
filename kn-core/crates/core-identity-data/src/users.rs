//! The `users` write rules (spec p1/06 → Users contract) as hooks, so they hold for every write
//! path: generic CRUD, atomic operations, imports, provisioning. kn-core's wiring binds them with
//! [`bind`]. The permission and grant-holder stages are core-authz's (rule 10). A user who leaves
//! `ACTIVE` loses every personal access token in the write ([`crate::pats::RevokeOnDeactivation`],
//! spec p2/01 C7).

use std::sync::Arc;

use core_metadata::audit;
use core_metadata::hooks::{
    DeleteGuard, EffectHook, HookContext, HooksBuilder, NormalizeHook, StoredRead, Trigger, ValidatorHook,
};
use core_metadata::messages::render;
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Actor, FieldError, PlatformWriter, WriteError};
use core_model::Collection;
use core_outbox::Event;
use futures::future::BoxFuture;
use kn_audit::Target;
use kn_audit::details::{UserProfileChanged, UserStatusChanged};
use kn_nats::{CacheInvalidated, EventContext, event_types};
use kn_outbox::{EventScope, PartitionKey, PendingReceipt, Subject};
use serde_json::Value;
use unicode_general_category::{GeneralCategory, get_general_category};
use uuid::Uuid;

use crate::USERS;

/// The error code of a write that sets or leaves `ANONYMIZED` (R18).
pub const USER_ANONYMIZED: &str = "USER_ANONYMIZED";
/// Its detail.
pub const USER_ANONYMIZED_DETAIL: &str = "An anonymized user cannot be given another status";
/// The code of a write of a module install's service principal, its service profile or that
/// profile's grants by any writer but the module host (kn-dev spec p4/02 C14, C15).
pub const MANAGED_BY_MODULE: &str = "MANAGED_BY_MODULE";
/// Its detail (R21).
pub const SERVICE_USER_DETAIL: &str = "Service principals are managed by their module";
/// The longest `displayName` of a service principal, in characters (kn-dev spec p4/02 C14).
pub const SERVICE_DISPLAY_NAME_MAX: usize = 80;
/// The detail of a user delete (C12).
pub const NO_DELETE_DETAIL: &str = "Users are deactivated, not deleted";

/// The `status` only the anonymization feature sets.
pub const ANONYMIZED: &str = "ANONYMIZED";
/// The `userType` of a module's service principal (kn-dev spec p4/02 C14; never through the API).
pub const SERVICE: &str = "SERVICE";
/// The `userType` values the API accepts: `SERVICE` is the module host's (spec p1/06 R21).
const API_USER_TYPES: &str = "INTERNAL, PORTAL";

/// The `403` [`MANAGED_BY_MODULE`] refusal.
pub fn managed_by_module() -> WriteError {
    WriteError::Refused {
        code: MANAGED_BY_MODULE,
        detail: SERVICE_USER_DETAIL.to_owned(),
    }
}

/// The code of a write of a connected app's service principal, its profile or that profile's
/// grants by any writer but the connected apps writer (kn-dev spec p5/08 C14).
pub const MANAGED_BY_CONNECTED_APP: &str = "MANAGED_BY_CONNECTED_APP";
/// Its detail.
pub const CONNECTED_APP_USER_DETAIL: &str = "Service principals are managed by their connected app";
/// The name prefix of a connected app's service profile (`connected-app-<app id>`). Only the
/// connected apps writer creates a service profile, so the prefix names its owner.
pub const CONNECTED_APP_PROFILE_PREFIX: &str = "connected-app-";

/// The `403` [`MANAGED_BY_CONNECTED_APP`] refusal.
pub fn managed_by_connected_app() -> WriteError {
    WriteError::Refused {
        code: MANAGED_BY_CONNECTED_APP,
        detail: CONNECTED_APP_USER_DETAIL.to_owned(),
    }
}

/// Who owns a service principal (kn-dev spec p4/02 C14, amended by p5/08 C14): each writer writes
/// only its own principals' rows and profiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrincipalOwner {
    /// A module install's: written by `MODULE_HOST`.
    Module,
    /// A connected app's: written by `CONNECTED_APPS`.
    ConnectedApp,
}

impl PrincipalOwner {
    /// The owner of the service profile named `name`.
    pub fn of_profile_name(name: &str) -> Self {
        if name.starts_with(CONNECTED_APP_PROFILE_PREFIX) {
            Self::ConnectedApp
        } else {
            Self::Module
        }
    }

    /// The owner `actor` writes for, if it is a principal writer.
    pub fn of_actor(actor: &Actor) -> Option<Self> {
        match *actor {
            Actor::Platform(writer) if writer == PlatformWriter::MODULE_HOST => Some(Self::Module),
            Actor::Platform(writer) if writer == PlatformWriter::CONNECTED_APPS => Some(Self::ConnectedApp),
            _ => None,
        }
    }

    /// The refusal of a write by anyone else.
    pub fn refusal(self) -> WriteError {
        match self {
            Self::Module => managed_by_module(),
            Self::ConnectedApp => managed_by_connected_app(),
        }
    }
}

/// A module-given name as a service principal's `displayName` (kn-dev spec p4/02 C14): control
/// and format characters (Unicode `Cc`, `Cf`) removed, trimmed, cut to
/// [`SERVICE_DISPLAY_NAME_MAX`] characters. Empty when nothing is left.
pub fn service_display_name(name: &str) -> String {
    let kept: String = name
        .chars()
        .filter(|c| {
            !matches!(
                get_general_category(*c),
                GeneralCategory::Control | GeneralCategory::Format
            )
        })
        .collect();
    let cut: String = kept.trim().chars().take(SERVICE_DISPLAY_NAME_MAX).collect();
    cut.trim_end().to_owned()
}

/// The fields a principal depends on: a change to one enqueues `kn.inval.principal.<userId>`
/// (C16).
pub const PRINCIPAL_FIELDS: [&str; 5] = ["status", "profileId", "userType", "email", "username"];

/// The cache name of the principal invalidation (`kn.inval.principal.<userId>`, spec p1/06 Q5).
pub const PRINCIPAL_CACHE: &str = "principal";

/// Binds every `users` rule of this crate, in stage order.
pub fn bind(builder: HooksBuilder) -> HooksBuilder {
    builder
        .normalize(USERS, "login-names", Arc::new(LoginNames))
        .validator(USERS, "login-names-unique", Arc::new(LoginNames))
        .validator(USERS, "anonymized-status", Arc::new(AnonymizedStatus))
        .validator(USERS, "service-users", Arc::new(ServiceUsers))
        .effect(USERS, "principal-inval", Arc::new(PrincipalInval))
        .effect(USERS, "audit-changes", Arc::new(AuditChanges))
        .effect(USERS, "pat-revoke", Arc::new(crate::pats::RevokeOnDeactivation))
        .effect(USERS, "personal-rows", Arc::new(PersonalRows))
        .delete_guard(USERS, "no-delete", Arc::new(NoDelete))
}

/// Records a change of `profileId` or `status` (spec p2/11 → The audit entries), in the write's
/// transaction, so every write path does: the API, a bundle apply, a deactivation by a sweep. A
/// created user records nothing: nothing changed.
#[derive(Debug)]
pub struct AuditChanges;

const PROFILE_NAME: &str = "SELECT name FROM profile WHERE tenant_id = $1 AND id = $2";

async fn profile_name(tx: &mut Tx<'_, '_>, tenant: Uuid, record: &Record) -> Result<Option<String>, WriteError> {
    let Some(id) = text(record, "profileId").and_then(|id| Uuid::parse_str(id).ok()) else {
        return Ok(None);
    };
    let query = sqlx::query_scalar::<_, String>(PROFILE_NAME).bind(tenant).bind(id);
    Ok(match tx {
        Tx::Tenant(tx) => query.fetch_optional(tx.conn()).await?,
        Tx::PlatformFor(tx, _) | Tx::Platform(tx) => query.fetch_optional(tx.conn()).await?,
    })
}

impl EffectHook for AuditChanges {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        Box::pin(async move {
            let Some(previous) = previous else {
                return Ok(Vec::new());
            };
            let profile_changed = previous.get("profileId") != stored.get("profileId");
            let status_changed = previous.get("status") != stored.get("status");
            if !profile_changed && !status_changed {
                return Ok(Vec::new());
            }
            let id = text(stored, "id")
                .and_then(|id| Uuid::parse_str(id).ok())
                .ok_or_else(|| WriteError::Internal("a user without an id".into()))?;
            let tenant = tx
                .tenant()
                .ok_or_else(|| WriteError::Internal("users needs a tenant transaction".into()))?;
            let queue = audit::queue(&context)?;
            let event = |name: &str| {
                audit::builder(name, context.actor, context.correlation_id, context.client)
                    .user(Some(id))
                    .target(Some(Target::new("user", id.to_string(), None)))
            };
            let mut pending = Vec::new();
            if profile_changed {
                let details = UserProfileChanged {
                    from: profile_name(tx, tenant.as_uuid(), previous).await?,
                    to: profile_name(tx, tenant.as_uuid(), stored).await?,
                };
                let built = event("user.profile-changed").details(&details).build();
                pending.push(audit::record(queue, tx, built.map_err(audit::refused)?).await?);
            }
            if status_changed {
                let details = UserStatusChanged {
                    from: text(previous, "status").unwrap_or_default().to_owned(),
                    to: text(stored, "status").unwrap_or_default().to_owned(),
                };
                let built = event("user.status-changed").details(&details).build();
                pending.push(audit::record(queue, tx, built.map_err(audit::refused)?).await?);
            }
            Ok(pending)
        })
    }
}

/// A platform writer (`migrate`, a package install, the converter, login recording): the only
/// actor these rules admit where they refuse a caller.
fn is_platform(actor: &Actor) -> bool {
    matches!(actor, Actor::Platform(_))
}

fn text<'r>(record: &'r Record, name: &str) -> Option<&'r str> {
    record.get(name).and_then(Value::as_str)
}

/// Whether `name` is set by this write: on create, present and not null; on update, different.
fn written(before: Option<&Record>, after: &Record, name: &str) -> bool {
    match before {
        None => after.get(name).is_some_and(|v| !v.is_null()),
        Some(before) => before.get(name) != after.get(name),
    }
}

/// The email is trimmed and lower-cased, the username trimmed, a blank username none (R12, C14).
/// Then a login name resolves to at most one user: usernames are unique ignoring case, and no
/// username equals another user's email, ignoring case, nor the reverse (C14, finding 19).
#[derive(Debug)]
pub struct LoginNames;

impl NormalizeHook for LoginNames {
    fn normalize<'a>(
        &'a self,
        _context: HookContext<'a>,
        _before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        if let Some(Value::String(email)) = body.get_mut("email") {
            *email = email.trim().to_lowercase();
        }
        if let Some(Value::String(username)) = body.get("username") {
            let trimmed = username.trim().to_owned();
            body.insert(
                "username".into(),
                if trimmed.is_empty() {
                    Value::Null
                } else {
                    Value::String(trimmed)
                },
            );
        }
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Rewrites the sent values only.
        Vec::new()
    }
}

/// Another user of the tenant whose username equals `$2` ignoring case, or whose email equals
/// it lower-cased.
const USERNAME_TAKEN: &str = "SELECT EXISTS (SELECT 1 FROM platform_user \
     WHERE tenant_id = $1 AND (lower(username) = lower($2) OR email = lower($2)) \
     AND ($3::uuid IS NULL OR id <> $3))";

/// Another user of the tenant whose username equals `$2` (a stored, lower-cased email) ignoring
/// case.
const EMAIL_TAKEN_AS_USERNAME: &str = "SELECT EXISTS (SELECT 1 FROM platform_user \
     WHERE tenant_id = $1 AND lower(username) = $2 AND ($3::uuid IS NULL OR id <> $3))";

/// Whether `sql` finds another user holding `value`, in the write's tenant.
async fn taken(tx: &mut Tx<'_, '_>, sql: &'static str, value: &str, except: Option<Uuid>) -> Result<bool, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("users needs a tenant transaction".into()))?;
    let query = sqlx::query_scalar::<_, bool>(sql)
        .bind(tenant.as_uuid())
        .bind(value)
        .bind(except);
    Ok(match tx {
        Tx::Tenant(t) => query.fetch_one(t.conn()).await?,
        Tx::PlatformFor(p, _) | Tx::Platform(p) => query.fetch_one(p.conn()).await?,
    })
}

fn id_of(record: Option<&Record>) -> Option<Uuid> {
    record.and_then(|r| text(r, "id")).and_then(|s| Uuid::parse_str(s).ok())
}

impl ValidatorHook for LoginNames {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        Box::pin(async move {
            let except = id_of(before);
            let mut errors = Vec::new();
            if written(before, after, "username")
                && let Some(username) = text(after, "username")
                && taken(tx, USERNAME_TAKEN, username, except).await?
            {
                errors.push(FieldError::new("username", "unique", render("unique", &[])));
            }
            if written(before, after, "email")
                && let Some(email) = text(after, "email")
                && taken(tx, EMAIL_TAKEN_AS_USERNAME, email, except).await?
            {
                errors.push(FieldError::new("email", "unique", render("unique", &[])));
            }
            Ok(errors)
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `written` compares each with its stored value; `USERNAME_TAKEN` and
        // `EMAIL_TAKEN_AS_USERNAME` test the other users' usernames and emails.
        let fields = ["username", "email"];
        let mut reads = StoredRead::each(&Trigger::Field("username".into()), USERS, &fields);
        reads.extend(StoredRead::each(&Trigger::Field("email".into()), USERS, &fields));
        reads
    }
}

/// `ANONYMIZED` is set only by the anonymization feature (a platform writer): a caller that
/// writes it, moves an anonymized user to another status or gives it an email gets `409`
/// [`USER_ANONYMIZED`] (R18).
#[derive(Debug)]
pub struct AnonymizedStatus;

impl ValidatorHook for AnonymizedStatus {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        Box::pin(async move {
            if is_platform(context.actor) {
                return Ok(Vec::new());
            }
            let was = before.and_then(|b| text(b, "status")) == Some(ANONYMIZED);
            let is = text(after, "status") == Some(ANONYMIZED);
            let refused = if was {
                !is || written(before, after, "email")
            } else {
                is
            };
            if refused {
                return Err(WriteError::Conflict {
                    code: USER_ANONYMIZED,
                    detail: USER_ANONYMIZED_DETAIL.to_owned(),
                    meta: serde_json::Map::new(),
                });
            }
            Ok(Vec::new())
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        vec![
            StoredRead::new(Trigger::AnyUpdate, USERS, "status"),
            StoredRead::new(Trigger::Field("email".into()), USERS, "email"),
        ]
    }
}

/// A `SERVICE` user is a module install's or a connected app's service principal (kn-dev spec
/// p4/02 C14, C15; p5/08 C14): only its owner's writer writes one (`MODULE_HOST` a module's,
/// `CONNECTED_APPS` an app's, [`PrincipalOwner`]), it has no email and no username, and it holds only a service
/// profile, which no other user holds. Every other writer gets `403` [`MANAGED_BY_MODULE`] (or
/// [`MANAGED_BY_CONNECTED_APP`] for an app's principal) for a
/// write of a `SERVICE` row or a service profile assignment, and `400` `enum` for a create that
/// names `SERVICE` (the API's list is `INTERNAL`, `PORTAL`). Every other row needs an email, but an
/// `ANONYMIZED` one, whose email is erased.
#[derive(Debug)]
pub struct ServiceUsers;

fn is_service(record: &Record) -> bool {
    text(record, "userType") == Some(SERVICE)
}

/// Whether profile `$2` of the tenant is a service profile, whether it is a delegation profile
/// (kn-dev spec p5/01 C6), and its name (its owner, kn-dev spec p5/08 C14).
const SERVICE_PROFILE: &str =
    "SELECT service_principal, delegation, name FROM profile WHERE tenant_id = $1 AND id = $2";

/// A profile as the service rules read it.
#[derive(Debug, Default)]
pub struct ProfileFacts {
    /// A service principal's profile.
    pub service: bool,
    /// A delegation profile (kn-dev spec p5/01 C6), held by nobody.
    pub delegation: bool,
    /// A service profile's owner.
    pub owner: Option<PrincipalOwner>,
}

/// The service facts of profile `profile` of the transaction's tenant (default when missing).
pub async fn service_profile(tx: &mut Tx<'_, '_>, profile: Uuid) -> Result<ProfileFacts, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("users needs a tenant transaction".into()))?;
    let query = sqlx::query_as::<_, (bool, bool, String)>(SERVICE_PROFILE)
        .bind(tenant.as_uuid())
        .bind(profile);
    let found = match tx {
        Tx::Tenant(t) => query.fetch_optional(t.conn()).await?,
        Tx::PlatformFor(p, _) | Tx::Platform(p) => query.fetch_optional(p.conn()).await?,
    };
    Ok(
        found.map_or_else(ProfileFacts::default, |(service, delegation, name)| ProfileFacts {
            service,
            delegation,
            owner: service.then(|| PrincipalOwner::of_profile_name(&name)),
        }),
    )
}

/// The owner of the stored `SERVICE` row `user`: its profile's. A row whose profile is gone is a
/// module's (the older rule).
async fn owner_of(tx: &mut Tx<'_, '_>, user: &Record) -> Result<PrincipalOwner, WriteError> {
    let profile = text(user, "profileId").and_then(|id| Uuid::parse_str(id).ok());
    let facts = match profile {
        Some(profile) => service_profile(tx, profile).await?,
        None => ProfileFacts::default(),
    };
    Ok(facts.owner.unwrap_or(PrincipalOwner::Module))
}

impl ValidatorHook for ServiceUsers {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        Box::pin(async move {
            let writer = PrincipalOwner::of_actor(context.actor);
            let service = is_service(after);
            if let Some(before) = before.filter(|b| is_service(b)) {
                // Kn-dev spec p5/08 C14: each writer writes only its own principals.
                let owner = owner_of(tx, before).await?;
                if writer != Some(owner) {
                    return Err(owner.refusal());
                }
            }
            if writer.is_none() && service {
                let values = [("values", API_USER_TYPES)];
                return Ok(vec![FieldError::new("userType", "enum", render("enum", &values))]);
            }
            let mut errors = Vec::new();
            if service {
                for name in ["email", "username"] {
                    if after.get(name).is_some_and(|v| !v.is_null()) {
                        let message = format!("A service principal has no {name}");
                        errors.push(FieldError::new(name, "VALIDATION_FAILED", message));
                    }
                }
            } else if after.get("email").is_none_or(Value::is_null) && text(after, "status") != Some(ANONYMIZED) {
                // An anonymized user's email is erased (R18; kn-dev spec p5/11's cleanup).
                errors.push(FieldError::new("email", "nullable", render("nullable", &[])));
            }
            if before.is_none() || written(before, after, "profileId") {
                let profile = text(after, "profileId").and_then(|id| Uuid::parse_str(id).ok());
                let facts = match profile {
                    Some(profile) => service_profile(tx, profile).await?,
                    None => ProfileFacts::default(),
                };
                let held = facts.service;
                // Kn-dev spec p5/01 C6: a delegation profile is held by no user, a principal
                // included.
                if facts.delegation {
                    let message = "A delegation profile is held by no user".to_owned();
                    return Ok(vec![FieldError::new("profileId", "VALIDATION_FAILED", message)]);
                }
                if let Some(owner) = facts.owner
                    && (!service || writer != Some(owner))
                {
                    return Err(owner.refusal());
                }
                if service && !held {
                    let message = "A service principal holds its own service profile".to_owned();
                    errors.push(FieldError::new("profileId", "VALIDATION_FAILED", message));
                }
            }
            Ok(errors)
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // The stored kind decides an update; a profile change reads the profile's flag.
        let mut reads = vec![StoredRead::new(Trigger::AnyUpdate, USERS, "userType")];
        // Kn-dev spec p5/08 C14: a stored `SERVICE` row's owner is its profile's name.
        reads.push(StoredRead::new(Trigger::AnyUpdate, USERS, "profileId"));
        reads.extend(StoredRead::each(
            &Trigger::AnyUpdate,
            core_model::kernel::PROFILES,
            &["name"],
        ));
        // An anonymized row needs no email: its stored status decides an update without one.
        reads.push(StoredRead::new(Trigger::AnyUpdate, USERS, "status"));
        reads.extend(StoredRead::each(
            &Trigger::Field("profileId".into()),
            core_model::kernel::PROFILES,
            &["servicePrincipal", "delegation", "name"],
        ));
        reads
    }
}

/// A move to `ANONYMIZED` deletes the user's personal rows in the same transaction (spec p2/22
/// P8): a saved filter can hold personal data. Deleting a user cascades in the database.
#[derive(Debug)]
pub struct PersonalRows;

impl EffectHook for PersonalRows {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        Box::pin(async move {
            let was = previous.and_then(|b| text(b, "status")) == Some(ANONYMIZED);
            let id = text(stored, "id").and_then(|id| Uuid::parse_str(id).ok());
            if let Some(id) = id.filter(|_| !was && text(stored, "status") == Some(ANONYMIZED)) {
                for collection in context.registry.collections() {
                    // Kn-dev spec p11/02 R16: a share belongs to what it shares, whose own rules say what
                    // stays when its owner leaves.
                    if collection.spec.personal_field.is_some() && collection.shares_of.is_none() {
                        store::delete_owned(tx, collection, id).await?;
                    }
                }
                // Kn-dev spec p5/07: an anonymized user's provisioning receipts go with it, so a
                // later sign-in of that identity is a new user, not this one.
                delete_receipts(tx, id).await?;
                // Kn-dev spec p11/03 R27, R37: what they asked about data, and the summaries they read.
                delete_report_texts(tx, id).await?;
            }
            Ok(Vec::new())
        })
    }
}

const DELETE_RECEIPTS: &str = "DELETE FROM federated_user_receipt WHERE tenant_id = $1 AND user_id = $2";

/// Deletes `user`'s `federated_user_receipt` rows (kn-dev spec p5/07 → The receipt).
async fn delete_receipts(tx: &mut Tx<'_, '_>, user: Uuid) -> Result<(), WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(());
    };
    let query = sqlx::query(DELETE_RECEIPTS).bind(tenant.as_uuid()).bind(user);
    match tx {
        Tx::Tenant(tx) => query.execute(tx.conn()).await?,
        Tx::PlatformFor(tx, _) | Tx::Platform(tx) => query.execute(tx.conn()).await?,
    };
    Ok(())
}

const DELETE_REPORT_TEXTS: [&str; 10] = [
    "DELETE FROM report_draft WHERE tenant_id = $1 AND user_id = $2",
    "DELETE FROM report_summary WHERE tenant_id = $1 AND user_id = $2",
    "DELETE FROM report_file WHERE tenant_id = $1 AND user_id = $2",
    // What they sent goes with its runs; what others sent them keeps only that it did.
    "DELETE FROM report_schedule WHERE tenant_id = $1 AND owner_id = $2",
    // A test's, and what a flow sent as them (kn-dev spec p11/07 R17), hang on no schedule.
    "DELETE FROM report_schedule_run WHERE tenant_id = $1 AND owner_id = $2",
    "DELETE FROM report_schedule_gone WHERE tenant_id = $1 AND owner_id = $2",
    "DELETE FROM report_schedule_recipient WHERE tenant_id = $1 AND user_id = $2",
    "DELETE FROM report_delivery_part p WHERE p.tenant_id = $1 AND EXISTS \
     (SELECT 1 FROM report_delivery d WHERE d.tenant_id = $1 AND d.id = p.delivery_id AND d.user_id = $2)",
    "DELETE FROM report_condition_state WHERE tenant_id = $1 AND user_id = $2",
    "DELETE FROM report_delivery_stop WHERE tenant_id = $1 AND (user_id = $2 OR owner_id = $2)",
];

/// Deletes `user`'s drafts, summaries, files and schedules of reports (kn-dev specs p11/03 R27, R37;
/// p11/05 R15; p11/06 R33), and what flows sent as them.
async fn delete_report_texts(tx: &mut Tx<'_, '_>, user: Uuid) -> Result<(), WriteError> {
    let Some(tenant) = tx.tenant() else {
        return Ok(());
    };
    for sql in DELETE_REPORT_TEXTS {
        let query = sqlx::query(sql).bind(tenant.as_uuid()).bind(user);
        match tx {
            Tx::Tenant(tx) => query.execute(tx.conn()).await?,
            Tx::PlatformFor(tx, _) | Tx::Platform(tx) => query.execute(tx.conn()).await?,
        };
    }
    Ok(())
}

/// Users are deactivated, never deleted through a write path; a later platform job removes rows
/// (C12).
#[derive(Debug)]
pub struct NoDelete;

impl DeleteGuard for NoDelete {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            if is_service(record) {
                // A principal is never deleted through a write path, by its owner either (kn-dev
                // spec p4/02 C16); the refusal names its owner (kn-dev spec p5/08 C14).
                return Err(owner_of(tx, record).await?.refusal());
            }
            if is_platform(context.actor) {
                return Ok(());
            }
            Err(WriteError::Forbidden(NO_DELETE_DETAIL.to_owned()))
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // The refusal's detail tells a `SERVICE` user from another, and a `SERVICE` row's owner
        // is its profile's name (kn-dev spec p5/08 C14).
        let mut reads = vec![
            StoredRead::new(Trigger::Delete, USERS, "userType"),
            StoredRead::new(Trigger::Delete, USERS, "profileId"),
        ];
        reads.extend(StoredRead::each(
            &Trigger::Delete,
            core_model::kernel::PROFILES,
            &["name"],
        ));
        reads
    }
}

/// A committed change to a field the principal depends on enqueues, in the write's transaction,
/// the tenant `inval` event `kn.inval.principal.<userId>` (C16, spec p1/05 C21): kn-edge drops its
/// cached principal, kn-identity ends the sessions of a user that left `ACTIVE`.
#[derive(Debug)]
pub struct PrincipalInval;

/// The `kn.inval.principal.<userId>` event of `user`.
pub fn principal_inval(user: Uuid) -> Result<Event<CacheInvalidated>, WriteError> {
    let key = user.to_string();
    Ok(Event {
        subject: Subject::new(format!("kn.inval.{PRINCIPAL_CACHE}.{key}"))
            .map_err(|e| WriteError::Internal(e.to_string()))?,
        key: PartitionKey::new([PRINCIPAL_CACHE, key.as_str()]),
        event_type: event_types::CACHE_INVALIDATED,
        org_node: None,
        payload: CacheInvalidated {
            cache: PRINCIPAL_CACHE.to_owned(),
            key,
        },
    })
}

impl EffectHook for PrincipalInval {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        Box::pin(async move {
            // A new user has no principal anyone cached.
            let Some(previous) = previous else {
                return Ok(Vec::new());
            };
            if !PRINCIPAL_FIELDS.iter().any(|f| previous.get(*f) != stored.get(*f)) {
                return Ok(Vec::new());
            }
            let user = id_of(Some(stored)).ok_or_else(|| WriteError::Internal("a user without an id".into()))?;
            let tenant = tx
                .tenant()
                .ok_or_else(|| WriteError::Internal("users needs a tenant transaction".into()))?;
            let event = principal_inval(user)?;
            let events = EventContext {
                correlation_id: None,
                user_id: context.actor.stamp(tenant),
                org_node: None,
            };
            let pending = match tx {
                Tx::Tenant(t) => context.emitter.emit(t, &events, event).await?,
                Tx::PlatformFor(p, _) | Tx::Platform(p) => {
                    context
                        .emitter
                        .emit_platform(p, EventScope::Tenant(tenant), &events, event)
                        .await?
                }
            };
            Ok(vec![pending])
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kn-dev spec p4/02 C14: a module-given name loses its control and format characters, is
    /// trimmed and is cut to 80 characters.
    #[test]
    fn display_name_is_cut_and_cleaned() {
        assert_eq!(
            service_display_name("  Billing\u{0007} sync\u{200B}\n "),
            "Billing sync"
        );
        assert_eq!(service_display_name("\u{202E}evil\u{202C}"), "evil");
        assert_eq!(service_display_name("\u{0000}\u{FEFF} \t"), "");
        let long = "é".repeat(SERVICE_DISPLAY_NAME_MAX + 5);
        let cut = service_display_name(&long);
        assert_eq!(cut.chars().count(), SERVICE_DISPLAY_NAME_MAX);
        assert!(long.starts_with(&cut));
        // A cut that ends on a space leaves no trailing space.
        let spaced = format!("{} tail", "a".repeat(SERVICE_DISPLAY_NAME_MAX - 1));
        assert_eq!(service_display_name(&spaced), "a".repeat(SERVICE_DISPLAY_NAME_MAX - 1));
        // Letters, marks and symbols of every script are kept.
        assert_eq!(service_display_name("Modul Ünïcode 日本 ✓"), "Modul Ünïcode 日本 ✓");
    }
}
