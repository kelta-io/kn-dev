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
use core_metadata::{Actor, FieldError, WriteError};
use core_model::Collection;
use core_outbox::Event;
use futures::future::BoxFuture;
use kn_audit::Target;
use kn_audit::details::{UserProfileChanged, UserStatusChanged};
use kn_nats::{CacheInvalidated, EventContext, event_types};
use kn_outbox::{EventScope, PartitionKey, PendingReceipt, Subject};
use serde_json::Value;
use uuid::Uuid;

use crate::USERS;

/// The error code of a write that sets or leaves `ANONYMIZED` (R18).
pub const USER_ANONYMIZED: &str = "USER_ANONYMIZED";
/// Its detail.
pub const USER_ANONYMIZED_DETAIL: &str = "An anonymized user cannot be given another status";
/// The detail of an API write to a `SERVICE` user (R21).
pub const SERVICE_USER_DETAIL: &str = "Service principals are managed by their module";
/// The detail of a user delete (C12).
pub const NO_DELETE_DETAIL: &str = "Users are deactivated, not deleted";

/// The `status` only the anonymization feature sets.
const ANONYMIZED: &str = "ANONYMIZED";
/// The `userType` of a module's service principal (Phase 4; never through the API).
const SERVICE: &str = "SERVICE";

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

/// A `SERVICE` user (imported, Phase 4) belongs to its module: only a platform writer changes it
/// (R21).
#[derive(Debug)]
pub struct ServiceUsers;

fn is_service(record: &Record) -> bool {
    text(record, "userType") == Some(SERVICE)
}

impl ValidatorHook for ServiceUsers {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        _after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        Box::pin(async move {
            if before.is_some_and(is_service) && !is_platform(context.actor) {
                return Err(WriteError::Forbidden(SERVICE_USER_DETAIL.to_owned()));
            }
            Ok(Vec::new())
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        vec![StoredRead::new(Trigger::AnyUpdate, USERS, "userType")]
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
                    if collection.spec.personal_field.is_some() {
                        store::delete_owned(tx, collection, id).await?;
                    }
                }
            }
            Ok(Vec::new())
        })
    }
}

/// Users are deactivated, never deleted through a write path; a later platform job removes rows
/// (C12).
#[derive(Debug)]
pub struct NoDelete;

impl DeleteGuard for NoDelete {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            if is_platform(context.actor) {
                return Ok(());
            }
            let detail = if is_service(record) {
                SERVICE_USER_DETAIL
            } else {
                NO_DELETE_DETAIL
            };
            Err(WriteError::Forbidden(detail.to_owned()))
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // The refusal's detail tells a `SERVICE` user from another.
        vec![StoredRead::new(Trigger::Delete, USERS, "userType")]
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
