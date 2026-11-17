//! The principal (spec p1/06 Terms): the user's row, its profile's system permissions and the
//! platform-admin flag. The user is read in the user's own `TenantTx`, never cached (C18); the
//! grant is read from `platform_admin` in a `PlatformTx`, never from a registry (finding 3).

use std::collections::BTreeMap;

use core_identity_data::me::{MANAGE_TENANTS, Principal, display_name};
use kn_db::{Db, DbError, TenantId, TenantTx};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::field_access::copies_lost;

/// The label of the grant reads.
pub const GRANT_TX: &str = "platform-admin-grant";

/// The user, its profile's name, in the transaction's tenant.
const USER: &str = "SELECT u.email, u.user_type, u.status, \
     (extract(epoch FROM u.status_changed_at) * 1000000)::bigint, u.profile_id, p.name, u.first_name, u.last_name, \
     (extract(epoch FROM u.retired_at) * 1000000)::bigint \
     FROM platform_user u LEFT JOIN profile p ON p.tenant_id = u.tenant_id AND p.id = u.profile_id \
     WHERE u.tenant_id = $1 AND u.id = $2";

/// Every system permission a profile holds: each row is a grant (spec p2/04 C2).
const PERMISSIONS: &str =
    "SELECT permission_name, true FROM profile_system_permission WHERE tenant_id = $1 AND profile_id = $2";

/// Whether a grant that is not revoked names the user.
const GRANT_HELD: &str = "SELECT EXISTS (SELECT 1 FROM platform_admin \
     WHERE grantee_tenant_id = $1 AND grantee_user_id = $2 AND revoked_at IS NULL)";

type UserRow = (
    Option<String>,
    String,
    String,
    i64,
    Option<Uuid>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
);

/// The granted permissions that serve a stored copy of a field: `copies` of the catalog.
const COPYING: &str = "SELECT name, copies FROM permission \
     WHERE tenant_id = $1 AND name = ANY($2) AND jsonb_array_length(copies) > 0";

/// Every active field by qualified name, and whether `$2` holds it `HIDDEN`.
const QUALIFIED: &str = "SELECT c.name || '.' || f.name, EXISTS (SELECT 1 FROM profile_field_permission g \
     WHERE g.tenant_id = f.tenant_id AND g.profile_id = $2 AND g.field_id = f.id AND g.visibility = 'HIDDEN') \
     FROM field f JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
     WHERE f.tenant_id = $1 AND coalesce(f.active, true)";

/// The permissions of `held` this profile loses through copies (spec p2/24 → Copies), read from
/// the stored grants in the request's transaction: the first request after a grant commits is
/// refused even with the relay stalled. [`copies_lost`] is the compile's predicate too.
async fn lost_copies(
    tx: &mut TenantTx<'_>,
    profile: Uuid,
    held: &BTreeMap<String, bool>,
) -> Result<Vec<String>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let names: Vec<String> = held.keys().cloned().collect();
    let copying: Vec<(String, serde_json::Value)> = sqlx::query_as(COPYING)
        .bind(tenant)
        .bind(&names)
        .fetch_all(tx.conn())
        .await?;
    if copying.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<(String, bool)> = sqlx::query_as(QUALIFIED)
        .bind(tenant)
        .bind(profile)
        .fetch_all(tx.conn())
        .await?;
    let hidden = rows
        .iter()
        .filter(|(_, hidden)| *hidden)
        .map(|(name, _)| name.clone())
        .collect();
    let known = rows.into_iter().map(|(name, _)| name).collect();
    Ok(copying
        .into_iter()
        .filter(|(_, copies)| {
            let copies: Vec<String> = serde_json::from_value(copies.clone()).unwrap_or_else(|_| vec![String::new()]);
            copies_lost(&copies, &known, &hidden)
        })
        .map(|(name, _)| name)
        .collect())
}

/// Reads `user` in `tx`'s tenant; `platform_admin` is the grant read by [`grant_held`]. `None`
/// when the user is missing, whatever its status: the caller decides what a status means.
pub async fn read(tx: &mut TenantTx<'_>, user: Uuid, platform_admin: bool) -> Result<Option<Principal>, sqlx::Error> {
    let tenant = tx.tenant();
    let row: Option<UserRow> = sqlx::query_as(USER)
        .bind(tenant.as_uuid())
        .bind(user)
        .fetch_optional(tx.conn())
        .await?;
    let Some((email, user_type, status, changed, profile_id, profile_name, first, last, retired)) = row else {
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
        for lost in lost_copies(tx, profile, &system_permissions).await? {
            system_permissions.remove(&lost);
        }
    }
    Ok(Some(Principal {
        tenant_id: tenant,
        user_id: user,
        display_name: display_name(first.as_deref(), last.as_deref(), email.as_deref().unwrap_or_default()),
        email,
        user_type,
        status,
        status_changed_at: jiff::Timestamp::from_microsecond(changed).unwrap_or(jiff::Timestamp::UNIX_EPOCH),
        retired_at: retired.and_then(|at| jiff::Timestamp::from_microsecond(at).ok()),
        profile_id,
        profile_name,
        system_permissions,
        platform_admin,
    }))
}

/// The install whose principal `$2` is, and its delegation profile (kn-dev spec p5/01 C6, C8 (9)).
const SERVICE_INSTALL: &str =
    "SELECT id, delegation_profile_id FROM tenant_module WHERE tenant_id = $1 AND principal_id = $2";

/// The install a `SERVICE` user is the principal of, and its delegation profile: what the edge and
/// kn-identity take a delegated token's second side from (kn-dev spec p5/01 C6), server-side and
/// never from a token. `None` for every other user and for a retired principal's deleted install.
pub async fn service_install(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Option<(Uuid, Option<Uuid>)>, sqlx::Error> {
    sqlx::query_as(SERVICE_INSTALL)
        .bind(tx.tenant().as_uuid())
        .bind(user)
        .fetch_optional(tx.conn())
        .await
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
/// names only, never `MANAGE_TENANTS` (finding 15). `install` is [`service_install`]'s answer: a
/// `SERVICE` row's `tenantModuleId` and `delegationProfileId` (kn-dev spec p5/01), null otherwise.
pub fn internal_doc(principal: &Principal, install: Option<(Uuid, Option<Uuid>)>) -> Value {
    let granted: Vec<&str> = principal.granted().collect();
    let service = principal.user_type == "SERVICE";
    let install = install.filter(|_| service);
    json!({
        "tenantModuleId": install.map(|(id, _)| id),
        "delegationProfileId": install.and_then(|(_, profile)| profile),
        "userId": principal.user_id,
        "tenantId": principal.tenant_id.as_uuid(),
        "email": principal.email,
        "userType": principal.user_type,
        "status": principal.status,
        "statusChangedAt": principal.status_changed_at.to_string(),
        "retiredAt": principal.retired_at.map(|at| at.to_string()),
        "profileId": principal.profile_id,
        "profileName": principal.profile_name,
        "displayName": principal.display_name,
        "systemPermissions": granted,
        "platformAdmin": principal.platform_admin,
    })
}
