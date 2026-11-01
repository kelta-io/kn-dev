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
use core_metadata::hooks::{Access, AccessHook, HookContext, HooksBuilder};
use core_metadata::store::{Record, Tx};
use core_metadata::{Actor, WriteError};
use core_model::kernel::USERS;
use futures::future::BoxFuture;
use kn_db::TenantId;
use serde_json::Value;
use uuid::Uuid;

use crate::error::ApiError;
use crate::grant::{self, Grants};

/// Name of the grant-holder stage.
pub const GRANT_HOLDERS: &str = "grant-holders";

/// The detail of a refused change to a grant holder.
pub const GRANT_HOLDER_DETAIL: &str = "Platform admins are managed by platform admins";

/// Binds the grant-holder stage to `users`.
pub fn bind(builder: HooksBuilder, grants: &Grants) -> HooksBuilder {
    builder.access(USERS, GRANT_HOLDERS, Arc::new(GrantHolders { grants: grants.clone() }))
}

fn forbidden(detail: &str) -> WriteError {
    WriteError::Forbidden(detail.to_owned())
}

fn internal(error: &dyn std::fmt::Display) -> WriteError {
    WriteError::Internal(error.to_string())
}

/// Grant holders are managed by platform admins (C23, finding 1) and the last effective
/// grant stays (finding 7).
#[derive(Debug)]
pub struct GrantHolders {
    grants: Grants,
}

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

impl GrantHolders {
    async fn caller_is_platform_admin(&self, actor: &Actor) -> Result<bool, WriteError> {
        match actor {
            Actor::PlatformAdmin { .. } | Actor::Platform(_) => Ok(true),
            Actor::User { tenant_id, user_id } => {
                self.grants.held(*tenant_id, *user_id).await.map_err(|e| internal(&e))
            }
        }
    }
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
            let Some(tenant) = tx.tenant() else {
                return Ok(());
            };
            let user = stored
                .get("id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| WriteError::Internal("a stored user without an id".into()))?;
            // The pipeline read `stored` with a row lock (FOR UPDATE): a concurrent grant waits
            // for this write, or this write waits for the grant's share lock (C23).
            if !self.grants.held(tenant, user).await.map_err(|e| internal(&e))? {
                return Ok(());
            }
            if !self.caller_is_platform_admin(context.actor).await? {
                return Err(forbidden(GRANT_HOLDER_DETAIL));
            }
            if leaves_active(stored, body) {
                last_admin_stays(&self.grants, tx, tenant, user).await?;
            }
            Ok(())
        })
    }
}

/// Takes the `LAST_PLATFORM_ADMIN` lock in the write's transaction, then refuses when no
/// effective grant but `user`'s would remain.
async fn last_admin_stays(
    grants: &Grants,
    tx: &mut Tx<'_, '_>,
    tenant: TenantId,
    user: Uuid,
) -> Result<(), WriteError> {
    match tx {
        Tx::Tenant(t) => grant::lock(t.conn()).await,
        Tx::PlatformFor(t, _) | Tx::Platform(t) => grant::lock(t.conn()).await,
    }
    .map_err(WriteError::Database)?;
    grants
        .ensure_one_remains(|g| g.tenant == tenant && g.user == user)
        .await
        .map_err(|e: ApiError| {
            if e.code() == grant::LAST_PLATFORM_ADMIN {
                WriteError::Conflict {
                    code: grant::LAST_PLATFORM_ADMIN,
                    detail: grant::LAST_PLATFORM_ADMIN_DETAIL.to_owned(),
                    meta: serde_json::Map::new(),
                }
            } else {
                WriteError::Internal("the effective grants could not be counted".into())
            }
        })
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
