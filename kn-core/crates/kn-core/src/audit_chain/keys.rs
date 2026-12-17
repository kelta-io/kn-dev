//! The `audit_signing_key` ring (kn-dev spec p10/19 R27): platform rows, ES256 pairs whose private
//! half is sealed in the vault envelope with the `kid` in its binding, exactly one `ACTIVE`.
//! Read per use from the table, never cached, so no replica can serve a stale ring (rule 3). A
//! rotation retires the old key and never deletes its public half. **Security path.**

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use core_protection::FieldKeys;
use core_protection::vault::VaultScope;
use core_vault::{BindingDigest, SecretValue, Slot};
use jiff::Timestamp;
use kn_config::Secret;
use kn_db::{Db, PlatformTx};
use kn_jose::SigningKey;
use serde_json::{Value, json};
use uuid::Uuid;

/// The vault type key of a signing key's envelope.
pub const CREDENTIAL_TYPE: &str = "kn-core/audit-signing-key";
const MEMBER: &str = "pkcs8";
const MAX_SECRET_BYTES: usize = 1024;
const LABEL: &str = "audit-signing-keys";

/// Why a key could not be made, opened or used.
#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    /// The database failed.
    #[error("audit signing key: {0}")]
    Db(String),
    /// The key could not be generated.
    #[error("audit signing key: generate failed")]
    Generate,
    /// The key could not be sealed.
    #[error("audit signing key: seal failed")]
    Seal,
    /// The private half does not open (the vault key is revoked or the row was moved): sealing stops.
    #[error("audit signing key {0} does not open")]
    Open(String),
}

impl From<sqlx::Error> for KeyError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<kn_db::DbError> for KeyError {
    fn from(e: kn_db::DbError) -> Self {
        Self::Db(e.to_string())
    }
}

/// A stored key without its private half (what `GET /api/audit-signing-keys` serves).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicKeyRow {
    /// The RFC 7638 thumbprint.
    pub kid: String,
    /// The public JWK.
    pub public_jwk: Value,
    /// `ACTIVE` or `RETIRED`.
    pub state: String,
    /// When it was created.
    pub created_at: Timestamp,
    /// When it was retired.
    pub retired_at: Option<Timestamp>,
}

/// The signing key that seals now. Its `Debug` names the `kid` only.
pub struct ActiveKey {
    /// The `kid`.
    pub kid: String,
    /// The key.
    pub key: SigningKey,
}

impl std::fmt::Debug for ActiveKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActiveKey")
            .field("kid", &self.kid)
            .finish_non_exhaustive()
    }
}

/// The row id a `kid` seals under: derived, so a row moved to another `kid` does not open.
fn credential_id(kid: &str) -> Uuid {
    Uuid::new_v5(&Uuid::NAMESPACE_OID, kid.as_bytes())
}

fn slot(kid: &str) -> Slot<'static> {
    let binding = BTreeMap::from([("kid".to_owned(), kid.to_owned())]);
    Slot {
        scope: VaultScope::Platform,
        credential: credential_id(kid),
        credential_type: CREDENTIAL_TYPE,
        binding: BindingDigest::of(&binding),
    }
}

fn generate(keys: &FieldKeys) -> Result<(String, Value, Vec<u8>), KeyError> {
    let (key, pkcs8) = SigningKey::generate().map_err(|_| KeyError::Generate)?;
    let secret: SecretValue = Secret::new(json!({ MEMBER: URL_SAFE_NO_PAD.encode(pkcs8.expose()) }));
    let envelope = core_vault::seal_cached(keys, &slot(key.kid()), &secret, MAX_SECRET_BYTES)
        .map(|sealed| sealed.envelope)
        .map_err(|_| KeyError::Seal)?;
    let jwk = serde_json::to_value(key.public_key().jwk()).unwrap_or(Value::Null);
    Ok((key.kid().to_owned(), jwk, envelope))
}

fn open(keys: &FieldKeys, kid: &str, envelope: &[u8]) -> Result<SigningKey, KeyError> {
    let secret = core_vault::open_cached(keys, &slot(kid), envelope).map_err(|_| KeyError::Open(kid.to_owned()))?;
    let encoded = secret
        .expose()
        .get(MEMBER)
        .and_then(Value::as_str)
        .ok_or_else(|| KeyError::Open(kid.to_owned()))?;
    let der = URL_SAFE_NO_PAD
        .decode(encoded)
        .map(Secret::new)
        .map_err(|_| KeyError::Open(kid.to_owned()))?;
    let key = SigningKey::from_pkcs8(&der).map_err(|_| KeyError::Open(kid.to_owned()))?;
    if key.kid() != kid {
        return Err(KeyError::Open(kid.to_owned()));
    }
    Ok(key)
}

const LOCK: &str = "SELECT pg_advisory_xact_lock(hashtextextended('audit-signing-key', 0))";
const ACTIVE: &str = "SELECT kid, wrapped_private, (extract(epoch FROM created_at) * 1000000)::bigint \
     FROM audit_signing_key WHERE state = 'ACTIVE'";
const INSERT: &str =
    "INSERT INTO audit_signing_key (kid, public_jwk, wrapped_private, state, id) VALUES ($1, $2, $3, 'ACTIVE', $4)";

async fn active_row(tx: &mut PlatformTx<'_>) -> Result<Option<(String, Vec<u8>, i64)>, sqlx::Error> {
    sqlx::query_as(ACTIVE).fetch_optional(tx.conn()).await
}

/// Fills the key cache with the platform's vault keys before a transaction seals or opens a key
/// (kn-dev spec p10/18 R16). A failure surfaces as the seal or open that needs the key.
async fn warm(keys: &FieldKeys) {
    let _ = keys
        .ensure_seal(core_protection::Owner::Platform, core_protection::PURPOSE_VAULT)
        .await;
    let _ = keys.ensure_owner(core_protection::Owner::Platform).await;
}

/// The active key, made if the ring is empty (the first seal of a deployment).
pub async fn active(db: &Db, keys: &FieldKeys) -> Result<ActiveKey, KeyError> {
    warm(keys).await;
    let mut tx = db.begin_platform(LABEL).await?;
    sqlx::query(LOCK).execute(tx.conn()).await?;
    let key = match active_row(&mut tx).await? {
        Some((kid, envelope, _)) => open(keys, &kid, &envelope)?,
        None => {
            let (kid, jwk, envelope) = generate(keys)?;
            sqlx::query(INSERT)
                .bind(&kid)
                .bind(&jwk)
                .bind(&envelope)
                .bind(Uuid::now_v7())
                .execute(tx.conn())
                .await?;
            open(keys, &kid, &envelope)?
        }
    };
    tx.commit().await?;
    Ok(ActiveKey {
        kid: key.kid().to_owned(),
        key,
    })
}

/// What a rotation did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rotated {
    /// The key that was retired.
    pub retired: String,
    /// The key that now signs.
    pub activated: String,
}

/// Rotates the active key when it is older than `max_age_days` (or `force`), retiring it and
/// keeping its public half. Returns what changed, `None` when the key is still young.
pub async fn rotate(db: &Db, keys: &FieldKeys, max_age_days: u64, force: bool) -> Result<Option<Rotated>, KeyError> {
    warm(keys).await;
    let mut tx = db.begin_platform(LABEL).await?;
    sqlx::query(LOCK).execute(tx.conn()).await?;
    let Some((old, _, created_us)) = active_row(&mut tx).await? else {
        tx.rollback().await?;
        active(db, keys).await?;
        return Ok(None);
    };
    let age_us = Timestamp::now().as_microsecond().saturating_sub(created_us);
    let limit_us = i64::try_from(max_age_days)
        .unwrap_or(i64::MAX)
        .saturating_mul(86_400_000_000);
    if !force && age_us < limit_us {
        tx.rollback().await?;
        return Ok(None);
    }
    let (kid, jwk, envelope) = generate(keys)?;
    sqlx::query("UPDATE audit_signing_key SET state = 'RETIRED', retired_at = now() WHERE kid = $1")
        .bind(&old)
        .execute(tx.conn())
        .await?;
    sqlx::query(INSERT)
        .bind(&kid)
        .bind(&jwk)
        .bind(&envelope)
        .bind(Uuid::now_v7())
        .execute(tx.conn())
        .await?;
    tx.commit().await?;
    Ok(Some(Rotated {
        retired: old,
        activated: kid,
    }))
}

/// Every key's public half, newest first (`GET /api/audit-signing-keys`, the export's manifest).
pub async fn public_keys(db: &Db) -> Result<Vec<PublicKeyRow>, KeyError> {
    let mut tx = db.begin_platform(LABEL).await?;
    let rows: Vec<(String, Value, String, i64, Option<i64>)> = sqlx::query_as(
        "SELECT kid, public_jwk, state, (extract(epoch FROM created_at) * 1000000)::bigint, \
         (extract(epoch FROM retired_at) * 1000000)::bigint FROM audit_signing_key ORDER BY created_at DESC, kid",
    )
    .fetch_all(tx.conn())
    .await?;
    tx.rollback().await?;
    Ok(rows
        .into_iter()
        .map(|(kid, public_jwk, state, created, retired)| PublicKeyRow {
            kid,
            public_jwk,
            state,
            created_at: Timestamp::from_microsecond(created).unwrap_or(Timestamp::UNIX_EPOCH),
            retired_at: retired.and_then(|us| Timestamp::from_microsecond(us).ok()),
        })
        .collect())
}

/// `core.audit.rotate-signing-key` (R27): a platform-scope job that rotates a key older than
/// `audit.chain.signing-key-max-age-days`.
pub const ROTATE_TYPE: &str = "core.audit.rotate-signing-key";
/// The setting.
pub const MAX_AGE_KEY: &str = "audit.chain.signing-key-max-age-days";

/// The rotation job's handler.
pub struct Rotation {
    db: Db,
    settings: kn_settings::Settings,
    keys: std::sync::Arc<FieldKeys>,
}

impl Rotation {
    /// The handler.
    pub fn new(db: Db, settings: kn_settings::Settings, keys: std::sync::Arc<FieldKeys>) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self { db, settings, keys })
    }
}

impl core_jobs::run::TypeHandler for Rotation {
    fn run<'a>(
        &'a self,
        _run: core_jobs::run::TypeRun<'a>,
    ) -> futures::future::BoxFuture<'a, Result<core_jobs::run::TypeOutput, core_jobs::run::TypeFailure>> {
        Box::pin(async move {
            let days = self.settings.platform().u64_or(MAX_AGE_KEY, 365).clamp(30, 3650);
            match rotate(&self.db, &self.keys, days, false).await {
                Ok(rotated) => Ok(core_jobs::run::TypeOutput {
                    output: json!({"rotated": rotated.is_some(), "kid": rotated.map(|r| r.activated)}),
                    dry_run: Some(false),
                }),
                Err(KeyError::Open(kid)) => Err(core_jobs::run::TypeFailure::Failed(format!("{kid} does not open"))),
                Err(e) => Err(core_jobs::run::TypeFailure::Transient(e.to_string())),
            }
        })
    }
}
