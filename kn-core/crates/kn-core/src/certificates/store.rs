//! The only Rust that names `custom_host_key`, `acme_account` and `acme_order_start`, and the
//! certificate columns of `custom_host_certificate` and `custom_host_revocation` this slice writes
//! (kn-dev spec p9/10 R6, R15–R18). Platform tables: every statement runs in a labelled
//! `PlatformTx` (C18); the tenant mirror on `org_node_domain` runs in the tenant's `TenantTx`.
//!
//! The keys are sealed in the vault's platform envelope (spec p4/02's pattern for module signing
//! keys): no tenant scope, never in `platform_credential`, so `/api/credentials` and the platform
//! credentials API never list them, and no flow or tenant read path can name them (R15).

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use core_protection::FieldKeys;
use core_protection::vault::VaultScope;
use core_vault::{BindingDigest, SecretValue, Slot};
use kn_config::Secret;
use kn_db::{DbError, PlatformTx, TenantTx};
use serde_json::{Value, json};
use uuid::Uuid;

/// The account key's vault type (R15).
pub const ACCOUNT_KEY_TYPE: &str = "kn-core/acme-account-key";
/// A certificate key's vault type (R15).
pub const TLS_KEY_TYPE: &str = "kn-core/custom-host-tls-key";
/// The sealed document's member.
const MEMBER: &str = "pkcs8";
/// A P-256 PKCS#8 document is under 200 bytes; the JSON around it stays under this.
const MAX_SECRET_BYTES: usize = 1024;
/// The claim's advisory lock class (`core_tenancy::domains::claim`): an order's start and store
/// serialize with a claim, a takeover and a release of the same host.
const HOST_LOCK: i64 = 1801;
/// The account's lock class (R15: "two jobs never create two").
const ACCOUNT_LOCK: i64 = 1803;
/// The hourly cap's lock class.
const CAP_LOCK: i64 = 1804;

/// Why a key did not seal or open.
#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    /// The vault refused to seal.
    #[error("the key could not be sealed")]
    Seal,
    /// The envelope did not open under its slot.
    #[error("the key could not be opened")]
    Open,
}

fn slot<'a>(id: Uuid, credential_type: &'a str, binding: &BTreeMap<String, String>) -> Slot<'a> {
    Slot {
        scope: VaultScope::Platform,
        credential: id,
        credential_type,
        binding: BindingDigest::of(binding),
    }
}

fn account_binding(directory: &str) -> BTreeMap<String, String> {
    BTreeMap::from([("directoryUrl".to_owned(), directory.to_owned())])
}

fn tls_binding(host: &str, generation: i64) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("generation".to_owned(), generation.to_string()),
        ("host".to_owned(), host.to_owned()),
    ])
}

fn seal(
    keys: &FieldKeys,
    id: Uuid,
    credential_type: &str,
    binding: &BTreeMap<String, String>,
    pkcs8: &Secret<Vec<u8>>,
) -> Result<Vec<u8>, KeyError> {
    let secret: SecretValue = Secret::new(json!({ MEMBER: URL_SAFE_NO_PAD.encode(pkcs8.expose()) }));
    core_vault::seal_cached(keys, &slot(id, credential_type, binding), &secret, MAX_SECRET_BYTES)
        .map(|sealed| sealed.envelope)
        .map_err(|_| KeyError::Seal)
}

fn open(
    keys: &FieldKeys,
    id: Uuid,
    credential_type: &str,
    binding: &BTreeMap<String, String>,
    envelope: &[u8],
) -> Result<Secret<Vec<u8>>, KeyError> {
    let secret =
        core_vault::open_cached(keys, &slot(id, credential_type, binding), envelope).map_err(|_| KeyError::Open)?;
    let encoded = secret
        .expose()
        .get(MEMBER)
        .and_then(Value::as_str)
        .ok_or(KeyError::Open)?;
    URL_SAFE_NO_PAD
        .decode(encoded)
        .map(Secret::new)
        .map_err(|_| KeyError::Open)
}

/// The host's advisory lock, the claim's (held to the transaction's end).
pub async fn lock_host(tx: &mut PlatformTx<'_>, host: &str) -> Result<(), DbError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, $2))")
        .bind(host)
        .bind(HOST_LOCK)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// The host's current generation, or `None` when no one holds it.
pub async fn generation(tx: &mut PlatformTx<'_>, host: &str) -> Result<Option<i64>, DbError> {
    Ok(sqlx::query_scalar("SELECT generation FROM custom_host WHERE host = $1")
        .bind(host)
        .fetch_optional(tx.conn())
        .await?)
}

// ---------------------------------------------------------------------------------------------
// The account.

/// The stored account of `directory`: its row id, its URL once known, and its key.
pub struct Account {
    /// The row id (the vault credential).
    pub id: Uuid,
    /// The CA's account URL, once `newAccount` answered.
    pub url: Option<String>,
    /// The key's PKCS#8.
    pub pkcs8: Secret<Vec<u8>>,
}

/// The account of `directory`, created (its key generated and sealed) under the account lock
/// when there is none (R15). The caller commits before any ACME call.
pub async fn account_or_create(
    tx: &mut PlatformTx<'_>,
    keys: &FieldKeys,
    directory: &str,
) -> Result<Result<Account, KeyError>, DbError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, $2))")
        .bind(directory)
        .bind(ACCOUNT_LOCK)
        .execute(tx.conn())
        .await?;
    let row: Option<(Uuid, Option<String>, Vec<u8>)> =
        sqlx::query_as("SELECT id, account_url, envelope FROM acme_account WHERE directory_url = $1")
            .bind(directory)
            .fetch_optional(tx.conn())
            .await?;
    let binding = account_binding(directory);
    if let Some((id, url, envelope)) = row {
        return Ok(open(keys, id, ACCOUNT_KEY_TYPE, &binding, &envelope).map(|pkcs8| Account { id, url, pkcs8 }));
    }
    let Ok((_, pkcs8)) = kn_jose::SigningKey::generate() else {
        return Ok(Err(KeyError::Seal));
    };
    let id = Uuid::now_v7();
    let envelope = match seal(keys, id, ACCOUNT_KEY_TYPE, &binding, &pkcs8) {
        Ok(envelope) => envelope,
        Err(e) => return Ok(Err(e)),
    };
    sqlx::query("INSERT INTO acme_account (id, directory_url, envelope) VALUES ($1, $2, $3)")
        .bind(id)
        .bind(directory)
        .bind(envelope)
        .execute(tx.conn())
        .await?;
    Ok(Ok(Account { id, url: None, pkcs8 }))
}

/// Records the account's URL.
pub async fn set_account_url(tx: &mut PlatformTx<'_>, id: Uuid, url: &str) -> Result<(), DbError> {
    sqlx::query("UPDATE acme_account SET account_url = $2 WHERE id = $1")
        .bind(id)
        .bind(url)
        .execute(tx.conn())
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// The field key ring (`kn-core protection status` and `rewrap`).

/// The `purpose` of the account keys' status lines.
pub const ACCOUNT_PURPOSE: &str = "acme-account";
/// The `purpose` of the certificate keys' status lines.
pub const TLS_PURPOSE: &str = "custom-host-tls";

/// One sealed key as `rewrap` reads it: where it lives and the slot it opens under.
pub struct StoredKey {
    /// [`ACCOUNT_PURPOSE`] or [`TLS_PURPOSE`].
    pub purpose: &'static str,
    /// The row id (the slot's credential).
    pub id: Uuid,
    envelope: Vec<u8>,
    binding: BTreeMap<String, String>,
}

impl StoredKey {
    fn slot(&self) -> Slot<'static> {
        let credential_type = if self.purpose == ACCOUNT_PURPOSE {
            ACCOUNT_KEY_TYPE
        } else {
            TLS_KEY_TYPE
        };
        slot(self.id, credential_type, &self.binding)
    }

    /// The secret, opened under its slot.
    pub fn open(&self, keys: &FieldKeys) -> Result<SecretValue, core_protection::OpenFailure> {
        core_vault::open_cached(keys, &self.slot(), &self.envelope)
    }

    /// `secret` sealed again under the current field key, same slot.
    pub fn seal(&self, keys: &FieldKeys, secret: &SecretValue) -> Result<Vec<u8>, KeyError> {
        core_vault::seal_cached(keys, &self.slot(), secret, MAX_SECRET_BYTES)
            .map(|sealed| sealed.envelope)
            .map_err(|_| KeyError::Seal)
    }
}

/// The vault key ids the account and certificate keys are sealed under, as 16 hex digits, with
/// their counts: `(purpose, key id, rows)`.
pub async fn kid_counts(tx: &mut PlatformTx<'_>) -> Result<Vec<(&'static str, String, i64)>, DbError> {
    let accounts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT encode(substring(envelope FROM 4 FOR 8), 'hex'), count(*) FROM acme_account GROUP BY 1 ORDER BY 1",
    )
    .fetch_all(tx.conn())
    .await?;
    let certificates: Vec<(String, i64)> = sqlx::query_as(
        "SELECT encode(substring(envelope FROM 4 FOR 8), 'hex'), count(*) FROM custom_host_key GROUP BY 1 ORDER BY 1",
    )
    .fetch_all(tx.conn())
    .await?;
    Ok(accounts
        .into_iter()
        .map(|(kid, rows)| (ACCOUNT_PURPOSE, kid, rows))
        .chain(certificates.into_iter().map(|(kid, rows)| (TLS_PURPOSE, kid, rows)))
        .collect())
}

/// Every key not sealed under `current`, locked for the transaction (a release that deletes one
/// waits for the reseal).
pub async fn off_current(tx: &mut PlatformTx<'_>, current: &[u8]) -> Result<Vec<StoredKey>, DbError> {
    let accounts: Vec<(Uuid, String, Vec<u8>)> = sqlx::query_as(
        "SELECT id, directory_url, envelope FROM acme_account \
         WHERE substring(envelope FROM 4 FOR 8) <> $1 ORDER BY id FOR UPDATE",
    )
    .bind(current)
    .fetch_all(tx.conn())
    .await?;
    let certificates: Vec<(Uuid, String, i64, Vec<u8>)> = sqlx::query_as(
        "SELECT id, host, generation, envelope FROM custom_host_key \
         WHERE substring(envelope FROM 4 FOR 8) <> $1 ORDER BY id FOR UPDATE",
    )
    .bind(current)
    .fetch_all(tx.conn())
    .await?;
    Ok(accounts
        .into_iter()
        .map(|(id, directory, envelope)| StoredKey {
            purpose: ACCOUNT_PURPOSE,
            id,
            envelope,
            binding: account_binding(&directory),
        })
        .chain(
            certificates
                .into_iter()
                .map(|(id, host, generation, envelope)| StoredKey {
                    purpose: TLS_PURPOSE,
                    id,
                    envelope,
                    binding: tls_binding(&host, generation),
                }),
        )
        .collect())
}

/// Stores `key`'s new envelope.
pub async fn reseal(tx: &mut PlatformTx<'_>, key: &StoredKey, envelope: &[u8]) -> Result<(), DbError> {
    let sql = if key.purpose == ACCOUNT_PURPOSE {
        "UPDATE acme_account SET envelope = $2 WHERE id = $1"
    } else {
        "UPDATE custom_host_key SET envelope = $2 WHERE id = $1"
    };
    sqlx::query(sql).bind(key.id).bind(envelope).execute(tx.conn()).await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Certificate keys.

/// Seals a new certificate key for `host` at `generation` and stores it; answers its id. Its row
/// goes with the host's `custom_host` row (R6).
pub async fn insert_key(
    tx: &mut PlatformTx<'_>,
    keys: &FieldKeys,
    host: &str,
    generation: i64,
    pkcs8: &Secret<Vec<u8>>,
) -> Result<Result<Uuid, KeyError>, DbError> {
    let id = Uuid::now_v7();
    let envelope = match seal(keys, id, TLS_KEY_TYPE, &tls_binding(host, generation), pkcs8) {
        Ok(envelope) => envelope,
        Err(e) => return Ok(Err(e)),
    };
    sqlx::query("INSERT INTO custom_host_key (id, host, generation, envelope) VALUES ($1, $2, $3, $4)")
        .bind(id)
        .bind(host)
        .bind(generation)
        .bind(envelope)
        .execute(tx.conn())
        .await?;
    Ok(Ok(id))
}

/// Opens the key `id` of `host` at `generation`; `None` when it is gone.
pub async fn open_key(
    tx: &mut PlatformTx<'_>,
    keys: &FieldKeys,
    id: Uuid,
) -> Result<Option<Result<Secret<Vec<u8>>, KeyError>>, DbError> {
    let row: Option<(String, i64, Vec<u8>)> =
        sqlx::query_as("SELECT host, generation, envelope FROM custom_host_key WHERE id = $1")
            .bind(id)
            .fetch_optional(tx.conn())
            .await?;
    Ok(
        row.map(|(host, generation, envelope)| {
            open(keys, id, TLS_KEY_TYPE, &tls_binding(&host, generation), &envelope)
        }),
    )
}

/// Deletes a certificate key (R6, R15).
pub async fn delete_key(tx: &mut PlatformTx<'_>, id: Uuid) -> Result<(), DbError> {
    sqlx::query("DELETE FROM custom_host_key WHERE id = $1")
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// The certificate row.

macro_rules! cert_columns {
    () => {
        "host, generation, status, chain_pem, \
         (EXTRACT(EPOCH FROM not_after) * 1000000)::bigint AS not_after_us, key_ref, error_type, error_detail, \
         (EXTRACT(EPOCH FROM next_attempt_at) * 1000000)::bigint AS next_attempt_us, attempts, order_generation, \
         (EXTRACT(EPOCH FROM order_started_at) * 1000000)::bigint AS order_started_us, order_key_ref, \
         authorization_url, challenge_digest, \
         (EXTRACT(EPOCH FROM last_error_at) * 1000000)::bigint AS last_error_us"
    };
}

/// A `custom_host_certificate` row.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct CertRow {
    /// The host.
    pub host: String,
    /// The generation of the stored chain (or of the first order).
    pub generation: i64,
    /// `PENDING`, `ISSUED` or `FAILED`.
    pub status: String,
    /// The public chain.
    pub chain_pem: Option<String>,
    /// Its leaf's `notAfter`, Unix microseconds.
    pub not_after_us: Option<i64>,
    /// The chain's key.
    pub key_ref: Option<Uuid>,
    /// The last failure's ACME problem type.
    pub error_type: Option<String>,
    /// Its detail.
    pub error_detail: Option<String>,
    /// The backoff's end, Unix microseconds.
    pub next_attempt_us: Option<i64>,
    /// Failed orders in a row.
    pub attempts: i32,
    /// The open order's generation.
    pub order_generation: Option<i64>,
    /// When it started, Unix microseconds.
    pub order_started_us: Option<i64>,
    /// Its key.
    pub order_key_ref: Option<Uuid>,
    /// Its authorization.
    pub authorization_url: Option<String>,
    /// R17's digest while it waits on the challenge.
    pub challenge_digest: Option<String>,
    /// When the last order failed.
    pub last_error_us: Option<i64>,
}

/// The host's certificate row.
pub async fn cert(tx: &mut PlatformTx<'_>, host: &str) -> Result<Option<CertRow>, DbError> {
    let sql = concat!(
        "SELECT ",
        cert_columns!(),
        " FROM custom_host_certificate WHERE host = $1"
    );
    Ok(sqlx::query_as(sql).bind(host).fetch_optional(tx.conn()).await?)
}

/// Counts the orders of the last hour and, under the cap, records this one (R15). Answers
/// whether it may start.
pub async fn take_order_slot(tx: &mut PlatformTx<'_>, max_per_hour: i64) -> Result<bool, DbError> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(CAP_LOCK)
        .execute(tx.conn())
        .await?;
    sqlx::query("DELETE FROM acme_order_start WHERE created_at < now() - interval '1 hour'")
        .execute(tx.conn())
        .await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM acme_order_start")
        .fetch_one(tx.conn())
        .await?;
    if count >= max_per_hour {
        return Ok(false);
    }
    sqlx::query("INSERT INTO acme_order_start (id) VALUES ($1)")
        .bind(Uuid::now_v7())
        .execute(tx.conn())
        .await?;
    Ok(true)
}

/// Opens an order of `generation` on the host's row (a new row is `PENDING`).
pub async fn begin_order(tx: &mut PlatformTx<'_>, host: &str, generation: i64, key: Uuid) -> Result<(), DbError> {
    sqlx::query(
        "INSERT INTO custom_host_certificate (host, generation, status, order_generation, order_started_at, order_key_ref) \
         VALUES ($1, $2, 'PENDING', $2, now(), $3) \
         ON CONFLICT (host) DO UPDATE SET order_generation = $2, order_started_at = now(), order_key_ref = $3, \
         authorization_url = NULL, challenge_digest = NULL, updated_at = now()",
    )
    .bind(host)
    .bind(generation)
    .bind(key)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Stores the open order's authorization and R17's digest; `false` when the order is no longer
/// the host's (a release or a takeover ended it).
pub async fn set_challenge(
    tx: &mut PlatformTx<'_>,
    host: &str,
    generation: i64,
    authorization: &str,
    digest: &str,
) -> Result<bool, DbError> {
    let done = sqlx::query(
        "UPDATE custom_host_certificate SET authorization_url = $3, challenge_digest = $4, updated_at = now() \
         WHERE host = $1 AND order_generation = $2",
    )
    .bind(host)
    .bind(generation)
    .bind(authorization)
    .bind(digest)
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() == 1)
}

/// R17: the digest of the host's open `tls-alpn-01` challenge of its current generation.
pub async fn open_challenge(tx: &mut PlatformTx<'_>, host: &str) -> Result<Option<(i64, String)>, DbError> {
    Ok(sqlx::query_as(
        "SELECT c.order_generation, c.challenge_digest FROM custom_host_certificate c \
         JOIN custom_host h ON h.host = c.host AND h.generation = c.order_generation \
         WHERE c.host = $1 AND c.challenge_digest IS NOT NULL",
    )
    .bind(host)
    .fetch_optional(tx.conn())
    .await?)
}

/// Stores an issued chain of `generation` and closes the order; answers the previous key, which
/// the caller deletes.
pub async fn store_issued(
    tx: &mut PlatformTx<'_>,
    host: &str,
    generation: i64,
    chain: &str,
    not_after_us: i64,
    key: Uuid,
) -> Result<Option<Uuid>, DbError> {
    let previous: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT key_ref FROM custom_host_certificate WHERE host = $1 FOR UPDATE")
            .bind(host)
            .fetch_optional(tx.conn())
            .await?;
    sqlx::query(
        "UPDATE custom_host_certificate SET generation = $2, status = 'ISSUED', chain_pem = $3, \
         not_after = to_timestamp($4::float8 / 1000000), key_ref = $5, error_type = NULL, error_detail = NULL, \
         next_attempt_at = NULL, attempts = 0, last_error_at = NULL, order_generation = NULL, \
         order_started_at = NULL, order_key_ref = NULL, authorization_url = NULL, challenge_digest = NULL, \
         updated_at = now() WHERE host = $1",
    )
    .bind(host)
    .bind(generation)
    .bind(chain)
    .bind(not_after_us as f64)
    .bind(key)
    .execute(tx.conn())
    .await?;
    Ok(previous.flatten().filter(|old| *old != key))
}

/// Closes a failed order of `generation` (R15, R16): the attempts, the backoff and the problem; a
/// stored chain stays served (R16), a row without one is `FAILED`. Answers the order's key, which
/// the caller deletes.
pub async fn fail_order(
    tx: &mut PlatformTx<'_>,
    host: &str,
    generation: i64,
    error_type: &str,
    error_detail: &str,
    next_attempt_us: i64,
) -> Result<Option<Uuid>, DbError> {
    let key: Option<Option<Uuid>> = sqlx::query_scalar(
        "SELECT order_key_ref FROM custom_host_certificate WHERE host = $1 AND order_generation = $2 FOR UPDATE",
    )
    .bind(host)
    .bind(generation)
    .fetch_optional(tx.conn())
    .await?;
    sqlx::query(
        "UPDATE custom_host_certificate SET attempts = attempts + 1, error_type = $3, error_detail = $4, \
         next_attempt_at = to_timestamp($5::float8 / 1000000), last_error_at = now(), \
         status = CASE WHEN chain_pem IS NULL THEN 'FAILED' ELSE status END, order_generation = NULL, \
         order_started_at = NULL, order_key_ref = NULL, authorization_url = NULL, challenge_digest = NULL, \
         updated_at = now() WHERE host = $1 AND order_generation = $2",
    )
    .bind(host)
    .bind(generation)
    .bind(error_type)
    .bind(error_detail)
    .bind(next_attempt_us as f64)
    .execute(tx.conn())
    .await?;
    Ok(key.flatten())
}

/// R18: the host's issued chain of its current generation, unexpired, with its key's row.
pub struct Issued {
    /// The generation.
    pub generation: i64,
    /// The chain.
    pub chain_pem: String,
    /// `notAfter`, Unix microseconds.
    pub not_after_us: i64,
    /// The key's row id.
    pub key: Uuid,
    /// The holder's tenant (the audit's log, R36).
    pub tenant_id: Uuid,
    /// The holder's domain (the audit's target).
    pub domain_id: Uuid,
}

/// [`Issued`] of `host`, or `None` (no issued chain of the current generation, or past its
/// `notAfter`).
pub async fn issued(tx: &mut PlatformTx<'_>, host: &str) -> Result<Option<Issued>, DbError> {
    let row: Option<(i64, String, i64, Uuid, Uuid, Uuid)> = sqlx::query_as(
        "SELECT c.generation, c.chain_pem, (EXTRACT(EPOCH FROM c.not_after) * 1000000)::bigint, c.key_ref, \
         h.tenant_id, h.domain_id \
         FROM custom_host_certificate c JOIN custom_host h ON h.host = c.host AND h.generation = c.generation \
         WHERE c.host = $1 AND c.status = 'ISSUED' AND c.chain_pem IS NOT NULL AND c.key_ref IS NOT NULL \
         AND c.not_after > now()",
    )
    .bind(host)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map(
        |(generation, chain_pem, not_after_us, key, tenant_id, domain_id)| Issued {
            generation,
            chain_pem,
            not_after_us,
            key,
            tenant_id,
            domain_id,
        },
    ))
}

// ---------------------------------------------------------------------------------------------
// Revocations (R6).

/// Queues a chain whose order outlived its generation (R15).
pub async fn enqueue_revocation(
    tx: &mut PlatformTx<'_>,
    host: &str,
    tenant: Uuid,
    generation: i64,
    chain: &str,
) -> Result<(), DbError> {
    sqlx::query(
        "INSERT INTO custom_host_revocation (id, host, tenant_id, generation, chain_pem) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(Uuid::now_v7())
    .bind(host)
    .bind(tenant)
    .bind(generation)
    .bind(chain)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// A queued revocation.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct Revocation {
    /// Its id.
    pub id: Uuid,
    /// The host.
    pub host: String,
    /// The generation it served.
    pub generation: i64,
    /// The chain to revoke.
    pub chain_pem: Option<String>,
    /// An open authorization to deactivate.
    pub authorization_url: Option<String>,
    /// Attempts so far.
    pub attempts: i32,
}

/// `tenant`'s due revocations, locked for this transaction.
pub async fn due_revocations(tx: &mut PlatformTx<'_>, tenant: Uuid, limit: i64) -> Result<Vec<Revocation>, DbError> {
    Ok(sqlx::query_as(
        "SELECT id, host, generation, chain_pem, authorization_url, attempts FROM custom_host_revocation \
         WHERE tenant_id = $1 AND next_attempt_at <= now() ORDER BY next_attempt_at, id LIMIT $2 \
         FOR UPDATE SKIP LOCKED",
    )
    .bind(tenant)
    .bind(limit)
    .fetch_all(tx.conn())
    .await?)
}

/// Removes a settled revocation.
pub async fn revocation_done(tx: &mut PlatformTx<'_>, id: Uuid) -> Result<(), DbError> {
    sqlx::query("DELETE FROM custom_host_revocation WHERE id = $1")
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// Counts a failed attempt and waits until `next_us`.
pub async fn revocation_retry(tx: &mut PlatformTx<'_>, id: Uuid, next_us: i64) -> Result<(), DbError> {
    sqlx::query(
        "UPDATE custom_host_revocation SET attempts = attempts + 1, \
         next_attempt_at = to_timestamp($2::float8 / 1000000) WHERE id = $1",
    )
    .bind(id)
    .bind(next_us as f64)
    .execute(tx.conn())
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// The tenant mirror (R15).

/// The certificate state a tenant row shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mirror {
    /// `NONE`, `PENDING`, `ISSUED` or `FAILED`.
    pub status: &'static str,
    /// `notAfter`, Unix microseconds.
    pub not_after_us: Option<i64>,
    /// The problem type.
    pub error_type: Option<String>,
    /// Its detail.
    pub error_detail: Option<String>,
}

/// Writes `mirror` onto the tenant's row `domain`; `true` when it changed.
pub async fn mirror(tx: &mut TenantTx<'_>, domain: Uuid, mirror: &Mirror) -> Result<bool, DbError> {
    let tenant = tx.tenant().as_uuid();
    let done = sqlx::query(
        "UPDATE org_node_domain SET certificate_status = $3, \
         certificate_not_after = CASE WHEN $4::bigint IS NULL THEN NULL ELSE to_timestamp($4::float8 / 1000000) END, \
         certificate_error_type = $5, certificate_error_detail = $6, updated_at = now() \
         WHERE tenant_id = $1 AND id = $2 AND (certificate_status, \
         (EXTRACT(EPOCH FROM certificate_not_after) * 1000000)::bigint, certificate_error_type, certificate_error_detail) \
         IS DISTINCT FROM ($3, $4::bigint, $5, $6)",
    )
    .bind(tenant)
    .bind(domain)
    .bind(mirror.status)
    .bind(mirror.not_after_us)
    .bind(mirror.error_type.as_deref())
    .bind(mirror.error_detail.as_deref())
    .execute(tx.conn())
    .await?;
    Ok(done.rows_affected() == 1)
}

/// The tenant's `ACTIVE` domain rows: id and host.
pub async fn active_domains(tx: &mut TenantTx<'_>) -> Result<Vec<(Uuid, String)>, DbError> {
    let tenant = tx.tenant().as_uuid();
    Ok(
        sqlx::query_as("SELECT id, host FROM org_node_domain WHERE tenant_id = $1 AND status = 'ACTIVE' ORDER BY host")
            .bind(tenant)
            .fetch_all(tx.conn())
            .await?,
    )
}
