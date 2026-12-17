//! The `users` grant-holder stage (spec p1/06 → Users contract; C23, findings 1 and 7). It runs
//! in the write pipeline's stage 1a, after the row lock and `If-Match` and before any value is
//! coerced or checked, for every write path, atomic operations and import included.
//!
//! The users permission (spec p1/06 R15, C19) is data since spec p1/08 (Q9, C34): the `users`
//! collection's `readPermission` (`VIEW_ALL_DATA`, `MODIFY_ALL_DATA`, `MANAGE_USERS`) and
//! `writePermission` (`MANAGE_USERS`, `MODIFY_ALL_DATA`), checked by
//! [`crate::records::CollectionPermission`] on every write and by the record routes' gate before
//! the body is read.
//!
//! [`GrantHolders`]: a change to a principal field of a user who holds a grant not revoked needs
//! a platform admin (`403`); a change that moves a holder out of `ACTIVE` keeps one effective
//! grant (`409` `LAST_PLATFORM_ADMIN`).

use std::sync::Arc;

use core_identity_data::users::PRINCIPAL_FIELDS;
use core_metadata::hooks::{Access, AccessHook, HookContext, HooksBuilder, StoredRead, Trigger};
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, PlatformWriter, WriteError};
use core_model::Collection;
use core_model::kernel::USERS;
use futures::future::BoxFuture;
use serde_json::Value;
use uuid::Uuid;

use crate::grant::{self, Grants};

/// Name of the grant-holder stage.
pub const GRANT_HOLDERS: &str = "grant-holders";

/// The detail of a refused change to a grant holder.
pub const GRANT_HOLDER_DETAIL: &str = "Platform admins are managed by platform admins";

/// The `org-assignments` collection (kn-dev spec p9/02).
pub const ORG_ASSIGNMENTS: &str = "org-assignments";

/// Binds the grant-holder stage to `users` and to `org-assignments` (kn-dev spec p9/02 R8).
pub fn bind(builder: HooksBuilder, _grants: &Grants) -> HooksBuilder {
    builder.access(USERS, GRANT_HOLDERS, Arc::new(GrantHolders)).access(
        ORG_ASSIGNMENTS,
        GRANT_HOLDERS,
        Arc::new(RootAssignmentHolders),
    )
}

/// Kn-dev spec p9/02 R8, spec p1/06 C23 on a root assignment: only a platform admin creates,
/// changes or removes the root assignment of a user who holds a platform-admin grant (`403`).
/// The record routes prepare an `org-assignments` write as a profile write (the admin lock, the
/// grantees, the commit's `LAST_PLATFORM_ADMIN` count over the root projection), so this hook
/// only decides who may write. A non-root assignment never counts.
#[derive(Debug)]
pub struct RootAssignmentHolders;

fn uuid_of(record: Option<&Record>, name: &str) -> Option<Uuid> {
    record?.get(name)?.as_str().and_then(|s| Uuid::parse_str(s).ok())
}

impl AccessHook for RootAssignmentHolders {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _access: Access,
        stored: Option<&'a Record>,
        body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            let Some(tenant) = tx.tenant() else {
                return Ok(());
            };
            let node = uuid_of(stored, "orgNode").or_else(|| uuid_of(body, "orgNode"));
            if node != Some(tenant.as_uuid()) {
                return Ok(());
            }
            let Some(user) = uuid_of(stored, "user").or_else(|| uuid_of(body, "user")) else {
                return Ok(());
            };
            match tx {
                Tx::Tenant(_) => {
                    let Some(evidence) = context.user_authorization else {
                        // A trusted tenant writer (a users write's own root assignment, the
                        // module host, a connected app's principal) runs its own guards.
                        return Ok(());
                    };
                    let Some(plan) = crate::records::user_write_plan(evidence) else {
                        return Err(WriteError::Internal("assignment security plan unavailable".into()));
                    };
                    if plan.grantees.contains(&user) && !evidence.platform_admin() {
                        return Err(forbidden(GRANT_HOLDER_DETAIL));
                    }
                }
                Tx::PlatformFor(t, _) | Tx::Platform(t) => {
                    if matches!(context.actor, Actor::Platform(_) | Actor::PlatformAdmin { .. }) {
                        return Ok(());
                    }
                    let protected:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM platform_admin WHERE grantee_tenant_id=$1 AND grantee_user_id=$2 AND revoked_at IS NULL)").bind(tenant.as_uuid()).bind(user).fetch_one(t.conn()).await?;
                    if protected {
                        return Err(forbidden(GRANT_HOLDER_DETAIL));
                    }
                }
            }
            Ok(())
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        vec![
            StoredRead::new(Trigger::AnyUpdate, ORG_ASSIGNMENTS, "orgNode"),
            StoredRead::new(Trigger::AnyUpdate, ORG_ASSIGNMENTS, "user"),
        ]
    }
}

fn forbidden(detail: &str) -> WriteError {
    WriteError::Forbidden(detail.to_owned())
}

/// Grant holders are managed by platform admins (C23, finding 1) and the last effective
/// grant stays (finding 7).
#[derive(Debug)]
pub struct GrantHolders;

fn text<'r>(record: &'r Record, name: &str) -> Option<&'r str> {
    record.get(name).and_then(Value::as_str)
}

/// The value a login name is stored as, for comparing a sent value with the stored one.
fn normalized(field: &str, value: Option<&Value>) -> Option<Value> {
    let value = value?;
    match (field, value) {
        ("email", Value::String(s)) => Some(Value::String(s.trim().to_lowercase())),
        ("username", Value::String(s)) if s.trim().is_empty() => Some(Value::Null),
        ("username", Value::String(s)) => Some(Value::String(s.trim().to_owned())),
        _ => Some(value.clone()),
    }
}

/// Whether `body` changes a principal field of `stored`.
fn changes_principal(stored: &Record, body: &Record) -> bool {
    PRINCIPAL_FIELDS.iter().any(|field| {
        body.contains_key(*field)
            && normalized(field, body.get(*field)) != normalized(field, stored.get(*field)).or(Some(Value::Null))
    })
}

/// Whether `body` moves an `ACTIVE` user out of `ACTIVE`.
fn leaves_active(stored: &Record, body: &Record) -> bool {
    text(stored, "status") == Some("ACTIVE") && body.get("status").is_some_and(|s| s.as_str() != Some("ACTIVE"))
}

impl AccessHook for GrantHolders {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        access: Access,
        stored: Option<&'a Record>,
        body: Option<&'a Record>,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async move {
            // A create has no holder; a delete is refused by `no-delete` (C12).
            let (Access::Update, Some(stored), Some(body)) = (access, stored, body) else {
                return Ok(());
            };
            if !changes_principal(stored, body) {
                return Ok(());
            }
            // A `SERVICE` row never holds the platform-admin grant (kn-dev spec p4/02 C18), and only
            // the module host writes one (`service-users`): a platform writer's change of it has no
            // holder to protect and no user plan to match.
            if matches!(context.actor, Actor::Platform(_))
                && stored.get("userType").and_then(Value::as_str) == Some(core_identity_data::users::SERVICE)
            {
                return Ok(());
            }
            // Federation's reapply (kn-dev spec p5/07 C8) refuses a grant holder itself: it locks the
            // user row, then reads the grant (a grant write takes `FOR SHARE` on that row), all
            // before this write, so no holder reaches here (`kn_core::federation::provision`).
            // Self-signup (kn-dev spec p5/11) writes only signup users, which its routes check hold
            // no grant after locking the row, the same way (`kn_core::internal::portal_signups`).
            // A purge's anonymization (kn-dev spec p9/12 R49) locks the user row, then refuses a
            // grant holder itself (`kn_core::org_lifecycle::purge`), the same way. So does an erasure's
            // (kn-dev spec p10/08 R18; `kn_core::erasure_jobs`).
            if (*context.actor == Actor::Platform(PlatformWriter::FEDERATION)
                || *context.actor == Actor::Platform(PlatformWriter::PORTAL_SIGNUP)
                || *context.actor == Actor::Platform(PlatformWriter::ORG_NODE_PURGE)
                || *context.actor == Actor::Platform(PlatformWriter::ERASURE))
                && matches!(tx, Tx::Tenant(_))
            {
                return Ok(());
            }
            let Some(tenant) = tx.tenant() else {
                return Ok(());
            };
            let user = stored
                .get("id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| WriteError::Internal("a stored user without an id".into()))?;
            match tx {
                Tx::Tenant(t) => {
                    let evidence = context
                        .user_authorization
                        .ok_or_else(|| WriteError::Internal("user security write was not prepared".into()))?;
                    let plan = crate::records::user_write_plan(evidence)
                        .ok_or_else(|| WriteError::Internal("user security plan unavailable".into()))?;
                    let actor_matches = matches!(context.actor,Actor::User{tenant_id,user_id, .. } if *tenant_id==evidence.tenant()&&core_metadata::AuthSubject::User(*user_id)==evidence.user());
                    let protected = plan
                        .protects(user)
                        .filter(|_| actor_matches && plan.tenant == tenant && plan.tx_id == t.id());
                    let Some(protected) = protected else {
                        return Err(WriteError::Internal(
                            "security write expanded its prepared footprint".into(),
                        ));
                    };
                    if protected && !evidence.platform_admin() {
                        return Err(forbidden(GRANT_HOLDER_DETAIL));
                    }
                    if protected && leaves_active(stored, body) && plan.remaining == 0 {
                        return Err(WriteError::Conflict {
                            code: grant::LAST_PLATFORM_ADMIN,
                            detail: grant::LAST_PLATFORM_ADMIN_DETAIL.into(),
                            meta: serde_json::Map::new(),
                        });
                    }
                }
                Tx::PlatformFor(t, _) | Tx::Platform(t) => {
                    if !t.has_security_metadata_guard(tenant) {
                        return Err(WriteError::Internal(
                            "platform security footprint is not declared".into(),
                        ));
                    }
                    let protected:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM platform_admin WHERE grantee_tenant_id=$1 AND grantee_user_id=$2 AND revoked_at IS NULL)").bind(tenant.as_uuid()).bind(user).fetch_one(t.conn()).await?;
                    if protected && !matches!(context.actor, Actor::Platform(_) | Actor::PlatformAdmin { .. }) {
                        return Err(forbidden(GRANT_HOLDER_DETAIL));
                    }
                    let next_status = body
                        .get("status")
                        .or_else(|| stored.get("status"))
                        .and_then(Value::as_str);
                    let next_kind = body
                        .get("userType")
                        .or_else(|| stored.get("userType"))
                        .and_then(Value::as_str);
                    let next_profile = body
                        .get("profileId")
                        .or_else(|| stored.get("profileId"))
                        .and_then(Value::as_str)
                        .and_then(|s| Uuid::parse_str(s).ok());
                    let usable_profile:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM profile p JOIN profile_system_permission s ON s.tenant_id=p.tenant_id AND s.profile_id=p.id WHERE p.tenant_id=$1 AND p.id=$2 AND s.permission_name='API_ACCESS' AND EXISTS(SELECT 1 FROM permission api WHERE api.tenant_id=s.tenant_id AND api.name=s.permission_name AND NOT api.platform_only) AND NOT EXISTS(SELECT 1 FROM profile_system_permission retained LEFT JOIN permission known ON known.tenant_id=retained.tenant_id AND known.name=retained.permission_name WHERE retained.tenant_id=s.tenant_id AND (known.name IS NULL OR known.platform_only OR retained.permission_name='MANAGE_TENANTS')))").bind(tenant.as_uuid()).bind(next_profile).fetch_one(t.conn()).await?;
                    if protected && (next_status != Some("ACTIVE") || next_kind != Some("INTERNAL") || !usable_profile)
                    {
                        // Existing labelled platform operations must prehold this global guard
                        // before source rows. New unknown plans never acquire it here.
                        let held:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_locks WHERE pid=pg_backend_pid() AND locktype='advisory' AND classid=1802395489::oid AND objid=1684892014::oid AND objsubid=1 AND granted AND mode='ExclusiveLock')").fetch_one(t.conn()).await?;
                        if !held {
                            return Err(WriteError::Internal(
                                "platform last-admin write requires completed preparation".into(),
                            ));
                        }
                        grant::ensure_one_remains_on(t, None, Some(tenant.as_uuid()), Some(user))
                            .await
                            .map_err(|e| {
                                if e.code() == grant::LAST_PLATFORM_ADMIN {
                                    WriteError::Conflict {
                                        code: grant::LAST_PLATFORM_ADMIN,
                                        detail: grant::LAST_PLATFORM_ADMIN_DETAIL.into(),
                                        meta: serde_json::Map::new(),
                                    }
                                } else {
                                    WriteError::Internal("last administrator facts unavailable".into())
                                }
                            })?;
                    }
                }
            }
            Ok(())
        })
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `changes_principal` compares each sent field with its stored value, and `leaves_active`
        // is a `status` write. Who holds a grant is no field of a collection.
        // A platform writer's change of a `SERVICE` row is told by its stored kind.
        let mut reads: Vec<StoredRead> = PRINCIPAL_FIELDS
            .iter()
            .map(|field| StoredRead::new(Trigger::Field((*field).to_owned()), USERS, field))
            .collect();
        reads.push(StoredRead::new(Trigger::AnyUpdate, USERS, "userType"));
        reads
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    fn record(value: Value) -> Record {
        match value {
            Value::Object(map) => map.into_iter().collect(),
            _ => unreachable!(),
        }
    }

    /// C23: each principal field counts; a resent equal value (after normalizing) does not.
    #[test]
    fn principal_changes() {
        let stored = record(json!({
            "id": Uuid::nil(), "email": "a@x.io", "username": "ada", "status": "ACTIVE",
            "userType": "INTERNAL", "profileId": Uuid::nil(), "firstName": "Ada",
        }));
        for (field, value) in [
            ("email", json!("b@x.io")),
            ("username", json!("bob")),
            ("username", json!("")),
            ("status", json!("INACTIVE")),
            ("userType", json!("PORTAL")),
            ("profileId", json!(Uuid::now_v7())),
        ] {
            assert!(changes_principal(&stored, &record(json!({ field: value }))), "{field}");
        }
        for body in [
            json!({"email": " A@X.io "}),
            json!({"username": " ada "}),
            json!({"status": "ACTIVE"}),
            json!({"firstName": "Grace"}),
        ] {
            assert!(!changes_principal(&stored, &record(body.clone())), "{body}");
        }
        assert!(leaves_active(&stored, &record(json!({"status": "INACTIVE"}))));
        assert!(!leaves_active(&stored, &record(json!({"status": "ACTIVE"}))));
        assert!(!leaves_active(&stored, &record(json!({"email": "b@x.io"}))));
    }
}
