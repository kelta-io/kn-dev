//! The rings' tables (kn-dev spec p4/02 C1, C3, C4): `module_signing_key` and
//! `module_signing_key_rotation`, platform tables only `kn_platform` reaches, in a
//! [`PlatformTx`]. **Security path.**
//!
//! Every write takes the purpose's transaction-scoped advisory lock first and reads the ring
//! again under it: [`fill`] adds a missing `current` and `next`, and [`rotate`] fills, then moves
//! the ring one step (or replaces it on an emergency) and records the rotation. Neither emits:
//! the caller enqueues `ConfigChanged` for `module-signing-keys` and the audit entry in the same
//! transaction.

use core_protection::FieldKeys;
use jiff::Timestamp;
use kn_db::PlatformTx;
use serde_json::Value;
use uuid::Uuid;

use crate::ring::{self, KeyError, Purpose, SealedKey, State, Stored};

/// The resource whose `ConfigChanged` reloads every replica's rings (rule 3).
pub const RESOURCE: &str = "module-signing-keys";

/// The rotation log's resource type.
pub const ROTATIONS: &str = "module-signing-key-rotations";

/// What caused a rotation (C25's `trigger`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// The background task `module signing rotation`.
    Schedule,
    /// `POST /{slug}/api/admin/module-signing-key-rotations`.
    Admin,
    /// `kn modules keys rotate`.
    Command,
}

impl Trigger {
    /// The stored and wire value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Schedule => "schedule",
            Self::Admin => "admin",
            Self::Command => "command",
        }
    }
}

/// One stored key. Its `Debug` leaves the envelope out.
#[derive(Clone, PartialEq, Eq)]
pub struct KeyRow {
    /// The row id.
    pub id: Uuid,
    /// Its ring.
    pub purpose: Purpose,
    /// The RFC 7638 thumbprint.
    pub kid: String,
    /// Its place in the ring.
    pub state: State,
    /// The public JWK.
    pub public_jwk: Value,
    /// The vault envelope.
    pub envelope: Vec<u8>,
    /// When it was generated.
    pub created_at: Timestamp,
    /// When it became `current`.
    pub activated_at: Option<Timestamp>,
    /// When it became `previous`.
    pub retired_at: Option<Timestamp>,
}

impl std::fmt::Debug for KeyRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyRow")
            .field("id", &self.id)
            .field("purpose", &self.purpose)
            .field("kid", &self.kid)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl KeyRow {
    /// What [`ring::open`] and [`ring::published`] check.
    pub fn stored(&self) -> Stored<'_> {
        Stored {
            id: self.id,
            purpose: self.purpose,
            kid: &self.kid,
            public_jwk: &self.public_jwk,
            envelope: &self.envelope,
        }
    }
}

/// One recorded rotation (C5's `module-signing-key-rotations`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rotation {
    /// The row id.
    pub id: Uuid,
    /// The ring.
    pub purpose: Purpose,
    /// Whether every stored key was replaced.
    pub emergency: bool,
    /// The operator's reason, at most 500 characters.
    pub reason: Option<String>,
    /// What caused it.
    pub trigger: Trigger,
    /// The key that now signs.
    pub activated_kid: String,
    /// The old `current`, now `previous`; `None` on an emergency.
    pub retired_kid: Option<String>,
    /// The keys deleted.
    pub discarded_kids: Vec<String>,
    /// The fresh `next`.
    pub next_kid: String,
    /// When.
    pub rotated_at: Timestamp,
    /// The platform admin; `None` for the schedule and the command.
    pub rotated_by: Option<Uuid>,
}

/// What a rotation asks.
#[derive(Clone, Debug)]
pub struct RotateRequest {
    /// The ring.
    pub purpose: Purpose,
    /// Replace every stored key (C3).
    pub emergency: bool,
    /// The operator's reason.
    pub reason: Option<String>,
    /// What caused it.
    pub trigger: Trigger,
    /// The platform admin.
    pub rotated_by: Option<Uuid>,
    /// `modules.signing.min-rotation-interval-seconds`.
    pub min_interval_seconds: i64,
}

/// Why a ring was not filled or rotated.
#[derive(Debug, thiserror::Error)]
pub enum RingError {
    /// A non-emergency rotation less than the minimum interval after the last (`409`
    /// `ROTATION_TOO_SOON`).
    #[error("the ring rotated less than the minimum interval ago")]
    TooSoon,
    /// A key could not be generated or sealed.
    #[error(transparent)]
    Key(#[from] KeyError),
    /// The database.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// The columns of a [`RawKey`].
macro_rules! key_columns {
    () => {
        "id, purpose, kid, state, public_jwk::text, envelope, \
         (EXTRACT(EPOCH FROM created_at) * 1000000)::bigint, \
         (EXTRACT(EPOCH FROM activated_at) * 1000000)::bigint, \
         (EXTRACT(EPOCH FROM retired_at) * 1000000)::bigint"
    };
}

type RawKey = (
    Uuid,
    String,
    String,
    String,
    String,
    Vec<u8>,
    i64,
    Option<i64>,
    Option<i64>,
);

fn micros(value: i64) -> Timestamp {
    Timestamp::from_microsecond(value).unwrap_or(Timestamp::UNIX_EPOCH)
}

fn key_row(raw: RawKey) -> Result<KeyRow, sqlx::Error> {
    let (id, purpose, kid, state, jwk, envelope, created, activated, retired) = raw;
    let corrupt = |what: &str| sqlx::Error::Protocol(format!("module_signing_key {id}: {what}"));
    Ok(KeyRow {
        id,
        purpose: Purpose::parse(&purpose).ok_or_else(|| corrupt("purpose"))?,
        kid,
        state: State::parse(&state).ok_or_else(|| corrupt("state"))?,
        public_jwk: serde_json::from_str(&jwk).map_err(|_| corrupt("public_jwk"))?,
        envelope,
        created_at: micros(created),
        activated_at: activated.map(micros),
        retired_at: retired.map(micros),
    })
}

/// The purpose's advisory lock (C3): every write to a ring takes it first.
pub async fn lock(tx: &mut PlatformTx<'_>, purpose: Purpose) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('kn-core/module-signing:' || $1, 0))")
        .bind(purpose.as_str())
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// The purpose's advisory lock if it is free: the schedule's replica that does not get it does
/// nothing (C3 (a)).
pub async fn try_lock(tx: &mut PlatformTx<'_>, purpose: Purpose) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended('kn-core/module-signing:' || $1, 0))")
        .bind(purpose.as_str())
        .fetch_one(tx.conn())
        .await
}

/// The ring of `purpose`, `next` first, then `current`, then `previous` (C6's order).
pub async fn ring(tx: &mut PlatformTx<'_>, purpose: Purpose) -> Result<Vec<KeyRow>, sqlx::Error> {
    let raw: Vec<RawKey> = sqlx::query_as(concat!(
        "SELECT ",
        key_columns!(),
        " FROM module_signing_key WHERE purpose = $1 \
         ORDER BY array_position(ARRAY['next', 'current', 'previous'], state)"
    ))
    .bind(purpose.as_str())
    .fetch_all(tx.conn())
    .await?;
    raw.into_iter().map(key_row).collect()
}

/// Every stored key, by purpose and then by state (the admin list).
pub async fn all(tx: &mut PlatformTx<'_>) -> Result<Vec<KeyRow>, sqlx::Error> {
    let raw: Vec<RawKey> = sqlx::query_as(concat!(
        "SELECT ",
        key_columns!(),
        " FROM module_signing_key \
         ORDER BY purpose, array_position(ARRAY['next', 'current', 'previous'], state)"
    ))
    .fetch_all(tx.conn())
    .await?;
    raw.into_iter().map(key_row).collect()
}

/// The key `id`.
pub async fn by_id(tx: &mut PlatformTx<'_>, id: Uuid) -> Result<Option<KeyRow>, sqlx::Error> {
    let raw: Option<RawKey> = sqlx::query_as(concat!(
        "SELECT ",
        key_columns!(),
        " FROM module_signing_key WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    raw.map(key_row).transpose()
}

async fn insert(tx: &mut PlatformTx<'_>, purpose: Purpose, state: State, key: &SealedKey) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO module_signing_key (id, purpose, kid, state, public_jwk, envelope, activated_at) \
         VALUES ($1, $2, $3, $4, $5::jsonb, $6, CASE WHEN $4 = 'current' THEN now() END)",
    )
    .bind(key.id)
    .bind(purpose.as_str())
    .bind(&key.kid)
    .bind(state.as_str())
    .bind(key.public_jwk.to_string())
    .bind(key.envelope.as_slice())
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Deletes the key `id`.
pub async fn delete(tx: &mut PlatformTx<'_>, id: Uuid) -> Result<bool, sqlx::Error> {
    let done = sqlx::query("DELETE FROM module_signing_key WHERE id = $1")
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected() > 0)
}

/// Replaces the envelope of `id` (`kn protection rewrap`): the key and its timestamps stay.
pub async fn reseal(tx: &mut PlatformTx<'_>, id: Uuid, envelope: &[u8]) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE module_signing_key SET envelope = $2 WHERE id = $1")
        .bind(id)
        .bind(envelope)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// The vault key ids the rows are sealed under, as 16 hex digits, with their counts (`kn
/// protection status`, C2). The key id is the envelope's bytes 3–10 (`core_vault::claimed_kid`).
pub async fn envelope_kid_counts(tx: &mut PlatformTx<'_>) -> Result<Vec<(String, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT encode(substring(envelope FROM 4 FOR 8), 'hex'), count(*) FROM module_signing_key \
         GROUP BY 1 ORDER BY 1",
    )
    .fetch_all(tx.conn())
    .await
}

/// C4's fill step, under the purpose's lock (taken here): a missing `current` and a missing
/// `next` are generated and sealed. The `kid`s it added, `current` first.
pub async fn fill(tx: &mut PlatformTx<'_>, keys: &FieldKeys, purpose: Purpose) -> Result<Vec<String>, RingError> {
    lock(tx, purpose).await?;
    let present: Vec<State> = ring(tx, purpose).await?.into_iter().map(|row| row.state).collect();
    let mut added = Vec::new();
    for state in [State::Current, State::Next] {
        if !present.contains(&state) {
            let (sealed, _) = ring::generate(keys, purpose)?;
            insert(tx, purpose, state, &sealed).await?;
            added.push(sealed.kid);
        }
    }
    Ok(added)
}

/// When the purpose last rotated, of any kind (C3's minimum interval).
pub async fn last_rotated_at(tx: &mut PlatformTx<'_>, purpose: Purpose) -> Result<Option<Timestamp>, sqlx::Error> {
    let at: Option<i64> = sqlx::query_scalar(
        "SELECT (EXTRACT(EPOCH FROM max(created_at)) * 1000000)::bigint \
         FROM module_signing_key_rotation WHERE purpose = $1",
    )
    .bind(purpose.as_str())
    .fetch_one(tx.conn())
    .await?;
    Ok(at.map(micros))
}

/// Whether the purpose rotated less than `min_interval_seconds` ago, on the database's clock.
async fn too_soon(tx: &mut PlatformTx<'_>, purpose: Purpose, min_interval_seconds: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM module_signing_key_rotation WHERE purpose = $1 \
         AND created_at > now() - make_interval(secs => $2))",
    )
    .bind(purpose.as_str())
    .bind(min_interval_seconds as f64)
    .fetch_one(tx.conn())
    .await
}

/// C3: one rotation of `request.purpose`, under its lock, after [`fill`]. A normal rotation
/// deletes `previous`, makes `current` `previous` and `next` `current`, and generates a fresh
/// `next`; an emergency deletes all three and generates a fresh `current` and `next`. The
/// rotation is recorded; the caller emits and audits in the same transaction.
pub async fn rotate(tx: &mut PlatformTx<'_>, keys: &FieldKeys, request: &RotateRequest) -> Result<Rotation, RingError> {
    let purpose = request.purpose;
    fill(tx, keys, purpose).await?;
    if !request.emergency && too_soon(tx, purpose, request.min_interval_seconds).await? {
        return Err(RingError::TooSoon);
    }
    let rows = ring(tx, purpose).await?;
    let kid_of = |state: State| rows.iter().find(|row| row.state == state).map(|row| row.kid.clone());
    let (activated_kid, retired_kid, discarded_kids, next_kid) = if request.emergency {
        for row in &rows {
            delete(tx, row.id).await?;
        }
        let (current, _) = ring::generate(keys, purpose)?;
        insert(tx, purpose, State::Current, &current).await?;
        let (next, _) = ring::generate(keys, purpose)?;
        insert(tx, purpose, State::Next, &next).await?;
        let discarded = rows.iter().map(|row| row.kid.clone()).collect();
        (current.kid, None, discarded, next.kid)
    } else {
        let previous = kid_of(State::Previous);
        sqlx::query("DELETE FROM module_signing_key WHERE purpose = $1 AND state = 'previous'")
            .bind(purpose.as_str())
            .execute(tx.conn())
            .await?;
        sqlx::query(
            "UPDATE module_signing_key SET state = 'previous', retired_at = now() \
             WHERE purpose = $1 AND state = 'current'",
        )
        .bind(purpose.as_str())
        .execute(tx.conn())
        .await?;
        sqlx::query(
            "UPDATE module_signing_key SET state = 'current', activated_at = now() \
             WHERE purpose = $1 AND state = 'next'",
        )
        .bind(purpose.as_str())
        .execute(tx.conn())
        .await?;
        let (next, _) = ring::generate(keys, purpose)?;
        insert(tx, purpose, State::Next, &next).await?;
        let activated = kid_of(State::Next).unwrap_or_default();
        (
            activated,
            kid_of(State::Current),
            previous.into_iter().collect(),
            next.kid,
        )
    };
    let id = Uuid::now_v7();
    let rotated_at: i64 = sqlx::query_scalar(
        "INSERT INTO module_signing_key_rotation (id, purpose, emergency, reason, trigger, activated_kid, \
         retired_kid, discarded_kids, next_kid, rotated_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
         RETURNING (EXTRACT(EPOCH FROM created_at) * 1000000)::bigint",
    )
    .bind(id)
    .bind(purpose.as_str())
    .bind(request.emergency)
    .bind(request.reason.as_deref())
    .bind(request.trigger.as_str())
    .bind(&activated_kid)
    .bind(retired_kid.as_deref())
    .bind(&discarded_kids)
    .bind(&next_kid)
    .bind(request.rotated_by)
    .fetch_one(tx.conn())
    .await?;
    Ok(Rotation {
        id,
        purpose,
        emergency: request.emergency,
        reason: request.reason.clone(),
        trigger: request.trigger,
        activated_kid,
        retired_kid,
        discarded_kids,
        next_kid,
        rotated_at: micros(rotated_at),
        rotated_by: request.rotated_by,
    })
}

/// The columns of a [`RawRotation`].
macro_rules! rotation_columns {
    () => {
        "id, purpose, emergency, reason, trigger, activated_kid, retired_kid, \
         discarded_kids, next_kid, (EXTRACT(EPOCH FROM created_at) * 1000000)::bigint, rotated_by"
    };
}

type RawRotation = (
    Uuid,
    String,
    bool,
    Option<String>,
    String,
    String,
    Option<String>,
    Vec<String>,
    String,
    i64,
    Option<Uuid>,
);

fn rotation_row(raw: RawRotation) -> Result<Rotation, sqlx::Error> {
    let (id, purpose, emergency, reason, trigger, activated_kid, retired_kid, discarded_kids, next_kid, at, by) = raw;
    let corrupt = |what: &str| sqlx::Error::Protocol(format!("module_signing_key_rotation {id}: {what}"));
    let trigger = match trigger.as_str() {
        "schedule" => Trigger::Schedule,
        "admin" => Trigger::Admin,
        "command" => Trigger::Command,
        _ => return Err(corrupt("trigger")),
    };
    Ok(Rotation {
        id,
        purpose: Purpose::parse(&purpose).ok_or_else(|| corrupt("purpose"))?,
        emergency,
        reason,
        trigger,
        activated_kid,
        retired_kid,
        discarded_kids,
        next_kid,
        rotated_at: micros(at),
        rotated_by: by,
    })
}

/// Every recorded rotation, newest first.
pub async fn rotations(tx: &mut PlatformTx<'_>) -> Result<Vec<Rotation>, sqlx::Error> {
    let raw: Vec<RawRotation> = sqlx::query_as(concat!(
        "SELECT ",
        rotation_columns!(),
        " FROM module_signing_key_rotation ORDER BY created_at DESC, id DESC"
    ))
    .fetch_all(tx.conn())
    .await?;
    raw.into_iter().map(rotation_row).collect()
}

/// The rotation `id`.
pub async fn rotation(tx: &mut PlatformTx<'_>, id: Uuid) -> Result<Option<Rotation>, sqlx::Error> {
    let raw: Option<RawRotation> = sqlx::query_as(concat!(
        "SELECT ",
        rotation_columns!(),
        " FROM module_signing_key_rotation WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    raw.map(rotation_row).transpose()
}
