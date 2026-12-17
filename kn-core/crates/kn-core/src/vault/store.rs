//! The vault's side tables (spec p3/05 C2, C4, C6, C15): `credential_secret` and
//! `platform_credential_secret` (the sealed secret), `credential_state` and
//! `platform_credential_state` (last test, last use), the test rows, the test budgets and the
//! capability read windows. No system collection maps to them, so no generic read path selects
//! them; this module is the only Rust that names a secret table, and it never returns an envelope
//! except to a caller that opens it (a test, a capability, `kn-core protection`).
//!
//! Every statement binds the tenant explicitly and runs in the caller's own transaction (RLS
//! applies in a `TenantTx`); a platform row's statement runs in a labelled `PlatformTx`. The
//! owner of a statement is the transaction's: a tenant transaction names the tenant tables, a
//! platform one the platform tables.

use std::collections::BTreeMap;

use core_metadata::WriteError;
use core_metadata::store::Tx;
use core_vault::Sealed;
use kn_db::{PlatformTx, TenantTx};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// Runs `$query.$method(conn)` on the transaction's connection.
macro_rules! on {
    ($tx:expr, $query:expr, $method:ident) => {
        match $tx {
            Tx::Tenant(tx) => $query.$method(tx.conn()).await,
            Tx::PlatformFor(tx, _) | Tx::Platform(tx) => $query.$method(tx.conn()).await,
        }
    };
}

/// A statement of the transaction's owner: the tenant form binds the tenant as `$1`, the
/// platform form starts its own parameters at `$1`.
macro_rules! owned {
    ($tx:expr, $kind:ident, $tenant:expr, $platform:expr) => {
        match $tx.tenant() {
            Some(tenant) => sqlx::$kind($tenant).bind(tenant.as_uuid()),
            None => sqlx::$kind($platform),
        }
    };
}

const PUT: &str = "INSERT INTO credential_secret (tenant_id, credential_id, envelope, kid, updated_at, updated_by) \
     VALUES ($1, $2, $3, $4, clock_timestamp(), $5) \
     ON CONFLICT (tenant_id, credential_id) DO UPDATE \
     SET envelope = EXCLUDED.envelope, kid = EXCLUDED.kid, updated_at = EXCLUDED.updated_at, \
         updated_by = EXCLUDED.updated_by";

const REMOVE: &str = "DELETE FROM credential_secret WHERE tenant_id = $1 AND credential_id = $2";

/// The computed attributes, never the envelope: timestamps as epoch microseconds.
const COMPUTED: &str = "SELECT c.id, \
            (EXTRACT(EPOCH FROM s.updated_at) * 1000000)::bigint, s.updated_by, \
            (EXTRACT(EPOCH FROM st.last_tested_at) * 1000000)::bigint, st.last_test_status, \
            st.last_test_code, (EXTRACT(EPOCH FROM st.last_used_at) * 1000000)::bigint \
     FROM unnest($2::uuid[]) AS c(id) \
     LEFT JOIN credential_secret s ON s.tenant_id = $1 AND s.credential_id = c.id \
     LEFT JOIN credential_state st ON st.tenant_id = $1 AND st.credential_id = c.id";

type ComputedRow = (
    Uuid,
    Option<i64>,
    Option<Uuid>,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<i64>,
);

/// Stores `sealed` as the secret of `credential`, replacing any: a new `updated_at` every time.
pub(crate) async fn put(
    tx: &mut Tx<'_, '_>,
    tenant: Uuid,
    credential: Uuid,
    sealed: &Sealed,
    by: Option<Uuid>,
) -> Result<(), WriteError> {
    let query = sqlx::query(PUT)
        .bind(tenant)
        .bind(credential)
        .bind(sealed.envelope.as_slice())
        .bind(sealed.dek.bytes().as_slice())
        .bind(by);
    match tx {
        Tx::Tenant(tx) => query.execute(tx.conn()).await?,
        Tx::PlatformFor(tx, _) | Tx::Platform(tx) => query.execute(tx.conn()).await?,
    };
    Ok(())
}

/// Removes the secret of `credential`; whether there was one.
pub(crate) async fn remove(tx: &mut Tx<'_, '_>, tenant: Uuid, credential: Uuid) -> Result<bool, WriteError> {
    let query = sqlx::query(REMOVE).bind(tenant).bind(credential);
    let done = match tx {
        Tx::Tenant(tx) => query.execute(tx.conn()).await?,
        Tx::PlatformFor(tx, _) | Tx::Platform(tx) => query.execute(tx.conn()).await?,
    };
    Ok(done.rows_affected() > 0)
}

/// The computed attributes of `ids` (spec p3/05 C2): every id gets an entry, `null`s and
/// `secretSet: false` without a row.
pub(crate) async fn computed(
    tx: &mut TenantTx<'_>,
    ids: &[Uuid],
) -> Result<BTreeMap<Uuid, Map<String, Value>>, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let rows: Vec<ComputedRow> = sqlx::query_as(COMPUTED)
        .bind(tenant)
        .bind(ids)
        .fetch_all(tx.conn())
        .await?;
    Ok(rows.into_iter().map(|row| (row.0, attributes(&row))).collect())
}

pub(crate) fn instant(micros: Option<i64>) -> Value {
    micros
        .and_then(|m| jiff::Timestamp::from_microsecond(m).ok())
        .map_or(Value::Null, |t| Value::String(t.to_string()))
}

fn attributes(row: &ComputedRow) -> Map<String, Value> {
    let (_, secret_at, secret_by, tested_at, status, code, used_at) = row;
    let mut map = Map::new();
    map.insert("secretSet".into(), json!(secret_at.is_some()));
    map.insert("secretUpdatedAt".into(), instant(*secret_at));
    map.insert(
        "secretUpdatedBy".into(),
        secret_by.map_or(Value::Null, |u| json!(u.to_string())),
    );
    map.insert("lastTestedAt".into(), instant(*tested_at));
    map.insert(
        "lastTestStatus".into(),
        status.clone().map_or(Value::Null, Value::String),
    );
    map.insert("lastTestCode".into(), code.clone().map_or(Value::Null, Value::String));
    map.insert("lastUsedAt".into(), instant(*used_at));
    map
}

const ENVELOPE_T: &str = "SELECT envelope FROM credential_secret WHERE tenant_id = $1 AND credential_id = $2";
const ENVELOPE_P: &str = "SELECT envelope FROM platform_credential_secret WHERE credential_id = $1";

/// The sealed secret of `credential` in the transaction's scope, to be opened at once.
pub(crate) async fn envelope(tx: &mut Tx<'_, '_>, credential: Uuid) -> Result<Option<Vec<u8>>, sqlx::Error> {
    let query = owned!(tx, query_scalar, ENVELOPE_T, ENVELOPE_P).bind(credential);
    on!(tx, query, fetch_optional)
}

const PUT_P: &str = "INSERT INTO platform_credential_secret (credential_id, envelope, kid, updated_at, updated_by) \
     VALUES ($1, $2, $3, clock_timestamp(), $4) \
     ON CONFLICT (credential_id) DO UPDATE \
     SET envelope = EXCLUDED.envelope, kid = EXCLUDED.kid, updated_at = EXCLUDED.updated_at, \
         updated_by = EXCLUDED.updated_by";
const REMOVE_P: &str = "DELETE FROM platform_credential_secret WHERE credential_id = $1";

/// Stores `sealed` as the secret of the platform credential `credential`.
pub(crate) async fn put_platform(
    tx: &mut PlatformTx<'_>,
    credential: Uuid,
    sealed: &Sealed,
    by: Option<Uuid>,
) -> Result<(), sqlx::Error> {
    sqlx::query(PUT_P)
        .bind(credential)
        .bind(sealed.envelope.as_slice())
        .bind(sealed.dek.bytes().as_slice())
        .bind(by)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// Removes the secret of the platform credential `credential`; whether there was one.
pub(crate) async fn remove_platform(tx: &mut PlatformTx<'_>, credential: Uuid) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(REMOVE_P).bind(credential).execute(tx.conn()).await?;
    Ok(done.rows_affected() > 0)
}

const COMPUTED_P: &str = "SELECT c.id, \
            (EXTRACT(EPOCH FROM s.updated_at) * 1000000)::bigint, s.updated_by, \
            (EXTRACT(EPOCH FROM st.last_tested_at) * 1000000)::bigint, st.last_test_status, \
            st.last_test_code, (EXTRACT(EPOCH FROM st.last_used_at) * 1000000)::bigint \
     FROM unnest($1::uuid[]) AS c(id) \
     LEFT JOIN platform_credential_secret s ON s.credential_id = c.id \
     LEFT JOIN platform_credential_state st ON st.credential_id = c.id";

/// [`computed`] of platform credentials.
pub(crate) async fn computed_platform(
    tx: &mut PlatformTx<'_>,
    ids: &[Uuid],
) -> Result<BTreeMap<Uuid, Map<String, Value>>, sqlx::Error> {
    let rows: Vec<ComputedRow> = sqlx::query_as(COMPUTED_P).bind(ids).fetch_all(tx.conn()).await?;
    Ok(rows.into_iter().map(|row| (row.0, attributes(&row))).collect())
}

const STATE_T: &str = "INSERT INTO credential_state (tenant_id, credential_id) VALUES ($1, $2) ON CONFLICT DO NOTHING";
const STATE_P: &str = "INSERT INTO platform_credential_state (credential_id) VALUES ($1) ON CONFLICT DO NOTHING";
const COOLDOWN_T: &str = "SELECT CEIL(EXTRACT(EPOCH FROM (last_test_started_at + make_interval(secs => $3) \
            - clock_timestamp())))::bigint \
     FROM credential_state WHERE tenant_id = $1 AND credential_id = $2 FOR UPDATE";
const COOLDOWN_P: &str = "SELECT CEIL(EXTRACT(EPOCH FROM (last_test_started_at + make_interval(secs => $2) \
            - clock_timestamp())))::bigint \
     FROM platform_credential_state WHERE credential_id = $1 FOR UPDATE";
const STARTED_T: &str = "UPDATE credential_state SET last_test_started_at = clock_timestamp() \
     WHERE tenant_id = $1 AND credential_id = $2";
const STARTED_P: &str =
    "UPDATE platform_credential_state SET last_test_started_at = clock_timestamp() WHERE credential_id = $1";

/// C15's cooldown, under the lock of the credential's state row: `Err(seconds)` while a test of
/// `credential` started less than `min_interval` seconds ago, else this test's start is recorded.
pub(crate) async fn start_test(
    tx: &mut Tx<'_, '_>,
    credential: Uuid,
    min_interval: u64,
) -> Result<Result<(), u32>, sqlx::Error> {
    let query = owned!(tx, query, STATE_T, STATE_P).bind(credential);
    on!(tx, query, execute)?;
    #[allow(clippy::cast_precision_loss)] // at most 3600
    let seconds = min_interval as f64;
    let query = owned!(tx, query_scalar, COOLDOWN_T, COOLDOWN_P)
        .bind(credential)
        .bind(seconds);
    let left: Option<i64> = on!(tx, query, fetch_one)?;
    if let Some(left) = left.filter(|left| *left > 0) {
        return Ok(Err(u32::try_from(left).unwrap_or(u32::MAX)));
    }
    let query = owned!(tx, query, STARTED_T, STARTED_P).bind(credential);
    on!(tx, query, execute)?;
    Ok(Ok(()))
}

const BUDGET_ROW_T: &str = "INSERT INTO credential_test_budget (tenant_id, window_started_at, count) \
     VALUES ($1, clock_timestamp(), 0) ON CONFLICT (tenant_id) DO NOTHING";
const BUDGET_ROW_P: &str = "INSERT INTO platform_credential_test_budget (id, window_started_at, count) \
     VALUES ($1, clock_timestamp(), 0) ON CONFLICT (singleton) DO NOTHING";
const BUDGET_T: &str = "SELECT count, EXTRACT(EPOCH FROM clock_timestamp() - window_started_at)::float8 \
     FROM credential_test_budget WHERE tenant_id = $1 FOR UPDATE";
const BUDGET_P: &str = "SELECT count, EXTRACT(EPOCH FROM clock_timestamp() - window_started_at)::float8 \
     FROM platform_credential_test_budget FOR UPDATE";
const BUDGET_RESET_T: &str = "UPDATE credential_test_budget SET window_started_at = clock_timestamp(), count = 1 \
     WHERE tenant_id = $1";
const BUDGET_RESET_P: &str =
    "UPDATE platform_credential_test_budget SET window_started_at = clock_timestamp(), count = 1";
const BUDGET_TAKE_T: &str = "UPDATE credential_test_budget SET count = count + 1 WHERE tenant_id = $1";
const BUDGET_TAKE_P: &str = "UPDATE platform_credential_test_budget SET count = count + 1";

/// The length of a test budget's window (C15: tests per minute).
const BUDGET_WINDOW_SECS: f64 = 60.0;

/// C15's budget: one test of the owner's `max` per minute, under the budget row's lock;
/// `Err(seconds)` until the window ends when it is spent.
pub(crate) async fn take_budget(tx: &mut Tx<'_, '_>, max: u64) -> Result<Result<(), u32>, sqlx::Error> {
    let query = match tx.tenant() {
        Some(tenant) => sqlx::query(BUDGET_ROW_T).bind(tenant.as_uuid()),
        None => sqlx::query(BUDGET_ROW_P).bind(Uuid::now_v7()),
    };
    on!(tx, query, execute)?;
    let query = match tx.tenant() {
        Some(tenant) => sqlx::query_as(BUDGET_T).bind(tenant.as_uuid()),
        None => sqlx::query_as(BUDGET_P),
    };
    let (count, elapsed): (i32, f64) = on!(tx, query, fetch_one)?;
    if elapsed >= BUDGET_WINDOW_SECS {
        let query = match tx.tenant() {
            Some(tenant) => sqlx::query(BUDGET_RESET_T).bind(tenant.as_uuid()),
            None => sqlx::query(BUDGET_RESET_P),
        };
        on!(tx, query, execute)?;
        return Ok(Ok(()));
    }
    if u64::try_from(count).unwrap_or(u64::MAX) >= max {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 1..=60
        let left = (BUDGET_WINDOW_SECS - elapsed).ceil().max(1.0) as u32;
        return Ok(Err(left));
    }
    let query = match tx.tenant() {
        Some(tenant) => sqlx::query(BUDGET_TAKE_T).bind(tenant.as_uuid()),
        None => sqlx::query(BUDGET_TAKE_P),
    };
    on!(tx, query, execute)?;
    Ok(Ok(()))
}

/// One test's result, as stored (C15, C16): never the destination's body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TestRow {
    /// The new row's id.
    pub id: Uuid,
    /// The tested credential.
    pub credential: Uuid,
    /// `PASSED` or `FAILED`.
    pub status: &'static str,
    /// The code (C16).
    pub code: &'static str,
    /// The destination's HTTP status, when an HTTP answer arrived.
    pub http_status: Option<u16>,
    /// The test's duration.
    pub duration_ms: u32,
    /// The user who ran it; `None` for a platform admin's platform test.
    pub tested_by: Option<Uuid>,
}

const TEST_T: &str = "WITH t AS (INSERT INTO credential_test (id, tenant_id, credential_id, status, code, \
            http_status, duration_ms, tested_at, tested_by_id, created_by, updated_at, updated_by) \
         VALUES ($2, $1, $3, $4, $5, $6, $7, clock_timestamp(), $8, $8, clock_timestamp(), $8) \
         RETURNING tested_at) \
     UPDATE credential_state s SET last_tested_at = t.tested_at, last_test_status = $4, last_test_code = $5 \
     FROM t WHERE s.tenant_id = $1 AND s.credential_id = $3";
const TEST_P: &str = "WITH t AS (INSERT INTO platform_credential_test (id, credential_id, status, code, \
            http_status, duration_ms, tested_at, tested_by_id) \
         VALUES ($1, $2, $3, $4, $5, $6, clock_timestamp(), $7) RETURNING tested_at) \
     UPDATE platform_credential_state s SET last_tested_at = t.tested_at, last_test_status = $3, \
         last_test_code = $4 \
     FROM t WHERE s.credential_id = $2";
const TRIM_T: &str = "DELETE FROM credential_test WHERE tenant_id = $1 AND credential_id = $2 AND id NOT IN \
     (SELECT id FROM credential_test WHERE tenant_id = $1 AND credential_id = $2 \
      ORDER BY tested_at DESC, id DESC LIMIT $3)";
const TRIM_P: &str = "DELETE FROM platform_credential_test WHERE credential_id = $1 AND id NOT IN \
     (SELECT id FROM platform_credential_test WHERE credential_id = $1 ORDER BY tested_at DESC, id DESC LIMIT $2)";

/// Stores `row`, copies its status, code and time to the credential's state, and keeps only the
/// newest `keep` rows of the credential (C15). `Ok(false)` when the credential is gone.
pub(crate) async fn record_test(tx: &mut Tx<'_, '_>, row: &TestRow, keep: u64) -> Result<bool, sqlx::Error> {
    let duration = i32::try_from(row.duration_ms).unwrap_or(i32::MAX);
    let http = row.http_status.map(i32::from);
    let query = match tx.tenant() {
        Some(tenant) => sqlx::query(TEST_T).bind(tenant.as_uuid()).bind(row.id),
        None => sqlx::query(TEST_P).bind(row.id),
    }
    .bind(row.credential)
    .bind(row.status)
    .bind(row.code)
    .bind(http)
    .bind(duration)
    .bind(row.tested_by);
    match on!(tx, query, execute) {
        Ok(_) => {}
        Err(error) if is_foreign_key(&error) => return Ok(false),
        Err(error) => return Err(error),
    }
    let keep = i64::try_from(keep).unwrap_or(i64::MAX);
    let query = owned!(tx, query, TRIM_T, TRIM_P).bind(row.credential).bind(keep);
    on!(tx, query, execute)?;
    Ok(true)
}

fn is_foreign_key(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .and_then(|e| e.code())
        .is_some_and(|code| code == "23503")
}

const USED_T: &str = "INSERT INTO credential_state (tenant_id, credential_id, last_used_at) \
     VALUES ($1, $2, clock_timestamp()) ON CONFLICT (tenant_id, credential_id) DO UPDATE \
     SET last_used_at = EXCLUDED.last_used_at \
     WHERE credential_state.last_used_at IS NULL \
        OR credential_state.last_used_at <= EXCLUDED.last_used_at - interval '1 minute'";
const USED_P: &str = "INSERT INTO platform_credential_state (credential_id, last_used_at) \
     VALUES ($1, clock_timestamp()) ON CONFLICT (credential_id) DO UPDATE \
     SET last_used_at = EXCLUDED.last_used_at \
     WHERE platform_credential_state.last_used_at IS NULL \
        OR platform_credential_state.last_used_at <= EXCLUDED.last_used_at - interval '1 minute'";

/// C13: `lastUsedAt` of `credential`, written at most once a minute; whether it was written.
pub(crate) async fn mark_used(tx: &mut Tx<'_, '_>, credential: Uuid) -> Result<bool, sqlx::Error> {
    let query = owned!(tx, query, USED_T, USED_P).bind(credential);
    Ok(on!(tx, query, execute)?.rows_affected() > 0)
}

/// One capability read window (C19, spec p2/11's coalescing): the first read is audited when the
/// window opens; the reads after it count as `repeats` of its closed event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Window {
    /// The window's id.
    pub id: Uuid,
    /// The credential read.
    pub credential: Uuid,
    /// The credential's name when the window opened.
    pub name: String,
    /// The capability's key.
    pub capability: String,
    /// The consumer service.
    pub consumer: String,
    /// The deadline fixed at open, RFC 3339.
    pub ends_at: String,
    /// The first event's id.
    pub first_event: Uuid,
    /// The reads after the first.
    pub repeats: i64,
}

type WindowRow = (Uuid, Uuid, String, String, String, i64, Uuid, i64);

fn window(row: WindowRow) -> Window {
    let (id, credential, name, capability, consumer, ends_at, first_event, repeats) = row;
    Window {
        id,
        credential,
        name,
        capability,
        consumer,
        ends_at: instant(Some(ends_at)).as_str().unwrap_or_default().to_owned(),
        first_event,
        repeats,
    }
}

/// The columns of a [`WindowRow`].
macro_rules! window_columns {
    () => {
        "id, credential_id, credential_name, capability, consumer, \
         (EXTRACT(EPOCH FROM ends_at) * 1000000)::bigint, first_event_id, repeats"
    };
}

/// What one read did to its window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Read {
    /// A new window opened: audit its first event with this id.
    Opened(Window),
    /// The read counted as a repeat of an open window.
    Repeated,
}

/// Counts one read of the platform credential `credential` by `consumer` through `capability`
/// (C19): opens a window of `seconds` when none is open, else counts a repeat. A window past its
/// deadline is returned in `closed` first, for its closed event.
pub(crate) async fn read_window(
    tx: &mut PlatformTx<'_>,
    credential: Uuid,
    name: &str,
    capability: &str,
    consumer: &str,
    seconds: u64,
) -> Result<(Option<Window>, Read), sqlx::Error> {
    let found: Option<WindowRow> = sqlx::query_as(concat!(
        "SELECT ",
        window_columns!(),
        " FROM platform_credential_read_window \
         WHERE credential_id = $1 AND capability = $2 AND consumer = $3 FOR UPDATE"
    ))
    .bind(credential)
    .bind(capability)
    .bind(consumer)
    .fetch_optional(tx.conn())
    .await?;
    let mut closed = None;
    if let Some(row) = found {
        let open: bool =
            sqlx::query_scalar("SELECT ends_at > clock_timestamp() FROM platform_credential_read_window WHERE id = $1")
                .bind(row.0)
                .fetch_one(tx.conn())
                .await?;
        if open {
            sqlx::query("UPDATE platform_credential_read_window SET repeats = repeats + 1 WHERE id = $1")
                .bind(row.0)
                .execute(tx.conn())
                .await?;
            return Ok((None, Read::Repeated));
        }
        sqlx::query("DELETE FROM platform_credential_read_window WHERE id = $1")
            .bind(row.0)
            .execute(tx.conn())
            .await?;
        closed = Some(window(row));
    }
    #[allow(clippy::cast_precision_loss)] // at most 86400
    let seconds = seconds as f64;
    let opened: WindowRow = sqlx::query_as(concat!(
        "INSERT INTO platform_credential_read_window (id, credential_id, credential_name, capability, consumer, \
             opened_at, ends_at, first_event_id, repeats) \
         VALUES ($1, $2, $3, $4, $5, clock_timestamp(), clock_timestamp() + make_interval(secs => $6), $7, 0) \
         RETURNING ",
        window_columns!()
    ))
    .bind(Uuid::now_v7())
    .bind(credential)
    .bind(name)
    .bind(capability)
    .bind(consumer)
    .bind(seconds)
    .bind(Uuid::now_v7())
    .fetch_one(tx.conn())
    .await?;
    Ok((closed, Read::Opened(window(opened))))
}

/// Takes up to `limit` windows past their deadline out of the table, for their closed events,
/// skipping a window another closer holds.
pub(crate) async fn due_windows(tx: &mut PlatformTx<'_>, limit: i64) -> Result<Vec<Window>, sqlx::Error> {
    let rows: Vec<WindowRow> = sqlx::query_as(concat!(
        "DELETE FROM platform_credential_read_window WHERE id IN \
             (SELECT id FROM platform_credential_read_window WHERE ends_at <= clock_timestamp() \
              ORDER BY ends_at LIMIT $1 FOR UPDATE SKIP LOCKED) \
         RETURNING ",
        window_columns!()
    ))
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows.into_iter().map(window).collect())
}

/// Microseconds until the earliest open window's deadline (`0` when it is past); `None` without
/// one. `GREATEST` stays out of the SQL: it skips a `NULL`, so `GREATEST(0, NULL)` is `0` and an
/// empty table would read as a deadline due now.
pub(crate) async fn next_deadline(tx: &mut PlatformTx<'_>) -> Result<Option<i64>, sqlx::Error> {
    let micros: Option<i64> = sqlx::query_scalar(
        "SELECT (EXTRACT(EPOCH FROM min(ends_at) - clock_timestamp()) * 1000000)::bigint \
         FROM platform_credential_read_window",
    )
    .fetch_one(tx.conn())
    .await?;
    Ok(micros.map(|m| m.max(0)))
}

/// The columns of a tenant window: a [`WindowRow`] and its principal.
macro_rules! tenant_window_columns {
    () => {
        "id, credential_id, credential_name, capability, consumer, \
         (EXTRACT(EPOCH FROM ends_at) * 1000000)::bigint, first_event_id, repeats, principal"
    };
}

type TenantWindowRow = (Uuid, Uuid, String, String, String, i64, Uuid, i64, String);

fn tenant_window(row: TenantWindowRow) -> (Window, String) {
    let (id, credential, name, capability, consumer, ends_at, first_event, repeats, principal) = row;
    (
        window((
            id,
            credential,
            name,
            capability,
            consumer,
            ends_at,
            first_event,
            repeats,
        )),
        principal,
    )
}

/// [`read_window`] for a tenant credential (spec p3/15 C12): one window per credential,
/// capability, consumer and `principal` (`user:<id>` or `system`), in the reading `TenantTx`.
pub(crate) async fn tenant_read_window(
    tx: &mut TenantTx<'_>,
    credential: Uuid,
    name: &str,
    capability: &str,
    consumer: &str,
    principal: &str,
    seconds: u64,
) -> Result<(Option<Window>, Read), sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let found: Option<(Uuid, bool)> = sqlx::query_as(
        "SELECT id, ends_at > clock_timestamp() FROM credential_read_window \
         WHERE tenant_id = $1 AND credential_id = $2 AND capability = $3 AND consumer = $4 AND principal = $5 \
         FOR UPDATE",
    )
    .bind(tenant)
    .bind(credential)
    .bind(capability)
    .bind(consumer)
    .bind(principal)
    .fetch_optional(tx.conn())
    .await?;
    let mut closed = None;
    if let Some((id, open)) = found {
        if open {
            sqlx::query("UPDATE credential_read_window SET repeats = repeats + 1 WHERE tenant_id = $1 AND id = $2")
                .bind(tenant)
                .bind(id)
                .execute(tx.conn())
                .await?;
            return Ok((None, Read::Repeated));
        }
        let row: TenantWindowRow = sqlx::query_as(concat!(
            "DELETE FROM credential_read_window WHERE tenant_id = $1 AND id = $2 RETURNING ",
            tenant_window_columns!()
        ))
        .bind(tenant)
        .bind(id)
        .fetch_one(tx.conn())
        .await?;
        closed = Some(tenant_window(row).0);
    }
    #[allow(clippy::cast_precision_loss)] // at most 86400
    let seconds = seconds as f64;
    // Concurrent first reads (no window yet, or one just past its deadline that another read has
    // already replaced) meet on the window's key: the read that does not insert counts a repeat
    // of the window the other opened, never a unique violation (spec p3/14 C5).
    let (a, b, c, d, e, f, g, h, i, inserted): (Uuid, Uuid, String, String, String, i64, Uuid, i64, String, bool) =
        sqlx::query_as(concat!(
            "INSERT INTO credential_read_window (id, tenant_id, credential_id, credential_name, capability, \
                 consumer, principal, opened_at, ends_at, first_event_id, repeats) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, clock_timestamp(), clock_timestamp() + make_interval(secs => $8), \
                 $9, 0) \
             ON CONFLICT (tenant_id, credential_id, capability, consumer, principal) \
                 DO UPDATE SET repeats = credential_read_window.repeats + 1 \
             RETURNING ",
            tenant_window_columns!(),
            ", xmax = 0"
        ))
        .bind(Uuid::now_v7())
        .bind(tenant)
        .bind(credential)
        .bind(name)
        .bind(capability)
        .bind(consumer)
        .bind(principal)
        .bind(seconds)
        .bind(Uuid::now_v7())
        .fetch_one(tx.conn())
        .await?;
    if !inserted {
        return Ok((closed, Read::Repeated));
    }
    Ok((closed, Read::Opened(tenant_window((a, b, c, d, e, f, g, h, i)).0)))
}

/// Takes up to `limit` of the transaction's tenant's windows past their deadline out of the
/// table, each with its principal, skipping a window another closer holds.
pub(crate) async fn tenant_due_windows(
    tx: &mut TenantTx<'_>,
    limit: i64,
) -> Result<Vec<(Window, String)>, sqlx::Error> {
    let rows: Vec<TenantWindowRow> = sqlx::query_as(concat!(
        "DELETE FROM credential_read_window WHERE tenant_id = $1 AND id IN \
             (SELECT id FROM credential_read_window WHERE tenant_id = $1 AND ends_at <= clock_timestamp() \
              ORDER BY ends_at LIMIT $2 FOR UPDATE SKIP LOCKED) \
         RETURNING ",
        tenant_window_columns!()
    ))
    .bind(tx.tenant().as_uuid())
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows.into_iter().map(tenant_window).collect())
}

/// One sealed vault row, for `kn-core protection`: its credential, type, properties and envelope.
#[derive(Clone)]
pub(crate) struct SealedRow {
    /// The credential.
    pub credential: Uuid,
    /// Its name.
    pub name: String,
    /// Its type key.
    pub credential_type: String,
    /// Its properties.
    pub properties: Value,
    /// The envelope.
    pub envelope: Vec<u8>,
}

impl std::fmt::Debug for SealedRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SealedRow")
            .field("credential", &self.credential)
            .field("credential_type", &self.credential_type)
            .finish_non_exhaustive()
    }
}

type SealedTuple = (Uuid, String, String, Value, Vec<u8>);

fn sealed_row((credential, name, credential_type, properties, envelope): SealedTuple) -> SealedRow {
    SealedRow {
        credential,
        name,
        credential_type,
        properties,
        envelope,
    }
}

const KIDS_T: &str = "SELECT encode(kid, 'hex'), count(*) FROM credential_secret WHERE tenant_id = $1 \
     GROUP BY 1 ORDER BY 1";
const KIDS_P: &str = "SELECT encode(kid, 'hex'), count(*) FROM platform_credential_secret GROUP BY 1 ORDER BY 1";

/// C6: the vault rows of the transaction's owner per key id.
pub(crate) async fn kid_counts(tx: &mut Tx<'_, '_>) -> Result<Vec<(String, i64)>, sqlx::Error> {
    let query = match tx.tenant() {
        Some(tenant) => sqlx::query_as(KIDS_T).bind(tenant.as_uuid()),
        None => sqlx::query_as(KIDS_P),
    };
    on!(tx, query, fetch_all)
}

const OFF_T: &str = "SELECT s.credential_id, c.name, c.credential_type, c.properties, s.envelope \
     FROM credential_secret s JOIN credential c ON c.tenant_id = s.tenant_id AND c.id = s.credential_id \
     WHERE s.tenant_id = $1 AND s.credential_id > $2 AND s.kid <> $3 \
     ORDER BY s.credential_id LIMIT $4 FOR UPDATE OF s SKIP LOCKED";
const OFF_P: &str = "SELECT s.credential_id, c.name, c.credential_type, c.properties, s.envelope \
     FROM platform_credential_secret s JOIN platform_credential c ON c.id = s.credential_id \
     WHERE s.credential_id > $1 AND s.kid <> $2 \
     ORDER BY s.credential_id LIMIT $3 FOR UPDATE OF s SKIP LOCKED";

/// C6: up to `limit` vault rows after `after` that are off `current`, locked.
pub(crate) async fn off_current(
    tx: &mut Tx<'_, '_>,
    after: Uuid,
    current: &[u8],
    limit: i64,
) -> Result<Vec<SealedRow>, sqlx::Error> {
    let query = owned!(tx, query_as, OFF_T, OFF_P)
        .bind(after)
        .bind(current.to_vec())
        .bind(limit);
    let rows: Vec<SealedTuple> = on!(tx, query, fetch_all)?;
    Ok(rows.into_iter().map(sealed_row).collect())
}

const LEFT_T: &str = "SELECT count(*) FROM credential_secret WHERE tenant_id = $1 AND kid <> $2";
const LEFT_P: &str = "SELECT count(*) FROM platform_credential_secret WHERE kid <> $1";

/// C6: the vault rows of the transaction's owner off `current`.
pub(crate) async fn count_off_current(tx: &mut Tx<'_, '_>, current: &[u8]) -> Result<i64, sqlx::Error> {
    let query = owned!(tx, query_scalar, LEFT_T, LEFT_P).bind(current.to_vec());
    on!(tx, query, fetch_one)
}

const RESEAL_T: &str =
    "UPDATE credential_secret SET envelope = $3, kid = $4 WHERE tenant_id = $1 AND credential_id = $2";
const RESEAL_P: &str = "UPDATE platform_credential_secret SET envelope = $2, kid = $3 WHERE credential_id = $1";

/// C6: replaces the envelope of `credential` by `sealed`, keeping `updated_at` (rewrap changes
/// no `secretUpdatedAt`).
pub(crate) async fn reseal(tx: &mut Tx<'_, '_>, credential: Uuid, sealed: &Sealed) -> Result<(), sqlx::Error> {
    let query = owned!(tx, query, RESEAL_T, RESEAL_P)
        .bind(credential)
        .bind(sealed.envelope.as_slice())
        .bind(sealed.dek.bytes().as_slice());
    on!(tx, query, execute)?;
    Ok(())
}

const ONE_T: &str = "SELECT s.credential_id, c.name, c.credential_type, c.properties, s.envelope \
     FROM credential_secret s JOIN credential c ON c.tenant_id = s.tenant_id AND c.id = s.credential_id \
     WHERE s.tenant_id = $1 AND s.credential_id = $2 FOR UPDATE OF s";
const ONE_P: &str = "SELECT s.credential_id, c.name, c.credential_type, c.properties, s.envelope \
     FROM platform_credential_secret s JOIN platform_credential c ON c.id = s.credential_id \
     WHERE s.credential_id = $1 FOR UPDATE OF s";

/// C6: the vault row of `credential`, locked; `None` without a secret.
pub(crate) async fn sealed_one(tx: &mut Tx<'_, '_>, credential: Uuid) -> Result<Option<SealedRow>, sqlx::Error> {
    let query = owned!(tx, query_as, ONE_T, ONE_P).bind(credential);
    let row: Option<SealedTuple> = on!(tx, query, fetch_optional)?;
    Ok(row.map(sealed_row))
}

/// C6: removes the secret of `credential` in the transaction's scope.
pub(crate) async fn remove_any(tx: &mut Tx<'_, '_>, credential: Uuid) -> Result<bool, sqlx::Error> {
    let query = owned!(tx, query, REMOVE, REMOVE_P).bind(credential);
    Ok(on!(tx, query, execute)?.rows_affected() > 0)
}

/// The names of the computed attributes, in the contract's order.
pub const COMPUTED_ATTRIBUTES: [&str; 7] = [
    "secretSet",
    "secretUpdatedAt",
    "secretUpdatedBy",
    "lastTestedAt",
    "lastTestStatus",
    "lastTestCode",
    "lastUsedAt",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_without_a_secret_is_unset_with_nulls() {
        let map = attributes(&(Uuid::nil(), None, None, None, None, None, None));
        assert_eq!(map["secretSet"], json!(false));
        assert_eq!(map["secretUpdatedAt"], Value::Null);
        assert_eq!(map.keys().count(), COMPUTED_ATTRIBUTES.len());
        for name in COMPUTED_ATTRIBUTES {
            assert!(map.contains_key(name), "{name}");
        }
    }

    #[test]
    fn instants_are_rfc_3339_with_microseconds() {
        assert_eq!(
            instant(Some(1_700_000_000_123_456)),
            json!("2023-11-14T22:13:20.123456Z")
        );
    }
}

/// A `credentials` row as the webhook checks read it (spec p3/14 C3, C4, C5): the item's
/// columns, and whether a secret is set and who set it (`secretUpdatedBy`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WebhookCredential {
    /// Its id.
    pub id: Uuid,
    /// Its name, the natural key.
    pub name: String,
    /// Its type key.
    pub credential_type: String,
    /// `active`.
    pub active: bool,
    /// Its non-secret properties.
    pub properties: Value,
    /// Whether a secret is sealed.
    pub secret_set: bool,
    /// Who last set the secret (spec p3/05 C2).
    pub secret_updated_by: Option<Uuid>,
}

type WebhookCredentialRow = (Uuid, String, String, bool, Value, bool, Option<Uuid>);

// Both rows are read `FOR SHARE` (spec p3/14 C4): a run-as change of the bound flow and a
// change of this secret, at once, cannot each pass against the other's old row. The secret's
// row is locked inside the lateral subquery, since a lock cannot reach the nullable side of an
// outer join.
const WEBHOOK_CREDENTIAL: &str = "SELECT c.id, c.name, c.credential_type, c.active, c.properties, \
            s.credential_id IS NOT NULL, s.updated_by \
     FROM credential c \
     LEFT JOIN LATERAL (SELECT credential_id, updated_by FROM credential_secret \
         WHERE tenant_id = c.tenant_id AND credential_id = c.id FOR SHARE) s ON true \
     WHERE c.tenant_id = $1 AND c.name = $2 FOR SHARE OF c";

/// The tenant credential `name`, with its secret's state; `None` without one. A platform
/// transaction is refused: a webhook secret is a tenant credential.
pub(crate) async fn webhook_credential(
    tx: &mut Tx<'_, '_>,
    name: &str,
) -> Result<Option<WebhookCredential>, sqlx::Error> {
    let Some(tenant) = tx.tenant() else {
        return Ok(None);
    };
    let query = sqlx::query_as::<_, WebhookCredentialRow>(WEBHOOK_CREDENTIAL)
        .bind(tenant.as_uuid())
        .bind(name);
    let row = on!(tx, query, fetch_optional)?;
    Ok(row.map(
        |(id, name, credential_type, active, properties, secret_set, secret_updated_by)| WebhookCredential {
            id,
            name,
            credential_type,
            active,
            properties,
            secret_set,
            secret_updated_by,
        },
    ))
}

/// The tenant credential an `apis` item names (kn-dev spec p6/10 C6), with its secret's state;
/// `None` without one. A plain read: the step's API call takes no lock on it.
pub(crate) async fn api_credential(tx: &mut TenantTx<'_>, name: &str) -> Result<Option<ApiCredentialRow>, sqlx::Error> {
    let row: Option<(Uuid, String, String, bool, Value, bool)> = sqlx::query_as(
        "SELECT c.id, c.name, c.credential_type, c.active, c.properties, \
             EXISTS (SELECT 1 FROM credential_secret s WHERE s.tenant_id = c.tenant_id AND s.credential_id = c.id) \
         FROM credential c WHERE c.tenant_id = $1 AND c.name = $2",
    )
    .bind(tx.tenant().as_uuid())
    .bind(name)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map(
        |(id, name, credential_type, active, properties, secret_set)| ApiCredentialRow {
            id,
            name,
            credential_type,
            active,
            properties,
            secret_set,
        },
    ))
}

/// The vault's reader of a credential's state for the connector rules (kn-dev spec p10/16 R2).
pub(crate) struct Credentials;

impl core_metadata::connectors::CredentialReader for Credentials {
    fn read<'a>(
        &'a self,
        tx: &'a mut Tx<'_, '_>,
        name: &'a str,
    ) -> futures::future::BoxFuture<'a, Result<Option<core_metadata::connectors::Credential>, WriteError>> {
        Box::pin(async move {
            let Tx::Tenant(tx) = tx else { return Ok(None) };
            Ok(api_credential(tx, name)
                .await?
                .map(|row| core_metadata::connectors::Credential {
                    kind: row.credential_type,
                    active: row.active,
                    secret_set: row.secret_set,
                    properties: row.properties,
                }))
        })
    }
}

/// A credential row an api tool reads (kn-dev spec p6/10 C6): no secret.
#[derive(Clone, Debug)]
pub(crate) struct ApiCredentialRow {
    /// Its id.
    pub id: Uuid,
    /// Its name.
    pub name: String,
    /// Its type key.
    pub credential_type: String,
    /// `active`.
    pub active: bool,
    /// Its non-secret properties.
    pub properties: Value,
    /// Whether a secret is sealed.
    pub secret_set: bool,
}

/// The names of the tenant's webhook flows whose `trigger.config.secret` names the credential
/// `name`, active ones only with `active_only`, sorted.
pub(crate) async fn webhook_flows_naming(
    tx: &mut Tx<'_, '_>,
    name: &str,
    active_only: bool,
) -> Result<Vec<String>, sqlx::Error> {
    let Some(tenant) = tx.tenant() else {
        return Ok(Vec::new());
    };
    let query = sqlx::query_scalar::<_, String>(
        "SELECT name FROM flow WHERE tenant_id = $1 AND trigger->>'type' = 'webhook' \
         AND trigger->'config'->>'secret' = $2 AND (active OR NOT $3) ORDER BY name",
    )
    .bind(tenant.as_uuid())
    .bind(name)
    .bind(active_only);
    on!(tx, query, fetch_all)
}

/// The run-as email of the tenant's flow `name`, whatever its trigger (spec p3/14 C4: a secret
/// bound to it acts as that user once it is a webhook flow); `None` when there is no
/// such flow or it names no user. The outer `Option` is the flow, the inner its `runAs`.
pub(crate) async fn bound_flow_run_as(tx: &mut Tx<'_, '_>, name: &str) -> Result<Option<Option<String>>, sqlx::Error> {
    let Some(tenant) = tx.tenant() else {
        return Ok(None);
    };
    // `FOR SHARE` (spec p3/14 C4): the run-as user cannot change under the check.
    let query =
        sqlx::query_scalar::<_, Option<String>>("SELECT run_as FROM flow WHERE tenant_id = $1 AND name = $2 FOR SHARE")
            .bind(tenant.as_uuid())
            .bind(name);
    on!(tx, query, fetch_optional)
}

/// The envelope of the tenant credential `credential`, in a tenant transaction.
pub(crate) async fn tenant_envelope(tx: &mut TenantTx<'_>, credential: Uuid) -> Result<Option<Vec<u8>>, sqlx::Error> {
    sqlx::query_scalar(ENVELOPE_T)
        .bind(tx.tenant().as_uuid())
        .bind(credential)
        .fetch_optional(tx.conn())
        .await
}
