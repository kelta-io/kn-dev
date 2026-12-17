//! The principal (spec p1/06 Terms): the user's row, its profile's system permissions and the
//! platform-admin flag. The user is read in the user's own `TenantTx`, never cached (C18); the
//! grant is read from `platform_admin` in a `PlatformTx`, never from a registry (finding 3).

use std::collections::BTreeMap;

use core_identity_data::assignments::{self, Bound};
use core_identity_data::me::{Delegation, MANAGE_TENANTS, Principal, display_name};
use kn_db::{Db, DbError, TenantId, TenantTx};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::field_access::copies_lost;

/// The label of the grant reads.
pub const GRANT_TX: &str = "platform-admin-grant";

/// The user, its profile's name, in the transaction's tenant.
/// The profile is the bound assignment's (kn-dev spec p9/02 R26), never `platform_user.profile_id`.
const USER: &str = "SELECT u.email, u.user_type, u.status, \
     (extract(epoch FROM u.status_changed_at) * 1000000)::bigint, u.first_name, u.last_name, \
     (extract(epoch FROM u.retired_at) * 1000000)::bigint, (extract(epoch FROM u.email_verified_at) * 1000000)::bigint \
     FROM platform_user u WHERE u.tenant_id = $1 AND u.id = $2";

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
    Option<String>,
    Option<String>,
    Option<i64>,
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

/// [`read_bound`] bound to the user's root assignment: the reads that are not a request's (an
/// approver, a sandbox owner, a fixture).
pub async fn read(tx: &mut TenantTx<'_>, user: Uuid, platform_admin: bool) -> Result<Option<Principal>, sqlx::Error> {
    read_bound(tx, user, platform_admin, Bound::Root).await
}

/// Reads `user` in `tx`'s tenant bound to the assignment `bound` names (kn-dev spec p9/02 R26,
/// C14): the profile, its name and its system permissions are that assignment's, and
/// `platform_admin` (the grant read by [`grant_held`]) holds only when it is the root assignment.
/// Without the assignment (unbound, missing, another user's) the principal holds no profile and
/// no permission. `None` when the user is missing, whatever its status: the caller decides what a
/// status, or the assignment's state, means.
pub async fn read_bound(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    platform_admin: bool,
    bound: Bound,
) -> Result<Option<Principal>, sqlx::Error> {
    let tenant = tx.tenant();
    let row: Option<UserRow> = sqlx::query_as(USER)
        .bind(tenant.as_uuid())
        .bind(user)
        .fetch_optional(tx.conn())
        .await?;
    let Some((email, user_type, status, changed, first, last, retired, verified)) = row else {
        return Ok(None);
    };
    let assignment = assignments::find(tx, user, bound).await?;
    let profile_id = assignment.as_ref().map(|a| a.profile_id);
    let profile_name = assignment.as_ref().and_then(|a| a.profile_name.clone());
    let platform_admin = platform_admin && assignment.as_ref().is_some_and(|a| a.is_root(tenant));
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
        email_verified_at: verified.and_then(|at| jiff::Timestamp::from_microsecond(at).ok()),
        profile_id,
        profile_name,
        system_permissions,
        platform_admin,
        delegation: None,
        read_only_system: std::collections::BTreeSet::new(),
        read_intent: false,
        staff: None,
        credential: None,
        assignment,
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

/// The delegation profile of an enabled install whose principal `$2` is an `ACTIVE`, unretired
/// `SERVICE` user: a `delegation` service profile held by no user (kn-dev spec p5/01 C6).
const DELEGATION_PROFILE: &str = "SELECT p.id FROM tenant_module m \
     JOIN platform_user u ON u.tenant_id = m.tenant_id AND u.id = m.principal_id \
     JOIN profile p ON p.tenant_id = m.tenant_id AND p.id = m.delegation_profile_id \
     WHERE m.tenant_id = $1 AND m.principal_id = $2 AND m.enabled \
       AND u.user_type = 'SERVICE' AND u.status = 'ACTIVE' AND u.retired_at IS NULL \
       AND p.service_principal AND p.delegation";

/// A delegation profile's system grants that the catalog still lets a module use for a caller
/// (kn-dev spec p5/01 C2): a name flagged `delegationGrantable: false` or `platformOnly` is
/// withheld, as the compile withholds it.
const DELEGATED_PERMISSIONS: &str = "SELECT g.permission_name, true FROM profile_system_permission g \
     JOIN permission c ON c.tenant_id = g.tenant_id AND c.name = g.permission_name \
     WHERE g.tenant_id = $1 AND g.profile_id = $2 AND c.delegation_grantable AND NOT c.platform_only";

/// A delegation profile's read-only system grants (kn-dev spec p8/06 R3): the profile attribute
/// `delegatedReadOnlySystem`, each name still flagged `delegationReadable` and not `platformOnly`
/// in the catalog. A name the catalog stops flagging is withheld at once.
const DELEGATED_READ_ONLY: &str = "SELECT g.name FROM profile p \
     CROSS JOIN LATERAL jsonb_array_elements_text(coalesce(p.delegated_read_only_system, '[]'::jsonb)) AS g(name) \
     JOIN permission c ON c.tenant_id = p.tenant_id AND c.name = g.name \
     WHERE p.tenant_id = $1 AND p.id = $2 AND p.delegation AND c.delegation_readable AND NOT c.platform_only";

/// The system permission the delegation side always holds (kn-dev spec p5/01 C11).
const API_ACCESS: &str = "API_ACCESS";

/// The two-sided principal of a delegated request (kn-dev spec p5/01 C11): `caller` (read by
/// [`read`]) acting through the install whose service principal is `via`, the assertion's verified
/// `act` claim. The one place a delegated request's held grants are made: the system permissions
/// become those both sides hold (`API_ACCESS` always holds on the delegation side), the
/// platform-admin flag is `false` whatever the caller holds, and [`Principal::delegation`] names
/// the delegation profile every object and field decision also asks. The delegation profile comes
/// from the install, server-side, never from the token. `None` (fail closed, `403`) when `via` is
/// no enabled install's active principal or the install has no delegation profile.
pub async fn delegate(
    tx: &mut TenantTx<'_>,
    mut caller: Principal,
    via: Uuid,
) -> Result<Option<Principal>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    if via == caller.user_id || caller.user_type == "SERVICE" {
        return Ok(None);
    }
    let profile: Option<Uuid> = sqlx::query_scalar(DELEGATION_PROFILE)
        .bind(tenant)
        .bind(via)
        .fetch_optional(tx.conn())
        .await?;
    let Some(profile) = profile else {
        return Ok(None);
    };
    let rows: Vec<(String, bool)> = sqlx::query_as(DELEGATED_PERMISSIONS)
        .bind(tenant)
        .bind(profile)
        .fetch_all(tx.conn())
        .await?;
    let delegated: std::collections::BTreeSet<String> = rows
        .into_iter()
        .filter(|(name, held)| *held && name != MANAGE_TENANTS)
        .map(|(name, _)| name)
        .collect();
    let readable: Vec<String> = sqlx::query_scalar(DELEGATED_READ_ONLY)
        .bind(tenant)
        .bind(profile)
        .fetch_all(tx.conn())
        .await?;
    caller.read_only_system = read_only(&caller.system_permissions, &readable);
    caller.system_permissions = intersect(&caller.system_permissions, &delegated);
    caller
        .read_only_system
        .retain(|name| !caller.system_permissions.contains_key(name));
    caller.platform_admin = false;
    caller.delegation = Some(Delegation {
        principal_id: via,
        profile_id: profile,
    });
    Ok(Some(caller))
}

/// The system permissions a delegated request holds (kn-dev spec p5/01 C11): those the caller
/// holds that the delegation side holds too, where the delegation side always holds `API_ACCESS`.
/// Never `MANAGE_TENANTS`.
pub fn intersect(
    caller: &BTreeMap<String, bool>,
    delegated: &std::collections::BTreeSet<String>,
) -> BTreeMap<String, bool> {
    caller
        .iter()
        .filter(|(name, held)| {
            **held && name.as_str() != MANAGE_TENANTS && (name.as_str() == API_ACCESS || delegated.contains(*name))
        })
        .map(|(name, held)| (name.clone(), *held))
        .collect()
}

/// The read-only grants a delegated request holds (kn-dev spec p8/06 R3): the names the
/// delegation side reads that the caller holds in full. Never `MANAGE_TENANTS`.
pub fn read_only(caller: &BTreeMap<String, bool>, readable: &[String]) -> std::collections::BTreeSet<String> {
    readable
        .iter()
        .filter(|name| name.as_str() != MANAGE_TENANTS && caller.get(name.as_str()).copied().unwrap_or(false))
        .cloned()
        .collect()
}

/// [`read`], then [`delegate`] when the request is delegated (`via` the verified `act` claim):
/// what every request path that reads its caller in the request's transaction calls, so a
/// delegated request never decides on the caller's raw profile (kn-dev spec p5/01 C11).
/// `Ok(None)` for a missing user or a delegation that does not hold.
pub async fn read_caller(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    platform_admin: bool,
    via: Option<Uuid>,
    bound: Bound,
) -> Result<Option<Principal>, sqlx::Error> {
    let Some(principal) = read_bound(tx, user, platform_admin, bound).await? else {
        return Ok(None);
    };
    match via {
        None => Ok(Some(principal)),
        Some(via) => delegate(tx, principal, via).await,
    }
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
///
/// `bound` is the read's `orgAssignment` (kn-dev spec p9/02 C14): with one the answer carries
/// `assignment` (null when it names no assignment of this user); without one it has no such
/// member and holds no profile or permission.
pub fn internal_doc(principal: &Principal, install: Option<(Uuid, Option<Uuid>)>, bound: Bound) -> Value {
    let granted: Vec<&str> = principal.granted().collect();
    let service = principal.user_type == "SERVICE";
    let install = install.filter(|_| service);
    let mut doc = json!({
        "tenantModuleId": install.map(|(id, _)| id),
        "delegationProfileId": install.and_then(|(_, profile)| profile),
        "userId": principal.user_id,
        "tenantId": principal.tenant_id.as_uuid(),
        "email": principal.email,
        "userType": principal.user_type,
        "status": principal.status,
        "statusChangedAt": principal.status_changed_at.to_string(),
        "retiredAt": principal.retired_at.map(|at| at.to_string()),
        // Kn-dev spec p5/03 C9: userinfo's `email_verified`; not part of the subject generation.
        "emailVerified": principal.email_verified_at.is_some(),
        "profileId": principal.profile_id,
        "profileName": principal.profile_name,
        "displayName": principal.display_name,
        "systemPermissions": granted,
        // Kn-dev spec p8/06 R5 (a): a delegated principal's read-only grants pass a read only.
        "readOnlySystemPermissions": principal.read_only_system.iter().collect::<Vec<_>>(),
        "via": principal.via(),
        "platformAdmin": principal.platform_admin,
    });
    if bound != Bound::Unbound {
        doc["assignment"] = principal
            .assignment
            .as_ref()
            .map_or(Value::Null, assignments::Assignment::internal_doc);
    }
    doc
}
