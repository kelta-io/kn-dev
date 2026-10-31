//! Spike (j): one `FOR UPDATE SKIP LOCKED` queue mechanism, shared by the transactional
//! outbox and the job queue (and, in the real `core-outbox`, bulk work and flow steps).
//!
//! Every queue family is the same table shape (`<q>`, `<q>_dead`, `<q>_partition`) and the
//! same five operations:
//!
//! | op | outbox (relay) | jobs (worker) |
//! |---|---|---|
//! | [`enqueue`] | in the business `TenantTx` | in the business `TenantTx` |
//! | [`claim`] | [`Hold::Transaction`]: rows stay locked by the open claim tx | [`Hold::Lease`]: rows stamped `locked_by` / `locked_until` |
//! | [`complete`] | `DELETE` on JetStream ack | `DELETE` (fenced by the lease token), or [`complete_in_tenant`] atomically with the job's own writes |
//! | [`retry`] | not used (ordering: a failed head blocks its partition) | `run_at = now() + backoff`, lease cleared |
//! | [`dead_letter`] | permanent publish errors | `attempts >= max_attempts` |
//!
//! The two holding modes are the only difference. A transaction hold needs no lease column
//! write (two writes per item: INSERT + DELETE) and a crashed holder releases instantly when
//! its connection drops; it suits work of milliseconds. A lease costs an extra UPDATE per claim
//! and releases only when it expires, but survives across transactions; it suits work of
//! seconds to minutes.
//!
//! Ordering: a [`QueueOrder::Partitioned`] queue is drained one partition at a time, in `seq`
//! order, by whoever holds that partition's row lock ([`claim_partition`]).

use std::time::Duration;

use sqlx::postgres::PgListener;
use sqlx::{AssertSqlSafe, Row};
use uuid::Uuid;

use crate::error::{DbError, Result};
use crate::ident::Ident;
use crate::tenant::TenantId;
use crate::tx::{PlatformTx, TenantTx};

/// How a queue is drained.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueOrder {
    /// One partition at a time, in `seq` order (outbox: per-aggregate ordering). The primary
    /// key is `(partition, seq)`, so the drain scan and the ack `DELETE` share one index.
    Partitioned { partitions: i16 },
    /// Due order across the table: `run_at`, then `seq` (jobs).
    Scheduled,
}

/// Autovacuum settings applied to the live queue table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VacuumTuning {
    /// Postgres defaults (scale factor 0.2: a vacuum only after 20 % of the table is dead).
    Default,
    /// Queue-shaped: vacuum after a fixed number of dead rows, no cost delay.
    Queue { dead_rows: u32 },
}

/// A queue family: `<name>` (live), `<name>_dead` (dead letters), `<name>_partition`.
#[derive(Clone, Debug)]
pub struct QueueTable {
    name: Ident,
    dead: Ident,
    part: Ident,
    order: QueueOrder,
}

impl QueueTable {
    pub fn new(name: &str, order: QueueOrder) -> Result<Self> {
        if let QueueOrder::Partitioned { partitions } = order
            && !(1..=1024).contains(&partitions)
        {
            return Err(DbError::Builder(format!(
                "partitions must be 1..=1024, got {partitions}"
            )));
        }
        Ok(Self {
            name: Ident::table(name)?,
            dead: Ident::table(&format!("{name}_dead"))?,
            part: Ident::table(&format!("{name}_partition"))?,
            order,
        })
    }

    pub fn order(&self) -> QueueOrder {
        self.order
    }

    pub fn partitions(&self) -> i16 {
        match self.order {
            QueueOrder::Partitioned { partitions } => partitions,
            QueueOrder::Scheduled => 1,
        }
    }

    pub fn name(&self) -> &str {
        self.name.as_str()
    }

    fn partitioned(&self) -> bool {
        matches!(self.order, QueueOrder::Partitioned { .. })
    }
}

/// Creates the queue family. Platform DDL: run it in a `PlatformTx` that switched to the
/// platform role, so the tables are owned by the BYPASSRLS role and the app role is a plain
/// grantee that RLS applies to (spike a, role-split policy).
pub async fn create_queue(tx: &mut PlatformTx, q: &QueueTable, vacuum: VacuumTuning) -> Result<()> {
    let (t, d, p) = (q.name.quoted(), q.dead.quoted(), q.part.quoted());
    let reloptions = match vacuum {
        VacuumTuning::Default => String::new(),
        VacuumTuning::Queue { dead_rows } => format!(
            " WITH (autovacuum_vacuum_scale_factor = 0, autovacuum_vacuum_threshold = {dead_rows}, \
             autovacuum_vacuum_insert_scale_factor = 0, autovacuum_vacuum_insert_threshold = {dead_rows}, \
             autovacuum_vacuum_cost_delay = 0)"
        ),
    };
    let key = if q.partitioned() {
        "PRIMARY KEY (partition, seq)"
    } else {
        "PRIMARY KEY (seq)"
    };
    let mut ddl = vec![
        format!(
            "CREATE TABLE {t} (\
               seq bigint GENERATED ALWAYS AS IDENTITY,\
               id uuid NOT NULL,\
               tenant_id uuid NOT NULL,\
               partition smallint NOT NULL,\
               kind text NOT NULL,\
               payload bytea NOT NULL,\
               attempts integer NOT NULL DEFAULT 0,\
               max_attempts integer NOT NULL DEFAULT 0,\
               run_at timestamptz NOT NULL DEFAULT now(),\
               locked_by uuid,\
               locked_until timestamptz,\
               last_error text,\
               created_at timestamptz NOT NULL DEFAULT clock_timestamp(),\
               {key}){reloptions}"
        ),
        format!(
            "CREATE TABLE {d} (\
               seq bigint PRIMARY KEY, id uuid NOT NULL, tenant_id uuid NOT NULL,\
               partition smallint NOT NULL, kind text NOT NULL, payload bytea NOT NULL,\
               attempts integer NOT NULL, max_attempts integer NOT NULL,\
               run_at timestamptz NOT NULL, created_at timestamptz NOT NULL,\
               last_error text, dead_at timestamptz NOT NULL DEFAULT now())"
        ),
        format!("CREATE TABLE {p} (partition smallint PRIMARY KEY)"),
        format!(
            "INSERT INTO {p} (partition) SELECT generate_series(0, {}::smallint - 1)",
            q.partitions()
        ),
    ];
    if !q.partitioned() {
        let idx = Ident::table(&format!("{}_due", q.name.as_str()))?;
        ddl.push(format!(
            "CREATE INDEX {} ON {t} (run_at, seq)",
            idx.quoted()
        ));
    }
    for table in [&t, &d] {
        ddl.push(format!("ALTER TABLE {table} ENABLE ROW LEVEL SECURITY"));
        ddl.push(format!("ALTER TABLE ONLY {table} FORCE ROW LEVEL SECURITY"));
        ddl.push(format!(
            "CREATE POLICY tenant_isolation ON {table} FOR ALL \
             USING (((tenant_id)::text = current_setting('app.current_tenant_id'::text, true))) \
             WITH CHECK (((tenant_id)::text = current_setting('app.current_tenant_id'::text, true)))"
        ));
    }
    // The app role enqueues (INSERT) and completes jobs in the tenant's own transaction
    // (SELECT + DELETE); RLS applies to it. Dead letters and partitions are platform-only.
    ddl.push(format!(
        "GRANT SELECT, INSERT, UPDATE, DELETE ON {t} TO SESSION_USER"
    ));
    let conn = tx.conn();
    for stmt in ddl {
        // Audited: validated, quoted identifiers and integer literals only.
        sqlx::query(AssertSqlSafe(stmt)).execute(&mut *conn).await?;
    }
    Ok(())
}

/// A new queue item. The tenant is not a field: it is always the enqueuing `TenantTx`'s.
#[derive(Clone, Debug)]
pub struct NewItem<'a> {
    /// Stable item id. Outbox: the event id, which is also the `Nats-Msg-Id`.
    pub id: Uuid,
    /// Partition (`0..partitions`). Outbox: a stable hash of the aggregate key.
    pub partition: i16,
    /// Outbox: the NATS subject. Jobs: the job type.
    pub kind: &'a str,
    pub payload: &'a [u8],
    /// Jobs: attempts before the item is dead-lettered. Outbox: 0 (never retried by count).
    pub max_attempts: i32,
    /// Jobs: earliest run time; `None` = now.
    pub delay: Option<Duration>,
}

/// Inserts one item in the caller's tenant transaction, so it commits or rolls back with the
/// business write. With `notify`, the same statement queues `pg_notify(channel)`, which
/// Postgres delivers only if the transaction commits.
pub async fn enqueue(
    tx: &mut TenantTx,
    q: &QueueTable,
    item: &NewItem<'_>,
    notify: Option<&str>,
) -> Result<i64> {
    if item.partition < 0 || item.partition >= q.partitions() {
        return Err(DbError::Builder(format!(
            "partition {} out of range 0..{}",
            item.partition,
            q.partitions()
        )));
    }
    let t = q.name.quoted();
    let insert = format!(
        "INSERT INTO {t} (id, tenant_id, partition, kind, payload, max_attempts, run_at) \
         VALUES ($1, $2, $3, $4, $5, $6, now() + $7::float8 * interval '1 millisecond') RETURNING seq"
    );
    let sql = match notify {
        None => insert,
        Some(_) => format!(
            "WITH ins AS ({insert}), n AS (SELECT pg_notify($8, '')::text AS x FROM ins) \
             SELECT ins.seq FROM ins, n"
        ),
    };
    let delay_ms = item.delay.map_or(0.0, |d| d.as_secs_f64() * 1000.0);
    let tenant = tx.tenant().as_uuid();
    // Audited: validated, quoted table name; every value is a parameter.
    let mut query = sqlx::query_scalar::<_, i64>(AssertSqlSafe(sql))
        .bind(item.id)
        .bind(tenant)
        .bind(item.partition)
        .bind(item.kind)
        .bind(item.payload)
        .bind(item.max_attempts)
        .bind(delay_ms);
    if let Some(channel) = notify {
        query = query.bind(channel);
    }
    Ok(query.fetch_one(tx.conn()).await?)
}

/// How a claim holds its items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    /// Row locks held by the claiming transaction until it commits. Nothing is written at
    /// claim time; a crash releases the items as soon as Postgres sees the connection drop.
    Transaction,
    /// A lease written into the row (`locked_by`, `locked_until`, `attempts + 1`), committed by
    /// the claim transaction. The worker processes outside any transaction and finishes with a
    /// fenced [`complete`] / [`retry`] / [`dead_letter`].
    Lease { owner: Uuid, duration: Duration },
}

/// Proof of a lease: who claimed, and which attempt. Every finishing call matches both, so a
/// worker whose lease expired (and was re-claimed) changes nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeaseToken {
    pub owner: Uuid,
    pub attempt: i32,
}

/// A claimed item.
#[derive(Clone, Debug)]
pub struct Claimed {
    pub seq: i64,
    pub id: Uuid,
    pub tenant: TenantId,
    pub partition: i16,
    pub kind: String,
    pub payload: Vec<u8>,
    pub attempts: i32,
    pub max_attempts: i32,
    /// `created_at` (insert time, before commit) as Unix microseconds.
    pub created_us: i64,
    /// Set for [`Hold::Lease`] claims.
    pub lease: Option<LeaseToken>,
}

const COLS: &str = "seq, id, tenant_id, partition, kind, payload, attempts, max_attempts, \
                    (extract(epoch from created_at) * 1000000)::bigint AS created_us";
const LEASE_COLS: &str = "t.seq, t.id, t.tenant_id, t.partition, t.kind, t.payload, t.attempts, \
                          t.max_attempts, (extract(epoch from t.created_at) * 1000000)::bigint AS created_us";

/// Claims up to `limit` available items with `FOR UPDATE SKIP LOCKED`.
///
/// - Partitioned queues: only `partition`, oldest `seq` first. Call [`claim_partition`] in the
///   same transaction first, so nobody else drains that partition meanwhile.
/// - Scheduled queues: due items (`run_at <= now()`), oldest `run_at` first.
///
/// "Available" also means "not under a live lease", in both orders.
pub async fn claim(
    tx: &mut PlatformTx,
    q: &QueueTable,
    partition: Option<i16>,
    limit: i64,
    hold: Hold,
) -> Result<Vec<Claimed>> {
    let t = q.name.quoted();
    let (filter, order) = match (q.order, partition) {
        (QueueOrder::Partitioned { .. }, Some(_)) => ("partition = $1", "seq"),
        (QueueOrder::Partitioned { .. }, None) => {
            return Err(DbError::Builder(
                "a partitioned queue is claimed one partition at a time".into(),
            ));
        }
        (QueueOrder::Scheduled, _) => ("run_at <= now() AND $1::smallint IS NOT NULL", "run_at, seq"),
    };
    let pick = format!(
        "SELECT seq FROM {t} WHERE {filter} AND (locked_until IS NULL OR locked_until < now()) \
         ORDER BY {order} LIMIT $2 FOR UPDATE SKIP LOCKED"
    );
    let partition = partition.unwrap_or(0);
    let conn = tx.conn();
    let rows = match hold {
        Hold::Transaction => {
            let sql = format!("SELECT {COLS} FROM {t} WHERE seq IN ({pick}) ORDER BY seq");
            let sql = if q.partitioned() {
                // Keep the PK prefix in the outer lookup too.
                format!(
                    "SELECT {COLS} FROM {t} WHERE partition = $1 AND seq IN ({pick}) ORDER BY seq"
                )
            } else {
                sql
            };
            // Audited: validated, quoted table name; values bound.
            sqlx::query(AssertSqlSafe(sql))
                .bind(partition)
                .bind(limit)
                .fetch_all(&mut *conn)
                .await?
        }
        Hold::Lease { owner, duration } => {
            let pk = if q.partitioned() {
                "t.partition = $1 AND t.seq = c.seq"
            } else {
                "t.seq = c.seq"
            };
            let sql = format!(
                "WITH c AS ({pick}) UPDATE {t} t SET locked_by = $3, \
                 locked_until = now() + $4::float8 * interval '1 millisecond', \
                 attempts = t.attempts + 1 FROM c WHERE {pk} RETURNING {LEASE_COLS}"
            );
            let mut rows = sqlx::query(AssertSqlSafe(sql))
                .bind(partition)
                .bind(limit)
                .bind(owner)
                .bind(duration.as_secs_f64() * 1000.0)
                .fetch_all(&mut *conn)
                .await?;
            rows.sort_by_key(|r| r.try_get::<i64, _>("seq").unwrap_or(i64::MAX));
            rows
        }
    };
    rows.iter()
        .map(|r| {
            let attempts: i32 = r.try_get("attempts")?;
            Ok(Claimed {
                seq: r.try_get("seq")?,
                id: r.try_get("id")?,
                tenant: TenantId::from_uuid(r.try_get("tenant_id")?)?,
                partition: r.try_get("partition")?,
                kind: r.try_get("kind")?,
                payload: r.try_get("payload")?,
                attempts,
                max_attempts: r.try_get("max_attempts")?,
                created_us: r.try_get("created_us")?,
                lease: match hold {
                    Hold::Transaction => None,
                    Hold::Lease { owner, .. } => Some(LeaseToken {
                        owner,
                        attempt: attempts,
                    }),
                },
            })
        })
        .collect()
}

/// Locks one partition that has work, `FOR UPDATE SKIP LOCKED`, for the rest of `tx`. The
/// scan starts at `start` and wraps, so relays rotate instead of all fighting over partition 0.
/// `None` = every partition with work is held by someone else, or there is no work.
pub async fn claim_partition(tx: &mut PlatformTx, q: &QueueTable, start: i16) -> Result<Option<i16>> {
    let (t, p) = (q.name.quoted(), q.part.quoted());
    let n = q.partitions();
    let sql = format!(
        "SELECT p.partition FROM {p} p \
         WHERE EXISTS (SELECT 1 FROM {t} o WHERE o.partition = p.partition) \
         ORDER BY (p.partition - $1 + {n}) % {n} LIMIT 1 FOR UPDATE OF p SKIP LOCKED"
    );
    // Audited: validated, quoted table names; integer literal; values bound.
    Ok(sqlx::query_scalar::<_, i16>(AssertSqlSafe(sql))
        .bind(start.rem_euclid(n))
        .fetch_optional(tx.conn())
        .await?)
}

/// Completes (deletes) items. Transaction-held items: pass `lease = None`; the claim's row
/// locks are the fence. Leased items: one call per item with its token. Returns rows deleted;
/// fewer than asked means a lease was lost.
pub async fn complete(
    tx: &mut PlatformTx,
    q: &QueueTable,
    partition: i16,
    seqs: &[i64],
    lease: Option<LeaseToken>,
) -> Result<u64> {
    let t = q.name.quoted();
    let part = if q.partitioned() { " AND partition = $2" } else { "" };
    let done = match lease {
        None => {
            let sql = format!("DELETE FROM {t} WHERE seq = ANY($1){part}");
            let query = sqlx::query(AssertSqlSafe(sql)).bind(seqs);
            let query = if q.partitioned() { query.bind(partition) } else { query };
            // Audited: validated, quoted table name; values bound.
            query.execute(tx.conn()).await?
        }
        Some(l) => {
            let part = if q.partitioned() { " AND partition = $4" } else { "" };
            let sql = format!(
                "DELETE FROM {t} WHERE seq = ANY($1) AND locked_by = $2 AND attempts = $3{part}"
            );
            let query = sqlx::query(AssertSqlSafe(sql))
                .bind(seqs)
                .bind(l.owner)
                .bind(l.attempt);
            let query = if q.partitioned() { query.bind(partition) } else { query };
            // Audited: validated, quoted table name; values bound.
            query.execute(tx.conn()).await?
        }
    };
    Ok(done.rows_affected())
}

/// Completes a leased item inside the tenant's own transaction, so the job's writes (records,
/// outbox events, follow-up jobs) and its completion commit or roll back together. `false` =
/// the lease was lost: the caller must roll back.
pub async fn complete_in_tenant(
    tx: &mut TenantTx,
    q: &QueueTable,
    item: &Claimed,
) -> Result<bool> {
    let lease = item.lease.ok_or_else(|| {
        DbError::Builder("complete_in_tenant needs a leased item".into())
    })?;
    let t = q.name.quoted();
    let sql = format!(
        "DELETE FROM {t} WHERE seq = $1 AND locked_by = $2 AND attempts = $3 \
         AND partition = $4 AND tenant_id = $5"
    );
    let tenant = tx.tenant().as_uuid();
    // Audited: validated, quoted table name; values bound.
    let done = sqlx::query(AssertSqlSafe(sql))
        .bind(item.seq)
        .bind(lease.owner)
        .bind(lease.attempt)
        .bind(item.partition)
        .bind(tenant)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected() == 1)
}

/// Releases a leased item for another attempt at `now() + delay`, recording the error.
/// `false` = the lease was lost.
pub async fn retry(
    tx: &mut PlatformTx,
    q: &QueueTable,
    item: &Claimed,
    error: &str,
    delay: Duration,
) -> Result<bool> {
    let lease = item
        .lease
        .ok_or_else(|| DbError::Builder("retry needs a leased item".into()))?;
    let t = q.name.quoted();
    let sql = format!(
        "UPDATE {t} SET run_at = now() + $5::float8 * interval '1 millisecond', \
         locked_by = NULL, locked_until = NULL, last_error = $6 \
         WHERE seq = $1 AND locked_by = $2 AND attempts = $3 AND partition = $4"
    );
    // Audited: validated, quoted table name; values bound.
    let done = sqlx::query(AssertSqlSafe(sql))
        .bind(item.seq)
        .bind(lease.owner)
        .bind(lease.attempt)
        .bind(item.partition)
        .bind(delay.as_secs_f64() * 1000.0)
        .bind(error)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected() == 1)
}

/// Extends a lease (heartbeat for long jobs). `false` = the lease was already lost.
pub async fn extend_lease(
    tx: &mut PlatformTx,
    q: &QueueTable,
    item: &Claimed,
    duration: Duration,
) -> Result<bool> {
    let lease = item
        .lease
        .ok_or_else(|| DbError::Builder("extend_lease needs a leased item".into()))?;
    let t = q.name.quoted();
    let sql = format!(
        "UPDATE {t} SET locked_until = now() + $5::float8 * interval '1 millisecond' \
         WHERE seq = $1 AND locked_by = $2 AND attempts = $3 AND partition = $4"
    );
    // Audited: validated, quoted table name; values bound.
    let done = sqlx::query(AssertSqlSafe(sql))
        .bind(item.seq)
        .bind(lease.owner)
        .bind(lease.attempt)
        .bind(item.partition)
        .bind(duration.as_secs_f64() * 1000.0)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected() == 1)
}

/// Moves an item to `<q>_dead` with `error`, in one statement. For a leased item the move is
/// fenced by its token. `false` = nothing moved (lease lost, or already gone).
pub async fn dead_letter(
    tx: &mut PlatformTx,
    q: &QueueTable,
    item: &Claimed,
    error: &str,
) -> Result<bool> {
    let (t, d) = (q.name.quoted(), q.dead.quoted());
    // A transaction-held item's fence is the claim's row lock; bind a token that matches
    // nothing extra (`$2`/`$3` unused) so both shapes share one statement.
    let f = match item.lease {
        Some(_) => " AND locked_by = $2 AND attempts = $3",
        None => " AND $2::uuid IS NOT NULL AND $3::int IS NOT NULL",
    };
    let (owner, attempt) = item.lease.map_or((Uuid::nil(), 0), |l| (l.owner, l.attempt));
    let sql = format!(
        "WITH moved AS (DELETE FROM {t} WHERE seq = $1 AND partition = $4{f} RETURNING *) \
         INSERT INTO {d} (seq, id, tenant_id, partition, kind, payload, attempts, max_attempts, \
           run_at, created_at, last_error) \
         SELECT seq, id, tenant_id, partition, kind, payload, attempts, max_attempts, run_at, \
           created_at, $5 FROM moved"
    );
    // Audited: validated, quoted table names; values bound.
    let done = sqlx::query(AssertSqlSafe(sql))
        .bind(item.seq)
        .bind(owner)
        .bind(attempt)
        .bind(item.partition)
        .bind(error)
        .execute(tx.conn())
        .await?;
    Ok(done.rows_affected() == 1)
}

/// `(live, dead)` item counts.
pub async fn depth(tx: &mut PlatformTx, q: &QueueTable) -> Result<(i64, i64)> {
    let (t, d) = (q.name.quoted(), q.dead.quoted());
    let sql = format!("SELECT (SELECT count(*) FROM {t}), (SELECT count(*) FROM {d})");
    // Audited: validated, quoted table names.
    let row = sqlx::query(AssertSqlSafe(sql)).fetch_one(tx.conn()).await?;
    Ok((row.try_get(0)?, row.try_get(1)?))
}

/// Dead letters, oldest first (ops view / tests).
pub async fn dead_items(tx: &mut PlatformTx, q: &QueueTable) -> Result<Vec<(i64, i32, String)>> {
    let d = q.dead.quoted();
    let sql = format!("SELECT seq, attempts, coalesce(last_error, '') FROM {d} ORDER BY seq");
    // Audited: validated, quoted table name.
    let rows = sqlx::query(AssertSqlSafe(sql)).fetch_all(tx.conn()).await?;
    rows.iter()
        .map(|r| Ok((r.try_get(0)?, r.try_get(1)?, r.try_get(2)?)))
        .collect()
}

/// `LISTEN` wake-ups for a relay. The connection carries no tenant or table access: it only
/// receives notification channel names. Notifications sent while it is reconnecting are lost,
/// which is why every consumer also polls.
pub struct Wakeups {
    listener: PgListener,
}

impl Wakeups {
    pub async fn connect(url: &str, channel: &str) -> Result<Self> {
        let mut listener = PgListener::connect(url).await?;
        listener.listen(channel).await?;
        Ok(Self { listener })
    }

    /// Waits for the next notification. On a dropped connection sqlx reconnects and
    /// re-listens; that surfaces here as `Ok(false)` ("you may have missed some").
    pub async fn recv(&mut self) -> Result<bool> {
        Ok(self.listener.try_recv().await?.is_some())
    }
}

/// Drops the queue family (spike resets between scenarios).
pub async fn drop_queue(tx: &mut PlatformTx, q: &QueueTable) -> Result<()> {
    let sql = format!(
        "DROP TABLE IF EXISTS {}, {}, {}",
        q.name.quoted(),
        q.dead.quoted(),
        q.part.quoted()
    );
    // Audited: validated, quoted identifiers.
    sqlx::query(AssertSqlSafe(sql)).execute(tx.conn()).await?;
    Ok(())
}
