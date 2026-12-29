//! P6.14 A6. Identity-owned credential facts for browser enrollment, on the owner's already
//! attached TenantTx. This reads no bearer, refresh, authorization code or password material.
//! The caller also checks current effective API admission and app/key/provider/endpoint fences.
use crate::assignments;
use kn_db::{DbError, TenantTx, TxId};
use sha2::{Digest as _, Sha256};
use tokio::time::Instant;
use uuid::Uuid;

/// The existing p1/09b member lock shared by mint/revoke/rebind and enrollment.
pub fn user_lock_key(tenant: Uuid, user: Uuid) -> i64 {
    let mut input = [0_u8; 32];
    input[..16].copy_from_slice(tenant.as_bytes());
    input[16..].copy_from_slice(user.as_bytes());
    let digest = Sha256::digest(input);
    let mut key = [0_u8; 8];
    key.copy_from_slice(&digest[..8]);
    i64::from_be_bytes(key)
}

/// Transaction-owned evidence that the identity member lock was acquired in the approved order.
pub struct MemberLock {
    tx: TxId,
    user: Uuid,
}

/// Acquire the existing metadata fence, then the identity member lock, before touching any rows.
/// The caller must bind a finite security deadline first.
pub async fn lock(tx: &mut TenantTx<'_>, user: Uuid, deadline: Instant) -> kn_db::Result<MemberLock> {
    if user.is_nil() {
        return Err(DbError::SecurityBoundary("browser enrollment member unavailable"));
    }
    tx.bound_security_deadline(deadline)?;
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or(DbError::SecurityBoundary("browser enrollment deadline elapsed"))?;
    tokio::time::timeout(remaining, async {
        tx.security_metadata_shared(tx.tenant()).await?;
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(user_lock_key(tx.tenant().as_uuid(), user))
            .execute(tx.conn())
            .await?;
        if !tx.has_security_metadata_guard() {
            return Err(DbError::SecurityBoundary(
                "browser enrollment metadata fence unavailable",
            ));
        }
        Ok(MemberLock { tx: tx.id(), user })
    })
    .await
    .map_err(|_| DbError::SecurityBoundary("browser enrollment deadline elapsed"))?
}

/// Exact facts from the previously verified route-specific assertion.
/// No caller-supplied JSON field may populate this struct.
pub struct Credential<'a> {
    /// Canonical tenant slug from the verified original request, compared in this transaction.
    pub tenant_slug: &'a str,
    /// Signed app client identifier.
    pub client_id: &'a str,
    /// Signed credential JTI, matched to the exact access token row.
    pub access_jti: Uuid,
    /// Signed access credential expiry in whole seconds.
    pub access_expiry_seconds: i64,
    /// Signed bound organization node.
    pub signed_node: Uuid,
    /// Signed member assignment.
    pub signed_assignment: Uuid,
}

/// The nonsecret grant identity and expiry required to recheck before enrollment commit.
/// A result does not by itself mean effective API admission or application/key permission.
pub struct LiveGrant {
    /// Exact current durable grant identifier.
    pub grant_id: Uuid,
    /// Signed access credential expiry in whole seconds.
    pub access_expiry_seconds: i64,
}

/// Read exact durable grant/token status, tenant/user status generations, active assignment and
/// its effective ancestor cutoff under the same guards as identity mint/revoke/rebind. Call again
/// after any later app/key/endpoint row-lock wait, before the transaction commits.
pub async fn live_grant(
    tx: &mut TenantTx<'_>,
    member: &MemberLock,
    credential: &Credential<'_>,
) -> kn_db::Result<Option<LiveGrant>> {
    if member.tx != tx.id() || !tx.has_security_metadata_guard() {
        return Err(DbError::SecurityBoundary("browser enrollment member lock unavailable"));
    }
    let row: Option<Uuid> = sqlx::query_scalar(concat!(
        "WITH admission_clock AS MATERIALIZED (SELECT clock_timestamp() AS now) \
         SELECT g.id FROM identity.grant g \
         JOIN identity.grant_token gt ON gt.tenant_id=g.tenant_id AND gt.grant_id=g.id \
         JOIN platform_user u ON u.tenant_id=g.tenant_id AND u.id=g.user_id \
         JOIN tenant t ON t.id=g.tenant_id \
         JOIN org_assignment a ON a.tenant_id=g.tenant_id AND a.user_id=g.user_id AND a.id=g.org_assignment_id \
         CROSS JOIN admission_clock c \
         WHERE g.tenant_id=$1 AND g.user_id=$2 AND g.client_id=$3 AND gt.access_jti=$4 \
           AND floor(extract(epoch FROM gt.access_expires_at))::bigint=$5 \
           AND g.org_node_id=$6 AND g.org_assignment_id=$7 AND a.org_node_id=$6 AND a.status='ACTIVE' \
           AND NOT ",
        assignments::suspended!(),
        " \
           AND gt.revoked_at IS NULL AND g.revoked_at IS NULL \
           AND isfinite(gt.access_expires_at) AND gt.access_expires_at>c.now \
           AND isfinite(g.expires_at) AND g.expires_at>c.now \
           AND g.grant_type='authorization_code' AND g.actor_user_id IS NULL AND g.resource IS NULL \
           AND u.status='ACTIVE' AND u.user_type IN ('INTERNAL','PORTAL') AND t.status='ACTIVE' AND t.slug=$8 \
           AND isfinite(g.created_at) AND isfinite(u.status_changed_at) AND isfinite(t.status_changed_at) \
           AND g.created_at>=u.status_changed_at AND g.created_at>=t.status_changed_at \
           AND isfinite(g.bound_at) AND isfinite(gt.created_at) \
           AND (",
        assignments::cutoff!(),
        " IS NULL OR (floor(extract(epoch FROM g.bound_at)) > \
             floor((",
        assignments::cutoff!(),
        ")/1000000.0) \
             AND floor(extract(epoch FROM gt.created_at)) > floor((",
        assignments::cutoff!(),
        ")/1000000.0)))"
    ))
    .bind(tx.tenant().as_uuid())
    .bind(member.user)
    .bind(credential.client_id)
    .bind(credential.access_jti)
    .bind(credential.access_expiry_seconds)
    .bind(credential.signed_node)
    .bind(credential.signed_assignment)
    .bind(credential.tenant_slug)
    .fetch_optional(tx.conn())
    .await?;
    if !tx.has_security_metadata_guard() {
        return Err(DbError::SecurityBoundary("browser enrollment deadline elapsed"));
    }
    Ok(row.map(|grant_id| LiveGrant {
        grant_id,
        access_expiry_seconds: credential.access_expiry_seconds,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_key_matches_p1_09b_byte_contract() {
        let tenant = Uuid::from_u128(1);
        let user = Uuid::from_u128(2);
        assert_eq!(user_lock_key(tenant, user), 8707295509107917372);
        assert_ne!(user_lock_key(user, tenant), user_lock_key(tenant, user));
    }
}
