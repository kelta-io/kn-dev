//! Work that runs alone across processes ([`Db::exclusively`], kn-dev spec p4/07 C27): one
//! advisory lock held over many transactions, for a job whose transactions must not interleave
//! with another process's run of the same job.
//!
//! The lock is transaction-scoped and held by an open transaction that touches no table, on a
//! connection of its own. A session-scoped lock would not work through PgBouncer in transaction
//! mode, where the next statement may run on another server connection; an open transaction pins
//! its server connection. The connection is outside the pool, so the work has the whole pool, one
//! connection included.

use std::pin::Pin;
use std::time::Duration;

use sqlx::{Connection as _, Executor as _, PgConnection};

use crate::error::{DbError, Result};
use crate::tx::Db;

/// How long a process that found the lock taken waits before it asks again. It waits with no
/// transaction open: a waiter blocked inside Postgres would hold one of PgBouncer's server
/// connections, and enough of them would leave none for the holder's work.
const RETRY: Duration = Duration::from_millis(250);

/// How often the holder's transaction runs a statement, well within the idle limit a server or a
/// pooler may put on it (`idle_in_transaction_session_timeout`).
const HEARTBEAT: Duration = Duration::from_secs(15);

impl Db {
    /// Runs `work` while this process alone holds the advisory lock `key` in this database, and
    /// answers its output. `work` opens its own transactions on this pool. Another holder is
    /// waited for without a limit, as `migrate`'s own lock is; each statement on the lock's
    /// connection has the acquire timeout of `label`'s platform transactions.
    ///
    /// Dropping the future, or the process dying, ends the lock's transaction and so the lock.
    /// Never nest it under the same key: the inner call waits for the outer one for ever.
    ///
    /// # Errors
    ///
    /// The lock's connection failing. While `work` runs, `work` is dropped (its open transaction
    /// rolls back) and the error is answered, since another process may hold the lock by then; so
    /// `work` must be safe to rerun.
    pub fn exclusively<F: Future>(
        &self,
        label: &'static str,
        key: i64,
        work: F,
    ) -> impl Future<Output = Result<F::Output>> {
        // Boxed here, before any future holds it: each `async fn` that took `work` by value would
        // add its whole size to its own, and a long job's future then overflows its caller's stack.
        self.exclusively_with(label, key, HEARTBEAT, Box::pin(work))
    }

    pub(crate) async fn exclusively_with<F: Future>(
        &self,
        label: &'static str,
        key: i64,
        heartbeat: Duration,
        mut work: Pin<Box<F>>,
    ) -> Result<F::Output> {
        let limit = self.timeouts().platform(label).acquire;
        let mut conn = within(limit, PgConnection::connect_with(&self.connect_options())).await?;
        let mut waiting = false;
        while !within(limit, try_lock(&mut conn, key)).await? {
            if !waiting {
                tracing::info!(label, "another process holds the lock; waiting for it");
                waiting = true;
            }
            tokio::time::sleep(RETRY).await;
        }
        let output = loop {
            tokio::select! {
                output = &mut work => break output,
                () = tokio::time::sleep(heartbeat) => {
                    within(limit, conn.execute("SELECT 1")).await?;
                }
            }
        };
        // It answers only on the connection that took the lock: the lock was held to the end.
        within(limit, conn.execute("ROLLBACK")).await?;
        let _ = conn.close().await;
        Ok(output)
    }
}

/// Opens a transaction on `conn` and takes `key` in it; with the lock taken elsewhere, leaves no
/// transaction open and answers `false`.
async fn try_lock(conn: &mut PgConnection, key: i64) -> std::result::Result<bool, sqlx::Error> {
    conn.execute("BEGIN").await?;
    let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
        .bind(key)
        .fetch_one(&mut *conn)
        .await?;
    if !locked {
        conn.execute("ROLLBACK").await?;
    }
    Ok(locked)
}

async fn within<T>(limit: Duration, answer: impl Future<Output = std::result::Result<T, sqlx::Error>>) -> Result<T> {
    Ok(tokio::time::timeout(limit, answer)
        .await
        .map_err(|_| DbError::PoolTimeout)??)
}
