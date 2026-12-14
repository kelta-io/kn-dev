//! The SQL of federated identities (kn-dev spec p5/06 → Federated identities):
//! `identity.federated_identity`. Every statement runs in the tenant's `TenantTx` and names its
//! tenant; a write takes the user lock, so a sign-in that links or uses a link and an unlink are
//! ordered (C14: an unlink that committed first wins). `subject` is read only to find a link and
//! never leaves this module in an answer of a route.

use jiff::Timestamp;
use kn_db::TenantTx;
use sqlx::Row;
use uuid::Uuid;

use super::{UserLock, ts};

/// `linked_via` of a link made on a verified email (link rule `verified-email`).
pub const VIA_VERIFIED_EMAIL: &str = "verified-email";
/// `linked_via` of a link made after the user's own password (link rule `confirm-password`).
pub const VIA_CONFIRM_PASSWORD: &str = "confirm-password";
/// `linked_via` of a link to the user just-in-time provisioning created (kn-dev spec p5/07).
pub const VIA_JIT: &str = "jit";

/// One link, as the routes and the sign-in read it (no `subject`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// The row.
    pub id: Uuid,
    /// The linked user.
    pub user_id: Uuid,
    /// The provider that made or last used it.
    pub provider: String,
    /// The IdP's issuer.
    pub issuer: String,
    /// `verified-email`, `confirm-password` or `jit`.
    pub linked_via: String,
    /// The user's email when it was made.
    pub email_at_link: String,
    /// When it was made.
    pub created_at: Timestamp,
    /// Its last sign-in.
    pub last_sign_in_at: Option<Timestamp>,
    /// (kn-dev spec p9/09 R35) The provider's node when the link was made; `None`: a tenant-wide
    /// provider. A provider uses the link only at its own node.
    pub org_node_id: Option<Uuid>,
}

/// The columns every read selects (a literal: the SQL lint takes no built string).
macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT id, user_id, provider, issuer, linked_via, email_at_link, org_node_id, \
             (extract(epoch FROM created_at) * 1000000)::bigint AS created_us, \
             (extract(epoch FROM last_sign_in_at) * 1000000)::bigint AS last_us \
             FROM identity.federated_identity ",
            $rest
        )
    };
}

fn link(row: &sqlx::postgres::PgRow) -> Result<Link, sqlx::Error> {
    Ok(Link {
        id: row.try_get("id")?,
        user_id: row.try_get("user_id")?,
        provider: row.try_get("provider")?,
        issuer: row.try_get("issuer")?,
        linked_via: row.try_get("linked_via")?,
        email_at_link: row.try_get("email_at_link")?,
        created_at: ts(row.try_get("created_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
        last_sign_in_at: ts(row.try_get("last_us")?),
        org_node_id: row.try_get("org_node_id")?,
    })
}

/// The link of (`issuer`, `subject`), if any (C10).
pub async fn by_subject(tx: &mut TenantTx<'_>, issuer: &str, subject: &str) -> Result<Option<Link>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(select!("WHERE tenant_id = $1 AND issuer = $2 AND subject = $3"))
        .bind(tenant)
        .bind(issuer)
        .bind(subject)
        .fetch_optional(tx.conn())
        .await?;
    row.as_ref().map(link).transpose()
}

/// The locked user's link of `issuer`, if any (C11 `already-linked`, D5).
pub async fn of_user_and_issuer(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    issuer: &str,
) -> Result<Option<Link>, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(select!("WHERE tenant_id = $1 AND user_id = $2 AND issuer = $3"))
        .bind(tenant)
        .bind(lock.user())
        .bind(issuer)
        .fetch_optional(tx.conn())
        .await?;
    row.as_ref().map(link).transpose()
}

/// One link by id (the routes: another tenant's is not found, RLS and the predicate).
pub async fn by_id(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Link>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(select!("WHERE tenant_id = $1 AND id = $2"))
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    row.as_ref().map(link).transpose()
}

/// `user`'s links, oldest first.
pub async fn of_user(tx: &mut TenantTx<'_>, user: Uuid) -> Result<Vec<Link>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = sqlx::query(select!("WHERE tenant_id = $1 AND user_id = $2 ORDER BY created_at, id"))
        .bind(tenant)
        .bind(user)
        .fetch_all(tx.conn())
        .await?;
    rows.iter().map(link).collect()
}

/// A new link of the locked user (C11, C12). `false`: (issuer, subject) or (issuer, user) is
/// already linked (a concurrent sign-in linked first; the caller refuses `already-linked`).
#[allow(clippy::too_many_arguments)]
pub async fn insert(
    tx: &mut TenantTx<'_>,
    lock: &UserLock,
    id: Uuid,
    provider: &str,
    issuer: &str,
    subject: &str,
    via: &str,
    email: &str,
    org_node: Option<Uuid>,
) -> Result<bool, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    // Kn-dev spec p9/09 R35: the provider's node (null: tenant-wide).
    let done = sqlx::query(
        "INSERT INTO identity.federated_identity \
         (id, tenant_id, user_id, provider, issuer, subject, linked_via, email_at_link, last_sign_in_at, org_node_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, now(), $9) ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(tenant)
    .bind(lock.user())
    .bind(provider)
    .bind(issuer)
    .bind(subject)
    .bind(via)
    .bind(email)
    .bind(org_node)
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Stamps a sign-in on the locked user's link `id` and rewrites `provider` (a new provider of the
/// same issuer finds the link, C14). `false`: the link is gone (an unlink committed first).
pub async fn signed_in(tx: &mut TenantTx<'_>, lock: &UserLock, id: Uuid, provider: &str) -> Result<bool, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "UPDATE identity.federated_identity SET last_sign_in_at = now(), provider = $4 \
         WHERE tenant_id = $1 AND user_id = $2 AND id = $3",
    )
    .bind(tenant)
    .bind(lock.user())
    .bind(id)
    .bind(provider)
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Removes the locked user's link `id`. `false`: none.
pub async fn delete(tx: &mut TenantTx<'_>, lock: &UserLock, id: Uuid) -> Result<bool, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query("DELETE FROM identity.federated_identity WHERE tenant_id = $1 AND user_id = $2 AND id = $3")
        .bind(tenant)
        .bind(lock.user())
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected() == 1)
}

/// Removes every link of the locked user (an anonymized user, spec p1/06). The count removed.
pub async fn delete_all(tx: &mut TenantTx<'_>, lock: &UserLock) -> Result<u64, sqlx::Error> {
    lock.check(tx)?;
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query("DELETE FROM identity.federated_identity WHERE tenant_id = $1 AND user_id = $2")
        .bind(tenant)
        .bind(lock.user())
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected())
}
