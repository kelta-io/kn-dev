//! Protected browser enrollment storage in the notification registry (P6.14 R2/R3/R7).
//! Core owns the tenant vault DEK; native delivery must never read these subscription rows.
use core_protection::FieldKeys;
use core_vault::{
    Sealed,
    web_push::{Enrollment, StoredBinding, Subscription},
};
use kn_db::TenantTx;
use sqlx::Row as _;
use uuid::Uuid;

/// The common registry cap for native and browser devices. Keep aligned with kn-notify.
const MAX_DEVICES_PER_USER: i64 = 20;

/// Database persistence failures are static; no SQL diagnostic contains subscription material.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Store is absent, migration is incomplete or a database/protection error occurred.
    #[error("browser device storage unavailable")]
    Unavailable,
    /// Signed scope, member, key or registration differs from the authorized current binding.
    #[error("browser device enrollment refused")]
    Refused,
    /// The browser subscribed with a key version that is not the app's current one (R2).
    #[error("browser key version is not current")]
    Stale,
    /// The member's shared device limit has been reached.
    #[error("push device limit reached")]
    Limit,
}
impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::Unavailable
    }
}

/// Only the signed member/app and validated current key may authorize enrollment.
/// This is an internal transaction boundary, not a public route: the calling service must verify
/// the signed caller and provider DNS policy before using the registry. The registry validates
/// the live current key itself while holding the app and key locks.
pub struct Registration<'a> {
    /// Signed active member id.
    pub member: Uuid,
    /// Signed connected-app claim.
    pub caller_app: &'a str,
    /// Requested version from the browser.
    pub key_version: &'a str,
    /// Requested application id, which must equal the signed claim.
    pub app_id: &'a str,
    /// Browser subscription already checked against exact approved provider origins and DNS.
    pub subscription: &'a Subscription,
    /// The locale validated by the notification API.
    pub locale: &'a str,
}

/// Device identity and enrollment revision are opaque, safe metadata. The endpoint digest and
/// browser secret are never returned to the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Registered {
    /// Stable device id.
    pub id: Uuid,
    /// Fresh revision used to fence subsequent removal.
    pub revision: Uuid,
    /// Exact VAPID credential validated within this transaction.
    pub credential_id: Uuid,
    /// Whether this operation allocated a new device id.
    pub created: bool,
    /// A prior device on this exact endpoint belonged to another member.
    pub moved: bool,
}

/// True when kn-notify's independent migration has introduced the encrypted registry columns.
/// An older or absent notify schema cannot contain web rows. A partial/broken newer schema
/// returns a database failure when accessed, never an empty count or successful registration.
pub(crate) async fn available(tx: &mut TenantTx<'_>) -> Result<bool, Error> {
    Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_attribute WHERE attrelid=to_regclass('notify.push_device') AND attname='web_envelope' AND NOT attisdropped)")
        .fetch_one(tx.conn()).await?)
}

/// Persist a fresh revision under the tenant's vault DEK. Serializes with native registration on
/// the same member cap; a separate endpoint lock prevents two owners from racing for one row.
/// The stable device id is allocated only while the endpoint lock is held. Fresh ciphertext is
/// sealed against the chosen member and revision, including when the endpoint changes owner.
pub async fn register(tx: &mut TenantTx<'_>, keys: &FieldKeys, input: Registration<'_>) -> Result<Registered, Error> {
    register_with_cache(tx, keys, input, false).await
}

/// The signed enrollment authority prewarms the key cache outside the transaction, then uses
/// synchronous protected operations under the app, member and endpoint fences.
pub(super) async fn register_cached(
    tx: &mut TenantTx<'_>,
    keys: &FieldKeys,
    input: Registration<'_>,
) -> Result<Registered, Error> {
    register_with_cache(tx, keys, input, true).await
}

async fn register_with_cache(
    tx: &mut TenantTx<'_>,
    keys: &FieldKeys,
    input: Registration<'_>,
    cached: bool,
) -> Result<Registered, Error> {
    if !available(tx).await? {
        return Err(Error::Unavailable);
    }
    if input.caller_app != input.app_id {
        return Err(Error::Refused);
    }
    let tenant = tx.tenant().as_uuid();
    let member: Option<Uuid> = sqlx::query_scalar("SELECT id FROM platform_user WHERE tenant_id=$1 AND id=$2 AND status='ACTIVE' AND user_type IN ('INTERNAL','PORTAL') FOR SHARE")
        .bind(tenant).bind(input.member).fetch_optional(tx.conn()).await?;
    if member.is_none() {
        return Err(Error::Refused);
    }
    let (credential_id, key) = super::web_push::current_key(tx, keys, input.app_id, cached).await?;
    if key.key_version != input.key_version {
        return Err(Error::Stale);
    }
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,7311))")
        .bind(format!("{tenant}/{}", input.member))
        .execute(tx.conn())
        .await?;
    let digest = Enrollment::digest(tenant, input.caller_app, input.subscription);
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,7312))")
        .bind(format!("{tenant}/{}/{digest}", input.caller_app))
        .execute(tx.conn())
        .await?;
    let existing: Option<(Uuid, Uuid)> = sqlx::query_as("SELECT id,user_id FROM notify.push_device WHERE tenant_id=$1 AND platform='web' AND app_id=$2 AND web_endpoint_digest=$3 FOR UPDATE")
        .bind(tenant).bind(input.caller_app).bind(&digest).fetch_optional(tx.conn()).await?;
    let others: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM notify.push_device WHERE tenant_id=$1 AND user_id=$2 AND ($3::uuid IS NULL OR id<>$3)")
        .bind(tenant).bind(input.member).bind(existing.map(|(id,_)| id)).fetch_one(tx.conn()).await?;
    if others >= MAX_DEVICES_PER_USER {
        return Err(Error::Limit);
    }
    let id = existing.map_or_else(Uuid::now_v7, |(id, _)| id);
    let revision = Uuid::now_v7();
    let enrollment =
        Enrollment::new(tenant, input.member, id, revision, &key, input.subscription).map_err(|_| Error::Refused)?;
    let sealed = if cached {
        enrollment.seal_cached(keys, input.subscription)
    } else {
        enrollment.seal(keys, input.subscription).await
    }
    .map_err(|_| Error::Unavailable)?;
    if existing.is_some() {
        let changed = sqlx::query("UPDATE notify.push_device SET user_id=$3,locale=$5,web_revision=$6,web_key_version=$7,web_origin=$8,web_public_key=$9,web_envelope=$11,web_kid=$12,updated_at=clock_timestamp() WHERE id=$1 AND tenant_id=$2 AND app_id=$4 AND platform='web' AND web_endpoint_digest=$10")
            .bind(id).bind(tenant).bind(input.member).bind(input.caller_app).bind(input.locale)
            .bind(revision).bind(input.key_version).bind(&key.origin).bind(&key.public_key).bind(digest)
            .bind(&sealed.envelope).bind(sealed.dek.bytes().as_slice()).execute(tx.conn()).await?.rows_affected();
        if changed != 1 {
            return Err(Error::Unavailable);
        }
    } else {
        sqlx::query("INSERT INTO notify.push_device (id,tenant_id,user_id,platform,environment,app_id,locale,web_revision,web_key_version,web_origin,web_public_key,web_endpoint_digest,web_envelope,web_kid) VALUES ($1,$2,$3,'web','production',$4,$5,$6,$7,$8,$9,$10,$11,$12)")
            .bind(id).bind(tenant).bind(input.member).bind(input.caller_app).bind(input.locale)
            .bind(revision).bind(input.key_version).bind(&key.origin).bind(&key.public_key).bind(digest)
            .bind(&sealed.envelope).bind(sealed.dek.bytes().as_slice()).execute(tx.conn()).await?;
    }
    Ok(Registered {
        id,
        revision,
        credential_id,
        created: existing.is_none(),
        moved: existing.is_some_and(|(_, previous)| previous != input.member),
    })
}

/// A browser device's served metadata, with no endpoint, digest, DH point, auth or envelope.
#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct Device {
    /// Stable device id.
    pub id: Uuid,
    /// VAPID key version at enrollment.
    pub key_version: String,
    /// Browser app locale.
    pub locale: String,
    /// Created microseconds from the epoch.
    pub created_us: i64,
    /// Updated microseconds from the epoch.
    pub updated_us: i64,
}

/// Exact signed member/app view for the future public device listing route.
pub async fn list(tx: &mut TenantTx<'_>, member: Uuid, app_id: &str) -> Result<Vec<Device>, Error> {
    Ok(sqlx::query_as("SELECT id,web_key_version AS key_version,locale,(extract(epoch FROM created_at)*1000000)::bigint AS created_us,(extract(epoch FROM updated_at)*1000000)::bigint AS updated_us FROM notify.push_device WHERE tenant_id=$1 AND user_id=$2 AND app_id=$3 AND platform='web' ORDER BY created_at,id")
        .bind(tx.tenant().as_uuid()).bind(member).bind(app_id).fetch_all(tx.conn()).await?)
}

/// Revoke the signed member's device of the exact app. Unlike the delivery-prune fence this
/// intentionally removes the current revision upon explicit fresh user consent withdrawal.
pub async fn unregister(tx: &mut TenantTx<'_>, member: Uuid, app_id: &str, id: Uuid) -> Result<bool, Error> {
    Ok(sqlx::query(
        "DELETE FROM notify.push_device WHERE tenant_id=$1 AND user_id=$2 AND app_id=$3 AND id=$4 AND platform='web'",
    )
    .bind(tx.tenant().as_uuid())
    .bind(member)
    .bind(app_id)
    .bind(id)
    .execute(tx.conn())
    .await?
    .rows_affected()
        == 1)
}

/// Remove only the exact revision the provider called gone. Never remove a newly enrolled
/// revision, a different owner's row, or any native device.
pub async fn prune(tx: &mut TenantTx<'_>, member: Uuid, app_id: &str, id: Uuid, revision: Uuid) -> Result<bool, Error> {
    Ok(sqlx::query("DELETE FROM notify.push_device WHERE tenant_id=$1 AND user_id=$2 AND app_id=$3 AND id=$4 AND web_revision=$5 AND platform='web'")
        .bind(tx.tenant().as_uuid()).bind(member).bind(app_id).bind(id).bind(revision).execute(tx.conn()).await?.rows_affected()==1)
}

/// One browser device exactly as it was enrolled, for a delivery (kn-dev spec p6/14 R13): the row
/// of this member, device and revision while the member is an active person of the tenant. The
/// envelope is opened only against this binding.
pub(super) async fn enrolled(
    tx: &mut TenantTx<'_>,
    member: Uuid,
    device: Uuid,
    revision: Uuid,
) -> Result<Option<SealedDevice>, Error> {
    if !available(tx).await? {
        return Ok(None);
    }
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query("SELECT d.id,d.user_id,d.app_id,d.web_revision,d.web_key_version,d.web_origin,d.web_public_key,d.web_endpoint_digest,d.web_envelope FROM notify.push_device d JOIN platform_user u ON u.tenant_id=d.tenant_id AND u.id=d.user_id AND u.status='ACTIVE' AND u.user_type IN ('INTERNAL','PORTAL') WHERE d.tenant_id=$1 AND d.user_id=$2 AND d.id=$3 AND d.web_revision=$4 AND d.platform='web'")
        .bind(tenant).bind(member).bind(device).bind(revision).fetch_optional(tx.conn()).await?;
    row.as_ref().map(|row| sealed_device(tenant, row)).transpose()
}

fn sealed_device(tenant: Uuid, row: &sqlx::postgres::PgRow) -> Result<SealedDevice, Error> {
    let id: Uuid = row.try_get("id")?;
    let revision: Uuid = row.try_get("web_revision")?;
    Ok(SealedDevice {
        id,
        revision,
        binding: StoredBinding {
            tenant,
            member: row.try_get("user_id")?,
            device: id,
            revision,
            app_id: row.try_get("app_id")?,
            key_version: row.try_get("web_key_version")?,
            origin: row.try_get("web_origin")?,
            public_key: row.try_get("web_public_key")?,
            endpoint_digest: row.try_get("web_endpoint_digest")?,
        },
        envelope: row.try_get("web_envelope")?,
    })
}

/// Protected device counts by DEK. These lines participate in destroy's in-use check.
pub(crate) async fn kid_counts(tx: &mut TenantTx<'_>) -> Result<Vec<(String, i64)>, Error> {
    if !available(tx).await? {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_as("SELECT encode(web_kid,'hex'),count(*) FROM notify.push_device WHERE tenant_id=$1 AND platform='web' GROUP BY 1 ORDER BY 1")
        .bind(tx.tenant().as_uuid()).fetch_all(tx.conn()).await?)
}

pub(crate) struct SealedDevice {
    pub id: Uuid,
    pub revision: Uuid,
    pub binding: StoredBinding,
    pub envelope: Vec<u8>,
}

/// Lock one bounded batch of rows sealed under an old DEK, without returning any secret.
pub(crate) async fn off_current(
    tx: &mut TenantTx<'_>,
    after: Uuid,
    current: &[u8],
    limit: i64,
) -> Result<Vec<SealedDevice>, Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query("SELECT id,user_id,app_id,web_revision,web_key_version,web_origin,web_public_key,web_endpoint_digest,web_envelope FROM notify.push_device WHERE tenant_id=$1 AND platform='web' AND id>$2 AND web_kid<>$3 ORDER BY id LIMIT $4 FOR UPDATE SKIP LOCKED")
        .bind(tenant).bind(after).bind(current).bind(limit).fetch_all(tx.conn()).await?;
    rows.iter().map(|row| sealed_device(tenant, row)).collect()
}

pub(crate) async fn reseal(tx: &mut TenantTx<'_>, id: Uuid, revision: Uuid, sealed: &Sealed) -> Result<(), Error> {
    let changed = sqlx::query("UPDATE notify.push_device SET web_envelope=$4,web_kid=$5 WHERE tenant_id=$1 AND id=$2 AND platform='web' AND web_revision=$3")
        .bind(tx.tenant().as_uuid()).bind(id).bind(revision).bind(&sealed.envelope).bind(sealed.dek.bytes().as_slice()).execute(tx.conn()).await?.rows_affected();
    if changed != 1 {
        return Err(Error::Unavailable);
    }
    Ok(())
}

pub(crate) async fn count_off_current(tx: &mut TenantTx<'_>, current: &[u8]) -> Result<i64, Error> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM notify.push_device WHERE tenant_id=$1 AND platform='web' AND web_kid<>$2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(current)
    .fetch_one(tx.conn())
    .await?)
}
