//! Core-owned P2/17 target projection. Uses only the caller's already-guarded TenantTx;
//! never acquires another connection, calls a service or reads platform-admin membership.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use kn_db::{PlatformTx, TenantId, TenantTx};
use serde::Serialize;
use uuid::Uuid;

/// A durable commit bridge, distinct from a long-lived subject generation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Coordination {
    /// Nonreusable tenant security incarnation.
    pub incarnation: Uuid,
    /// Positive PostgreSQL bigint in canonical decimal encoding.
    pub revision: String,
}
/// Nonsecret target values read under the final metadata/user locks.
#[derive(Clone, Debug)]
pub struct TargetProjection {
    /// Bound tenant.
    pub tenant_id: TenantId,
    /// Target user.
    pub user_id: Uuid,
    /// Stored normalized recipient (not exposed by the subject facts RPC); none on a `SERVICE`
    /// row (kn-dev spec p4/02 C14).
    pub email: Option<String>,
    /// Omit absent/blank first names in Notify variables.
    pub first_name: Option<String>,
    /// Current display name for the existing personal-data password policy.
    pub display_name: String,
    /// Current user lifecycle.
    pub status: String,
    /// Stored user lifecycle transition timestamp from this same guarded observation.
    /// A transaction-start timestamp, not a commit-order or generation proof.
    pub user_status_changed_at: jiff::Timestamp,
    /// Current INTERNAL/PORTAL/SERVICE classification.
    pub user_type: String,
    /// Current tenant eligibility read on this same guarded connection.
    pub tenant_active: bool,
    /// Stored tenant lifecycle transition timestamp from this same guarded observation.
    /// Missing, nonfinite or unrepresentable values fail the projection closed.
    pub tenant_status_changed_at: jiff::Timestamp,
    /// Current profile identity.
    pub profile_id: Option<Uuid>,
    /// Commit bridge for privileged facts read outside this transaction.
    pub coordination: Coordination,
    /// Canonical semantic version, independent of unrelated users' changes.
    pub subject_generation: String,
    /// A self-signup user whose link is still open (kn-dev spec p5/11 → The fences):
    /// `signupPendingUntil` is set and later than the database clock of this read.
    pub signup_pending: bool,
}

/// Encode the approved fixed97-byte semantic tuple; invalid IDs/counters fail closed.
#[allow(clippy::too_many_arguments)] // The approved fixed tuple has eight independent components.
pub fn generation(
    incarnation: Uuid,
    tenant: Uuid,
    user: Uuid,
    tenant_epoch: i64,
    user_epoch: i64,
    profile: Uuid,
    profile_epoch: i64,
    grant_epoch: i64,
) -> Result<String, sqlx::Error> {
    if [incarnation, tenant, user].iter().any(Uuid::is_nil)
        || (profile.is_nil() != (profile_epoch == 0))
        || profile_epoch < 0
        || [tenant_epoch, user_epoch, grant_epoch].iter().any(|n| *n <= 0)
    {
        return Err(sqlx::Error::Protocol("invalid identity semantic generation".into()));
    }
    let mut bytes = Vec::with_capacity(97);
    bytes.push(1);
    bytes.extend_from_slice(incarnation.as_bytes());
    bytes.extend_from_slice(tenant.as_bytes());
    bytes.extend_from_slice(user.as_bytes());
    bytes.extend_from_slice(&tenant_epoch.to_be_bytes());
    bytes.extend_from_slice(&user_epoch.to_be_bytes());
    bytes.extend_from_slice(profile.as_bytes());
    bytes.extend_from_slice(&profile_epoch.to_be_bytes());
    bytes.extend_from_slice(&grant_epoch.to_be_bytes());
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Validate stored causal provenance without comparing it to today's subject generation.
/// Historical receipts stay immutable, but malformed/cross-target tuples are never authority.
pub fn generation_matches(value: &str, tenant: Uuid, user: Uuid) -> bool {
    let Ok(bytes) = URL_SAFE_NO_PAD.decode(value) else {
        return false;
    };
    if bytes.len() != 97 || bytes[0] != 1 {
        return false;
    }
    let id = |start| Uuid::from_slice(&bytes[start..start + 16]).ok();
    let epoch = |start| {
        <[u8; 8]>::try_from(&bytes[start..start + 8])
            .map(i64::from_be_bytes)
            .ok()
    };
    let (
        Some(incarnation),
        Some(encoded_tenant),
        Some(encoded_user),
        Some(profile),
        Some(tenant_epoch),
        Some(user_epoch),
        Some(profile_epoch),
        Some(grant_epoch),
    ) = (
        id(1),
        id(17),
        id(33),
        id(65),
        epoch(49),
        epoch(57),
        epoch(81),
        epoch(89),
    )
    else {
        return false;
    };
    encoded_tenant == tenant
        && encoded_user == user
        && generation(
            incarnation,
            encoded_tenant,
            encoded_user,
            tenant_epoch,
            user_epoch,
            profile,
            profile_epoch,
            grant_epoch,
        )
        .is_ok_and(|canonical| canonical == value)
}

/// Read current eligibility and generation. The caller must take metadata guard BEFORE its
/// user lock; checking SDK's transaction-owned evidence here never acquires a late lock.
pub async fn target(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Option<TargetProjection>, sqlx::Error> {
    if !tx.has_security_metadata_guard() {
        return Err(sqlx::Error::Protocol(
            "identity target read without metadata guard".into(),
        ));
    }
    let tenant = tx.tenant();
    read(tx.conn(), tenant, user).await
}

/// Labelled Core internal observations only; uses the caller's guarded privileged transaction.
/// This does not grant caller authority or expose platform-admin SQL to Identity.
pub async fn target_in_platform(
    tx: &mut PlatformTx<'_>,
    tenant: TenantId,
    user: Uuid,
) -> Result<Option<TargetProjection>, sqlx::Error> {
    if !tx.has_security_metadata_guard(tenant) {
        return Err(sqlx::Error::Protocol(
            "identity observation without metadata guard".into(),
        ));
    }
    read(tx.conn(), tenant, user).await
}

async fn read<'a>(
    conn: impl sqlx::Executor<'a, Database = sqlx::Postgres>,
    tenant: TenantId,
    user: Uuid,
) -> Result<Option<TargetProjection>, sqlx::Error> {
    type Row = (
        Option<String>,
        Option<String>,
        Option<String>,
        String,
        String,
        bool,
        Option<Uuid>,
        Option<Uuid>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        bool,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT u.email,u.first_name,u.last_name,u.status,u.user_type,(eligibility.status='ACTIVE'),u.profile_id, \
      t.incarnation,t.revision,t.tenant_epoch,s.user_epoch,CASE WHEN live.id IS NOT NULL THEN p.profile_epoch END,s.grant_epoch, \
      CASE WHEN isfinite(u.status_changed_at) THEN (extract(epoch FROM u.status_changed_at)*1000000)::bigint END, \
      CASE WHEN isfinite(eligibility.status_changed_at) THEN (extract(epoch FROM eligibility.status_changed_at)*1000000)::bigint END, \
      coalesce(u.signup_pending_until > clock_timestamp(), false) \
      FROM platform_user u JOIN tenant eligibility ON eligibility.id=u.tenant_id LEFT JOIN identity_tenant_security t ON t.tenant_id=u.tenant_id \
      LEFT JOIN identity_user_security s ON s.tenant_id=u.tenant_id AND s.user_id=u.id \
      LEFT JOIN profile live ON live.tenant_id=u.tenant_id AND live.id=u.profile_id \
      LEFT JOIN identity_profile_security p ON p.tenant_id=u.tenant_id AND p.profile_id=u.profile_id \
      WHERE u.tenant_id=$1 AND u.id=$2",
    )
    .bind(tenant.as_uuid())
    .bind(user)
    .fetch_optional(conn)
    .await?;
    let Some((
        email,
        first_name,
        last_name,
        status,
        user_type,
        tenant_active,
        profile_id,
        incarnation,
        revision,
        tenant_epoch,
        user_epoch,
        profile_epoch,
        grant_epoch,
        user_changed,
        tenant_changed,
        signup_pending,
    )) = row
    else {
        return Ok(None);
    };
    let (Some(incarnation), Some(revision), Some(tenant_epoch), Some(user_epoch), Some(grant_epoch)) =
        (incarnation, revision, tenant_epoch, user_epoch, grant_epoch)
    else {
        return Err(sqlx::Error::Protocol("identity generation is unavailable".into()));
    };
    let profile_epoch = match (profile_id, profile_epoch) {
        (None, None) => 0,
        (Some(_), Some(epoch)) if epoch > 0 => epoch,
        _ => return Err(sqlx::Error::Protocol("invalid profile semantic pair".into())),
    };
    if revision <= 0 {
        return Err(sqlx::Error::Protocol("invalid identity coordination revision".into()));
    }
    let display_name = crate::me::display_name(
        first_name.as_deref(),
        last_name.as_deref(),
        email.as_deref().unwrap_or_default(),
    );
    Ok(Some(TargetProjection {
        tenant_id: tenant,
        user_id: user,
        email,
        display_name,
        first_name: first_name.filter(|s| !s.trim().is_empty()),
        status,
        user_status_changed_at: lifecycle_timestamp(user_changed)?,
        user_type,
        tenant_active,
        tenant_status_changed_at: lifecycle_timestamp(tenant_changed)?,
        profile_id,
        coordination: Coordination {
            incarnation,
            revision: revision.to_string(),
        },
        subject_generation: generation(
            incarnation,
            tenant.as_uuid(),
            user,
            tenant_epoch,
            user_epoch,
            profile_id.unwrap_or(Uuid::nil()),
            profile_epoch,
            grant_epoch,
        )?,
        signup_pending,
    }))
}

fn lifecycle_timestamp(microseconds: Option<i64>) -> Result<jiff::Timestamp, sqlx::Error> {
    microseconds
        .and_then(|value| jiff::Timestamp::from_microsecond(value).ok())
        .ok_or_else(|| sqlx::Error::Protocol("identity lifecycle timestamp is unavailable".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn semantic_stamp_is_fixed_canonical_and_aba_safe() {
        let ids = [Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7()];
        let stamp = generation(ids[0], ids[1], ids[2], 1, 1, ids[3], 1, 1).unwrap();
        let bytes = URL_SAFE_NO_PAD.decode(&stamp).unwrap();
        assert_eq!(bytes.len(), 97);
        assert_eq!(bytes[0], 1);
        assert!(!stamp.contains('='));
        assert_ne!(stamp, generation(ids[0], ids[1], ids[2], 1, 3, ids[3], 1, 1).unwrap());
        assert_ne!(stamp, generation(ids[0], ids[1], ids[2], 1, 1, ids[3], 3, 1).unwrap());
        assert_ne!(stamp, generation(ids[0], ids[1], ids[2], 1, 1, ids[3], 1, 3).unwrap());
        assert!(generation(Uuid::nil(), ids[1], ids[2], 1, 1, ids[3], 1, 1).is_err());
        assert!(generation(ids[0], ids[1], ids[2], 0, 1, ids[3], 1, 1).is_err());
        let absent = generation(ids[0], ids[1], ids[2], 1, 1, Uuid::nil(), 0, 1).unwrap();
        assert_eq!(URL_SAFE_NO_PAD.decode(absent).unwrap().len(), 97);
        assert!(generation(ids[0], ids[1], ids[2], 1, 1, Uuid::nil(), 1, 1).is_err());
        assert!(generation(ids[0], ids[1], ids[2], 1, 1, ids[3], 0, 1).is_err());
    }
    #[test]
    fn stored_generation_validation_is_canonical_target_bound_and_rejects_partial_pairs() {
        let tenant = Uuid::now_v7();
        let user = Uuid::now_v7();
        let value = generation(Uuid::now_v7(), tenant, user, 1, 1, Uuid::now_v7(), 1, 1).unwrap();
        assert!(generation_matches(&value, tenant, user));
        assert!(!generation_matches(&value, Uuid::now_v7(), user));
        assert!(!generation_matches(&value, tenant, Uuid::now_v7()));
        assert!(!generation_matches(&format!("{value}="), tenant, user));
        assert!(!generation_matches(&value[..129], tenant, user));
        for range in [1..17, 49..57, 57..65, 65..81, 81..89, 89..97] {
            let mut raw = URL_SAFE_NO_PAD.decode(&value).unwrap();
            raw[range].fill(0);
            assert!(!generation_matches(&URL_SAFE_NO_PAD.encode(raw), tenant, user));
        }
        let absent = generation(Uuid::now_v7(), tenant, user, 1, 1, Uuid::nil(), 0, 1).unwrap();
        assert!(generation_matches(&absent, tenant, user));
    }
}
