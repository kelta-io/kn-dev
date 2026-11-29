//! A user's device sessions (kn-dev spec p8/03 R21, R22): the live grants with a refresh family,
//! newest use first. Connected apps' grants (`kca_…`) are not device sessions: they are listed
//! in `I/app-consents` and `I/connected-app-grants`.

use jiff::Timestamp;
use kn_db::TenantTx;
use sqlx::Row;
use uuid::Uuid;

use super::ts;

/// One device session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceSession {
    /// The grant id.
    pub id: Uuid,
    /// Its user.
    pub user_id: Uuid,
    /// Its client.
    pub client_id: String,
    /// The browser session's public id (the web shell's grants).
    pub session_sid: Option<Uuid>,
    /// The redeeming request's `User-Agent`, cut and cleaned (R12).
    pub user_agent: Option<String>,
    /// When it was made.
    pub created_at: Timestamp,
    /// Its redemption or latest rotation.
    pub last_used_at: Timestamp,
    /// The family's end.
    pub expires_at: Timestamp,
}

/// The columns every read selects, and the live rule (a literal: the SQL lint takes no built
/// string).
macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT id, user_id, client_id, session_sid, user_agent, \
             (extract(epoch FROM created_at) * 1000000)::bigint AS created_us, \
             (extract(epoch FROM last_used_at) * 1000000)::bigint AS used_us, \
             (extract(epoch FROM refresh_expires_at) * 1000000)::bigint AS expires_us \
             FROM identity.grant \
             WHERE tenant_id = $1 AND revoked_at IS NULL AND refresh_expires_at > now() \
             AND client_id NOT ILIKE 'kca\\_%' ",
            $rest
        )
    };
}

fn session(row: &sqlx::postgres::PgRow) -> Result<DeviceSession, sqlx::Error> {
    Ok(DeviceSession {
        id: row.try_get("id")?,
        user_id: row.try_get("user_id")?,
        client_id: row.try_get("client_id")?,
        session_sid: row.try_get("session_sid")?,
        user_agent: row.try_get("user_agent")?,
        created_at: ts(row.try_get("created_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
        last_used_at: ts(row.try_get("used_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
        expires_at: ts(row.try_get("expires_us")?).unwrap_or(Timestamp::UNIX_EPOCH),
    })
}

/// A page of `user`'s live sessions, `-lastUsedAt` then `-id`, after the cursor `after`.
///
/// # Errors
///
/// The database failed.
pub async fn page_of(
    tx: &mut TenantTx<'_>,
    user: Uuid,
    after: Option<(Timestamp, Uuid)>,
    limit: i64,
) -> Result<Vec<DeviceSession>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows = match after {
        None => {
            sqlx::query(select!("AND user_id = $2 ORDER BY last_used_at DESC, id DESC LIMIT $3"))
                .bind(tenant)
                .bind(user)
                .bind(limit)
                .fetch_all(tx.conn())
                .await?
        }
        Some((at, id)) => {
            sqlx::query(select!(
                "AND user_id = $2 \
                 AND (last_used_at, id) < (to_timestamp($4::double precision / 1000000), $5) \
                 ORDER BY last_used_at DESC, id DESC LIMIT $3"
            ))
            .bind(tenant)
            .bind(user)
            .bind(limit)
            .bind(super::micros_f64(at))
            .bind(id)
            .fetch_all(tx.conn())
            .await?
        }
    };
    rows.iter().map(session).collect()
}

/// One live session by its id, whoever's it is.
///
/// # Errors
///
/// The database failed.
pub async fn by_id(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<DeviceSession>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let row = sqlx::query(select!("AND id = $2"))
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    row.as_ref().map(session).transpose()
}
