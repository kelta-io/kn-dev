//! The relay: outbox rows to JetStream.
//!
//! Each relay process runs `tasks` drain loops. One loop iteration is one platform transaction:
//!
//! 1. `claim_partition`: lock one partition with work (`FOR UPDATE SKIP LOCKED` on the
//!    partition row), so no other relay task, here or in another process, drains it meanwhile;
//! 2. `claim` up to `batch` rows of that partition in `seq` order (transaction hold);
//! 3. publish them all pipelined on one connection, `Nats-Msg-Id` = event id, and await acks
//!    in order;
//! 4. `DELETE` the acked prefix; dead-letter a permanently failing head row; commit.
//!
//! A crash anywhere before the commit rolls the transaction back when Postgres sees the
//! connection drop: the rows are still there and the partition is free, so another relay
//! re-publishes them, and JetStream's duplicate window drops the copies it already stored.

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_nats::jetstream::{self, context::PublishErrorKind};
use bytes::Bytes;
use kn_db::queue::{self, Hold, QueueTable, Wakeups};
use kn_db::{Db, begin_platform};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::envelope::{OUTBOX_SEQ_HEADER, TENANT_ID_HEADER};
use crate::error::{Error, Result};
use crate::outbox::WAKE_CHANNEL;

#[derive(Clone, Debug)]
pub struct RelayConfig {
    /// Concurrent drain loops in this process (each holds one partition at a time).
    pub tasks: usize,
    /// Rows per claim.
    pub batch: i64,
    /// Poll fallback when no notification arrives.
    pub poll: Duration,
    /// Enforced timeout for each JetStream send and ack (rule 8).
    pub ack_timeout: Duration,
    /// Test failpoint: probability per batch of an immediate `exit(137)` (no unwinding, like
    /// kill -9) after the acks, before the DELETE
    /// (the "published but not marked" crash window).
    pub failpoint_after_ack: f64,
    /// Per-ack log (`seq ack_us created_us duplicate partition`) for lag analysis.
    pub ack_log: Option<PathBuf>,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            tasks: 4,
            batch: 500,
            poll: Duration::from_millis(250),
            ack_timeout: Duration::from_secs(5),
            failpoint_after_ack: 0.0,
            ack_log: None,
        }
    }
}

#[derive(Default, Debug)]
pub struct RelayStats {
    pub published: AtomicU64,
    pub duplicates: AtomicU64,
    pub batches: AtomicU64,
    pub transient_errors: AtomicU64,
    pub dead_lettered: AtomicU64,
}

struct Ack {
    seq: i64,
    ack_us: i64,
    created_us: i64,
    duplicate: bool,
    partition: i16,
}

enum Drained {
    /// Nothing claimable: wait for a wake-up.
    Idle,
    /// Drained a batch of `partition`; `transient` = stopped early on a retryable error.
    Batch { partition: i16, transient: bool },
}

pub struct Relay {
    db: Db,
    js: jetstream::Context,
    outbox: QueueTable,
    cfg: RelayConfig,
    stats: Arc<RelayStats>,
}

pub fn now_us() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_micros()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

impl Relay {
    pub fn new(db: Db, js: jetstream::Context, outbox: QueueTable, cfg: RelayConfig) -> Self {
        Self {
            db,
            js,
            outbox,
            cfg,
            stats: Arc::new(RelayStats::default()),
        }
    }

    pub fn stats(&self) -> Arc<RelayStats> {
        self.stats.clone()
    }

    /// Runs until `cancel` fires. `listen_url` is the database URL for the `LISTEN` connection.
    pub async fn run(self, listen_url: String, cancel: CancellationToken) -> Result<()> {
        let (wake_tx, wake_rx) = watch::channel(0u64);
        let listener = tokio::spawn(listen_loop(listen_url, wake_tx, cancel.clone()));

        let (ack_tx, ack_rx) = mpsc::unbounded_channel::<Ack>();
        let ack_writer = self
            .cfg
            .ack_log
            .clone()
            .map(|path| tokio::spawn(ack_log_loop(path, ack_rx)));

        let this = Arc::new(self);
        let mut tasks = tokio::task::JoinSet::new();
        let partitions = this.outbox.partitions();
        for i in 0..this.cfg.tasks {
            let this = this.clone();
            let cancel = cancel.clone();
            let wake = wake_rx.clone();
            let ack_tx = ack_tx.clone();
            let start = i16::try_from(i * usize::try_from(partitions).unwrap_or(1) / this.cfg.tasks.max(1))
                .unwrap_or(0);
            tasks.spawn(async move { this.drain_loop(start, wake, ack_tx, cancel).await });
        }
        drop(ack_tx);
        while let Some(res) = tasks.join_next().await {
            if let Ok(Err(e)) = res {
                eprintln!("relay task ended with error: {e}");
            }
        }
        listener.abort();
        if let Some(w) = ack_writer {
            let _ = w.await;
        }
        Ok(())
    }

    async fn drain_loop(
        &self,
        mut start: i16,
        mut wake: watch::Receiver<u64>,
        acks: mpsc::UnboundedSender<Ack>,
        cancel: CancellationToken,
    ) -> Result<()> {
        let mut backoff = Duration::from_millis(50);
        while !cancel.is_cancelled() {
            // Mark the current wake-up generation as seen *before* looking for work, so a
            // notification that lands between an empty claim and the wait is not lost.
            wake.borrow_and_update();
            match self.drain_once(start, &acks).await {
                Ok(Drained::Batch { partition, transient }) => {
                    start = (partition + 1).rem_euclid(self.outbox.partitions());
                    if transient {
                        self.stats.transient_errors.fetch_add(1, Ordering::Relaxed);
                        tokio::select! {
                            () = tokio::time::sleep(backoff) => {}
                            () = cancel.cancelled() => break,
                        }
                        backoff = (backoff * 2).min(Duration::from_secs(2));
                    } else {
                        backoff = Duration::from_millis(50);
                    }
                }
                Ok(Drained::Idle) => {
                    tokio::select! {
                        _ = wake.changed() => {}
                        () = tokio::time::sleep(self.cfg.poll) => {}
                        () = cancel.cancelled() => break,
                    }
                }
                Err(e) => {
                    self.stats.transient_errors.fetch_add(1, Ordering::Relaxed);
                    eprintln!("relay: {e}");
                    tokio::select! {
                        () = tokio::time::sleep(backoff) => {}
                        () = cancel.cancelled() => break,
                    }
                    backoff = (backoff * 2).min(Duration::from_secs(2));
                }
            }
        }
        Ok(())
    }

    async fn drain_once(&self, start: i16, acks: &mpsc::UnboundedSender<Ack>) -> Result<Drained> {
        let mut tx = begin_platform(&self.db).await?;
        let Some(partition) = queue::claim_partition(&mut tx, &self.outbox, start).await? else {
            tx.rollback().await?;
            return Ok(Drained::Idle);
        };
        let rows = queue::claim(&mut tx, &self.outbox, Some(partition), self.cfg.batch, Hold::Transaction).await?;
        if rows.is_empty() {
            tx.rollback().await?;
            return Ok(Drained::Batch { partition, transient: false });
        }

        // Publish everything first (pipelined on one connection, so the server stores them in
        // this order), then await the acks in order.
        let mut pending = Vec::with_capacity(rows.len());
        let mut failure: Option<(usize, Error, bool)> = None; // (row index, error, permanent)
        for (i, row) in rows.iter().enumerate() {
            let msg = jetstream::message::PublishMessage::build()
                .payload(Bytes::copy_from_slice(&row.payload))
                .message_id(row.id.to_string())
                .header(TENANT_ID_HEADER, row.tenant.to_string().as_str())
                .header(OUTBOX_SEQ_HEADER, row.seq.to_string().as_str());
            match tokio::time::timeout(self.cfg.ack_timeout, self.js.send_publish(row.kind.clone(), msg)).await {
                Ok(Ok(fut)) => pending.push(fut),
                Ok(Err(e)) => {
                    let permanent = e.kind() == PublishErrorKind::MaxPayloadExceeded;
                    failure = Some((i, Error::nats(e), permanent));
                    break;
                }
                Err(_) => {
                    failure = Some((i, Error::Nats("send timed out".into()), false));
                    break;
                }
            }
        }
        let mut acked = Vec::with_capacity(pending.len());
        for (i, fut) in pending.into_iter().enumerate() {
            match tokio::time::timeout(self.cfg.ack_timeout, fut.into_future()).await {
                Ok(Ok(ack)) => {
                    let row = &rows[i];
                    acked.push(row.seq);
                    if ack.duplicate {
                        self.stats.duplicates.fetch_add(1, Ordering::Relaxed);
                    }
                    let _ = acks.send(Ack {
                        seq: row.seq,
                        ack_us: now_us(),
                        created_us: row.created_us,
                        duplicate: ack.duplicate,
                        partition,
                    });
                }
                Ok(Err(e)) => {
                    let permanent = e.kind() == PublishErrorKind::MaxPayloadExceeded;
                    if failure.as_ref().is_none_or(|(j, _, _)| i < *j) {
                        failure = Some((i, Error::nats(e), permanent));
                    }
                    break;
                }
                Err(_) => {
                    if failure.as_ref().is_none_or(|(j, _, _)| i < *j) {
                        failure = Some((i, Error::Nats("ack timed out".into()), false));
                    }
                    break;
                }
            }
        }

        if self.cfg.failpoint_after_ack > 0.0 && fastrand::f64() < self.cfg.failpoint_after_ack {
            eprintln!("relay: failpoint after_ack: exiting with {} acked, undeleted rows", acked.len());
            // Like kill -9: no unwinding, no rollback sent; the kernel closes the sockets.
            std::process::exit(137);
        }

        // Only the acked *prefix* is deleted, so a partition never skips past a failed row.
        let n = queue::complete(&mut tx, &self.outbox, partition, &acked, None).await?;
        debug_assert_eq!(n, acked.len() as u64);
        let mut transient = false;
        if let Some((i, err, permanent)) = failure {
            if permanent {
                queue::dead_letter(&mut tx, &self.outbox, &rows[i], &err.to_string()).await?;
                self.stats.dead_lettered.fetch_add(1, Ordering::Relaxed);
            } else {
                transient = true;
            }
        }
        tx.commit().await?;
        self.stats.published.fetch_add(acked.len() as u64, Ordering::Relaxed);
        self.stats.batches.fetch_add(1, Ordering::Relaxed);
        Ok(Drained::Batch { partition, transient })
    }
}

async fn listen_loop(url: String, wake: watch::Sender<u64>, cancel: CancellationToken) {
    while !cancel.is_cancelled() {
        let mut w = match Wakeups::connect(&url, WAKE_CHANNEL).await {
            Ok(w) => w,
            Err(e) => {
                eprintln!("relay: LISTEN connect failed: {e}");
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
        };
        loop {
            tokio::select! {
                r = w.recv() => match r {
                    // Got one, or reconnected (may have missed some): wake everyone either way.
                    Ok(_) => { wake.send_modify(|g| *g += 1); }
                    Err(e) => {
                        eprintln!("relay: LISTEN failed: {e}");
                        wake.send_modify(|g| *g += 1);
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        break;
                    }
                },
                () = cancel.cancelled() => return,
            }
        }
    }
}

async fn ack_log_loop(path: PathBuf, mut rx: mpsc::UnboundedReceiver<Ack>) {
    let file = match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("relay: cannot open ack log {}: {e}", path.display());
            return;
        }
    };
    let mut out = std::io::BufWriter::with_capacity(1 << 20, file);
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    loop {
        tokio::select! {
            a = rx.recv() => match a {
                Some(a) => {
                    let _ = writeln!(out, "{} {} {} {} {}", a.seq, a.ack_us, a.created_us, u8::from(a.duplicate), a.partition);
                }
                None => break,
            },
            _ = tick.tick() => { let _ = out.flush(); }
        }
    }
    let _ = out.flush();
}
