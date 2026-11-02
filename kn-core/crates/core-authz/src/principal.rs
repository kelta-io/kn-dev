//! The principal (spec p1/06 Terms): the user's row, its profile's system permissions and the
//! platform-admin flag. The user is read in the user's own `TenantTx`, never cached (C18); the
//! grant is read from `platform_admin` in a `PlatformTx`, never from a registry (finding 3).

use std::collections::BTreeMap;

use core_identity_data::me::{MANAGE_TENANTS, Principal, display_name};
use kn_db::{Db, DbError, TenantId, TenantTx};
use serde_json::{Value, json};
use uuid::Uuid;

/// The label of the grant reads.
pub const GRANT_TX: &str = "platform-admin-grant";

/// The user, its profile's name, in the transaction's tenant.
const USER: &str = "SELECT u.email, u.user_type, u.status, \
     (extract(epoch FROM u.status_changed_at) * 1000000)::bigint, u.profile_id, p.name, u.first_name, u.last_name \
     FROM platform_user u LEFT JOIN profile p ON p.tenant_id = u.tenant_id AND p.id = u.profile_id \
     WHERE u.tenant_id = $1 AND u.id = $2";

/// Every system permission a profile holds: each row is a grant (spec p2/04 C2).
const PERMISSIONS: &str =
    "SELECT permission_name, true FROM profile_system_permission WHERE tenant_id = $1 AND profile_id = $2";

/// Whether a grant that is not revoked names the user.
const GRANT_HELD: &str = "SELECT EXISTS (SELECT 1 FROM platform_admin \
     WHERE grantee_tenant_id = $1 AND grantee_user_id = $2 AND revoked_at IS NULL)";

type UserRow = (
    String,
    String,
    String,
    i64,
    Option<Uuid>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// Reads `user` in `tx`'s tenant; `platform_admin` is the grant read by [`grant_held`]. `None`
/// when the user is missing, whatever its status: the caller decides what a status means.
pub async fn read(tx: &mut TenantTx<'_>, user: Uuid, platform_admin: bool) -> Result<Option<Principal>, sqlx::Error> {
    let tenant = tx.tenant();
    let row: Option<UserRow> = sqlx::query_as(USER)
        .bind(tenant.as_uuid())
        .bind(user)
        .fetch_optional(tx.conn())
        .await?;
    let Some((email, user_type, status, changed, profile_id, profile_name, first, last)) = row else {
        return Ok(None);
    };
    let mut system_permissions = BTreeMap::new();
    if let Some(profile) = profile_id {
        let rows: Vec<(String, bool)> = sqlx::query_as(PERMISSIONS)
            .bind(tenant.as_uuid())
            .bind(profile)
            .fetch_all(tx.conn())
            .await?;
        // C10: a profile row never confers the grant.
        system_permissions.extend(rows.into_iter().filter(|(name, _)| name != MANAGE_TENANTS));
    }
    Ok(Some(Principal {
        tenant_id: tenant,
        user_id: user,
        display_name: display_name(first.as_deref(), last.as_deref(), &email),
        email,
        user_type,
        status,
        status_changed_at: jiff::Timestamp::from_microsecond(changed).unwrap_or(jiff::Timestamp::UNIX_EPOCH),
        profile_id,
        profile_name,
        system_permissions,
        platform_admin,
    }))
}

/// Whether `user` of `tenant` holds a grant that is not revoked, read in a `PlatformTx`.
pub async fn grant_held(db: &Db, tenant: TenantId, user: Uuid) -> Result<bool, DbError> {
    let mut tx = db.begin_platform(GRANT_TX).await?;
    let held: bool = sqlx::query_scalar(GRANT_HELD)
        .bind(tenant.as_uuid())
        .bind(user)
        .fetch_one(tx.conn())
        .await
        .map_err(DbError::from)?;
    tx.commit().await?;
    Ok(held)
}

/// `GET /internal/principals/{tenantId}/{userId}` (kn-protocol `principal.v1`): the granted
/// names only, never `MANAGE_TENANTS` (finding 15).
pub fn internal_doc(principal: &Principal) -> Value {
    let granted: Vec<&str> = principal.granted().collect();
    json!({
        "userId": principal.user_id,
        "tenantId": principal.tenant_id.as_uuid(),
        "email": principal.email,
        "userType": principal.user_type,
        "status": principal.status,
        "statusChangedAt": principal.status_changed_at.to_string(),
        "profileId": principal.profile_id,
        "profileName": principal.profile_name,
        "displayName": principal.display_name,
        "systemPermissions": granted,
        "platformAdmin": principal.platform_admin,
    })
}
